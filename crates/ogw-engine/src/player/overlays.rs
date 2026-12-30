use std::collections::HashMap;
use std::path::Path;

use ogw_gfx::{
    push_flowchart_overlay_ui_styled, push_save_load_slot_overlay_styled,
    push_settings_overlay_ui_styled, push_title_screen_ui_styled, FlowchartEdgeView,
    FlowchartNodeView, FlowchartOverlayView, LoadSlotRowView, QuadCommand, SaveSlotCardExtras,
    SceneCompositor, SettingsRowView, TitleMenuItemView, TitleScreenView, SETTINGS_SLIDER_W,
    SETTINGS_SLIDER_X,
};

use super::render::format_generation_label;
use super::{
    ui_render_style_for, AudioOutputBackend, PendingConfirmAction, PlayerAction, PlayerOverlayMode,
    TitleMenuItem, VnPlayerCore, SAVE_TOTAL_ROWS, SETTINGS_ROW_COUNT,
};
use crate::assets::UiSfxKind;
use crate::flowchart::FlowchartNodeKind;
use crate::profile::lookup_known_game;
use crate::save::{format_play_time, format_saved_timestamp};

impl VnPlayerCore {
    pub(super) fn handle_title_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        let count = TitleMenuItem::ALL.len();
        match action {
            PlayerAction::NavigateUp | PlayerAction::NavigateLeft => {
                self.title_selected = (self.title_selected + count - 1) % count;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown | PlayerAction::NavigateRight => {
                self.title_selected = (self.title_selected + 1) % count;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.activate_title_item(self.title_selected, audio);
            }
            PlayerAction::ChooseIndex(idx) if idx < count => {
                self.title_selected = idx;
                self.activate_title_item(idx, audio);
            }
            PlayerAction::SwitchDisc => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.switch_next_disc(audio);
            }
            PlayerAction::CancelOrHideUi => {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
            }
            _ => {}
        }
    }

    /// Requests confirmation for a destructive/session-switching action when
    /// `settings.confirm_destructive_actions` is enabled, or runs it immediately.
    pub fn request_confirm(
        &mut self,
        action: PendingConfirmAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        if self.settings.confirm_destructive_actions {
            self.pending_confirm = Some((action, false));
            self.play_ui_sfx(UiSfxKind::Cursor, audio);
        } else {
            self.execute_confirm_action(action, audio);
        }
    }

    pub(super) fn handle_confirm_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        let Some((pending, selected_confirm)) = self.pending_confirm else {
            return;
        };
        match action {
            PlayerAction::NavigateLeft
            | PlayerAction::NavigateRight
            | PlayerAction::NavigateUp
            | PlayerAction::NavigateDown => {
                self.pending_confirm = Some((pending, !selected_confirm));
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::ChooseIndex(0) => {
                self.pending_confirm = None;
                self.execute_confirm_action(pending, audio);
            }
            PlayerAction::ChooseIndex(1) | PlayerAction::CancelOrHideUi => {
                self.pending_confirm = None;
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
            }
            PlayerAction::Advance => {
                self.pending_confirm = None;
                if selected_confirm {
                    self.execute_confirm_action(pending, audio);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                }
            }
            _ => {}
        }
    }

    fn execute_confirm_action(
        &mut self,
        action: PendingConfirmAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        match action {
            PendingConfirmAction::OverwriteSave(row) => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                if row == 0 {
                    self.quick_save();
                } else {
                    self.save_slot(row - 1);
                }
            }
            PendingConfirmAction::DeleteSave(slot) => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.delete_save_slot(slot);
            }
            PendingConfirmAction::NewGame => {
                self.start_new_game_now(audio);
            }
            PendingConfirmAction::ReturnToTitle => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.enter_title_screen(audio);
            }
            PendingConfirmAction::ReturnToLibrary => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.persist_system_save();
                audio.stop_vn_all();
                self.runtime.host_mut().state.active_bgm_label = [None, None];
                self.runtime.host_mut().state.last_se_label = None;
                self.runtime.host_mut().state.active_voice_label = None;
                self.reset_player_transient_visual_state();
                self.return_to_library_requested = true;
            }
            PendingConfirmAction::FlowchartJump(idx) => {
                self.flowchart_selected = idx;
                self.perform_flowchart_jump(audio);
            }
        }
    }

    fn start_new_game_now(&mut self, audio: &mut impl AudioOutputBackend) {
        self.play_ui_sfx(UiSfxKind::Confirm, audio);
        audio.stop_bgm_faded(0, 180);
        audio.stop_bgm_faded(1, 180);
        audio.stop_all_se_faded(100);
        audio.stop_voice();
        self.reset_player_transient_visual_state();
        let sid = self.runtime.host().first_story_script_id();
        match self.runtime.reset_for_new_game(sid) {
            Ok(()) => {
                self.overlay_mode = PlayerOverlayMode::InGame;
                let _ = self.runtime.update(0.016);
                self.dispatch_audio(audio);
            }
            Err(err) => self.notify(format!("New Game failed: {err}")),
        }
    }

    pub(super) fn activate_title_item(&mut self, idx: usize, audio: &mut impl AudioOutputBackend) {
        let Some(&item) = TitleMenuItem::ALL.get(idx) else {
            return;
        };
        match item {
            TitleMenuItem::NewGame => {
                if self.settings.confirm_destructive_actions && self.has_any_save_cached() {
                    self.pending_confirm = Some((PendingConfirmAction::NewGame, false));
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                } else {
                    self.start_new_game_now(audio);
                }
            }
            TitleMenuItem::Continue => {
                if self.has_any_save_cached() {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    self.continue_latest_save(audio);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                    self.notify("No saved game to continue");
                }
            }
            TitleMenuItem::LoadSlot => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_load_slot_overlay(PlayerOverlayMode::TitleMenu);
            }
            TitleMenuItem::Flowchart => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_flowchart(PlayerOverlayMode::TitleMenu);
            }
            TitleMenuItem::Gallery => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_gallery(PlayerOverlayMode::TitleMenu);
            }
            TitleMenuItem::Settings => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_settings(PlayerOverlayMode::TitleMenu);
            }
            TitleMenuItem::DiscSwitch => {
                if self.runtime.can_switch_disc() {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    self.switch_next_disc(audio);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                    self.notify("Single disc mounted (add Disc 2 in Library to switch)");
                }
            }
            TitleMenuItem::GameLibrary => {
                if self.settings.confirm_destructive_actions
                    && self.overlay_mode == PlayerOverlayMode::InGame
                {
                    self.pending_confirm = Some((PendingConfirmAction::ReturnToLibrary, false));
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                } else {
                    self.execute_confirm_action(PendingConfirmAction::ReturnToLibrary, audio);
                }
            }
        }
    }

    pub(super) fn handle_load_slot_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        const TOTAL_ROWS: usize = SAVE_TOTAL_ROWS; // 0 = Quick Save, 1..=11 = Slot 0..10 (2 pages of 6 cards)
        match action {
            PlayerAction::NavigateLeft => {
                self.load_slot_selected = (self.load_slot_selected + TOTAL_ROWS - 1) % TOTAL_ROWS;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                self.load_slot_selected = (self.load_slot_selected + 1) % TOTAL_ROWS;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateUp => {
                self.load_slot_selected = (self.load_slot_selected + TOTAL_ROWS - 2) % TOTAL_ROWS;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.load_slot_selected = (self.load_slot_selected + 2) % TOTAL_ROWS;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.activate_load_slot_row(self.load_slot_selected, audio);
            }
            PlayerAction::ChooseIndex(idx) if idx < TOTAL_ROWS => {
                self.load_slot_selected = idx;
                self.activate_load_slot_row(idx, audio);
            }
            PlayerAction::ToggleSaveModal => {
                if self.return_mode == PlayerOverlayMode::InGame {
                    self.overlay_mode = if self.overlay_mode == PlayerOverlayMode::SaveSlot {
                        PlayerOverlayMode::LoadSlot
                    } else {
                        PlayerOverlayMode::SaveSlot
                    };
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                    self.overlay_mode = self.return_mode;
                }
            }
            PlayerAction::CancelOrHideUi => {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.overlay_mode = self.return_mode;
            }
            _ => {}
        }
    }

    pub(super) fn activate_load_slot_row(
        &mut self,
        row: usize,
        audio: &mut impl AudioOutputBackend,
    ) {
        let is_save = self.overlay_mode == PlayerOverlayMode::SaveSlot;
        if is_save {
            let exists = if row == 0 {
                self.save_manager.quicksave_path().is_file()
            } else {
                self.save_manager.slot_path(row - 1).is_file()
            };
            if exists && self.settings.confirm_destructive_actions {
                self.pending_confirm = Some((PendingConfirmAction::OverwriteSave(row), false));
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            } else {
                self.execute_confirm_action(PendingConfirmAction::OverwriteSave(row), audio);
            }
        } else if row == 0 {
            if self.save_manager.quicksave_path().is_file() {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.quick_load(audio);
            } else {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.notify("Quick Save is empty");
            }
        } else {
            let slot = row - 1;
            if self.save_manager.slot_path(slot).is_file() {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.load_slot(slot, audio);
            } else {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.notify(format!("Slot {} is empty", slot + 1));
            }
        }
    }

    pub(super) fn handle_flowchart_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        let len = self.ensure_flowchart_loaded().nodes.len();
        if len == 0 {
            if matches!(action, PlayerAction::CancelOrHideUi) {
                self.overlay_mode = self.return_mode;
            }
            return;
        }
        match action {
            PlayerAction::NavigateLeft => {
                self.move_flowchart_selection(-1, 0);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                self.move_flowchart_selection(1, 0);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateUp => {
                self.move_flowchart_selection(0, -1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.move_flowchart_selection(0, 1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.jump_to_selected_flowchart_node(audio);
            }
            PlayerAction::CancelOrHideUi => {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.overlay_mode = self.return_mode;
            }
            _ => {}
        }
    }

    fn move_flowchart_selection(&mut self, dcol: isize, drow: isize) {
        let Some(ref graph) = self.flowchart else {
            return;
        };
        if graph.nodes.is_empty() {
            return;
        }
        let cur = &graph.nodes[self.flowchart_selected.min(graph.nodes.len() - 1)];
        let cur_col = cur.column as isize;
        let cur_row = cur.row as isize;

        let next_idx = if dcol != 0 {
            // Find nearest node in adjacent column along `dcol`, falling back to linear index
            let target_col = cur_col + dcol;
            graph
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.column as isize == target_col)
                .min_by_key(|(_, n)| (n.row as isize - cur_row).abs())
                .map(|(i, _)| i)
                .unwrap_or_else(|| {
                    (self.flowchart_selected as isize + dcol)
                        .clamp(0, (graph.nodes.len() - 1) as isize) as usize
                })
        } else {
            // Same column next/prev row, falling back to linear index
            let target_row = cur_row + drow;
            graph
                .nodes
                .iter()
                .enumerate()
                .find(|(_, n)| n.column == cur.column && n.row as isize == target_row)
                .map(|(i, _)| i)
                .unwrap_or_else(|| {
                    (self.flowchart_selected as isize + drow)
                        .clamp(0, (graph.nodes.len() - 1) as isize) as usize
                })
        };
        self.flowchart_selected = next_idx;
        self.scroll_flowchart_to_selected();
    }

    pub(super) fn scroll_flowchart_to_selected(&mut self) {
        let Some(ref graph) = self.flowchart else {
            return;
        };
        let Some(node) = graph.nodes.get(self.flowchart_selected) else {
            return;
        };
        let target_x = (node.column as f32 * 124.0 - 150.0).max(0.0);
        let target_y = (node.row as f32 * 38.0 - 70.0).max(0.0);
        self.flowchart_scroll = (target_x, target_y);
    }

    /// Jumps `SceneRuntime` directly to the currently selected Flowchart node if unlocked.
    pub fn jump_to_selected_flowchart_node(&mut self, audio: &mut impl AudioOutputBackend) -> bool {
        let visited = self.current_visited_flowchart_nodes();
        let unlock_all = self.settings.unlock_all_gallery;
        let Some(node) = self
            .flowchart
            .as_ref()
            .and_then(|g| g.nodes.get(self.flowchart_selected))
            .cloned()
        else {
            return false;
        };
        let unlocked = self
            .flowchart
            .as_ref()
            .is_some_and(|g| g.is_node_unlocked(&node, &visited, unlock_all));
        if !unlocked {
            self.play_ui_sfx(UiSfxKind::Cancel, audio);
            self.notify("Node locked — visit in story or enable Unlock All in Settings");
            return false;
        }
        if self.settings.confirm_destructive_actions
            && self.return_mode == PlayerOverlayMode::InGame
        {
            self.pending_confirm = Some((
                PendingConfirmAction::FlowchartJump(self.flowchart_selected),
                false,
            ));
            self.play_ui_sfx(UiSfxKind::Cursor, audio);
            return false;
        }
        self.perform_flowchart_jump(audio)
    }

    fn perform_flowchart_jump(&mut self, audio: &mut impl AudioOutputBackend) -> bool {
        let Some(node) = self
            .flowchart
            .as_ref()
            .and_then(|g| g.nodes.get(self.flowchart_selected))
            .cloned()
        else {
            return false;
        };
        self.play_ui_sfx(UiSfxKind::Confirm, audio);
        audio.stop_bgm_faded(0, 180);
        audio.stop_bgm_faded(1, 180);
        audio.stop_all_se_faded(100);
        audio.stop_voice();
        self.runtime.host_mut().state.active_bgm_label = [None, None];
        self.runtime.host_mut().state.last_se_label = None;
        self.runtime.host_mut().state.active_voice_label = None;
        self.reset_player_transient_visual_state();
        match self
            .runtime
            .start_script_at_insn(node.script_id, node.insn_index)
        {
            Ok(()) => {
                self.overlay_mode = PlayerOverlayMode::InGame;
                let _ = self.runtime.update(0.016);
                self.dispatch_audio(audio);
                self.notify(format!("Jumped to {}", node.title));
                true
            }
            Err(err) => {
                self.notify(format!("Flowchart jump failed: {err}"));
                false
            }
        }
    }

    fn current_visited_flowchart_nodes(&self) -> std::collections::BTreeSet<String> {
        let mut set = self
            .system_save
            .visited_flowchart_nodes_for_disc(self.runtime.host().disc_id());
        set.extend(self.runtime.state().visited_flowchart_nodes.iter().cloned());
        set
    }

    pub(super) fn current_unlocked_cgs(&self) -> std::collections::BTreeSet<String> {
        let mut set = self.system_save.unlocked_cgs.clone();
        set.extend(self.runtime.state().unlocked_cgs.iter().cloned());
        set
    }

    pub(super) fn current_unlocked_bgms(&self) -> std::collections::BTreeSet<String> {
        let mut set = self.system_save.unlocked_bgms.clone();
        set.extend(self.runtime.state().unlocked_bgms.iter().cloned());
        set
    }

    pub(super) fn handle_settings_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        match action {
            PlayerAction::NavigateUp => {
                self.settings_selected =
                    (self.settings_selected + SETTINGS_ROW_COUNT - 1) % SETTINGS_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.settings_selected = (self.settings_selected + 1) % SETTINGS_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateLeft => {
                self.adjust_setting_row(self.settings_selected, -1, audio);
            }
            PlayerAction::NavigateRight | PlayerAction::Advance => {
                self.adjust_setting_row(self.settings_selected, 1, audio);
            }
            PlayerAction::CancelOrHideUi => {
                self.flush_pending_settings_save();
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.overlay_mode = self.return_mode;
            }
            _ => {}
        }
    }

    /// Sets the exact proportional value of a slider-backed Settings row from virtual X (`224..=360`).
    /// Returns `true` if `row` is a slider row and `vx` mapped onto its slider track.
    pub fn set_settings_slider_from_virtual_x(
        &mut self,
        row: usize,
        vx: f32,
        audio: &mut impl AudioOutputBackend,
    ) -> bool {
        if !(SETTINGS_SLIDER_X..=(SETTINGS_SLIDER_X + SETTINGS_SLIDER_W)).contains(&vx) {
            return false;
        }
        let t = ((vx - SETTINGS_SLIDER_X) / SETTINGS_SLIDER_W).clamp(0.0, 1.0);
        match row {
            0 => self.settings.master_volume = t,
            1 => self.settings.bgm_volume = t,
            2 => self.settings.se_volume = t,
            3 => self.settings.voice_volume = t,
            4 => self.settings.typewriter_chars_per_sec = 10.0 + t * 230.0,
            5 => self.settings.auto_advance_delay_secs = 0.2 + t * 5.8,
            10 => self.settings.font_scale = 0.8 + t * 0.6,
            11 => self.settings.dialogue_box_opacity = 0.35 + t * 0.65,
            19 => self.settings.scene_upscale_strength = t,
            _ => return false,
        }
        self.schedule_settings_save();
        self.sync_audio_settings(audio);
        self.play_ui_sfx(UiSfxKind::Cursor, audio);
        true
    }

    pub(super) fn adjust_setting_row(
        &mut self,
        row: usize,
        dir: isize,
        audio: &mut impl AudioOutputBackend,
    ) {
        let d = if dir < 0 { -1.0f32 } else { 1.0f32 };
        let mut debounce_save = false;
        match row {
            0 => {
                self.settings.master_volume =
                    (self.settings.master_volume + d * 0.05).clamp(0.0, 1.0);
                debounce_save = true;
            }
            1 => {
                self.settings.bgm_volume = (self.settings.bgm_volume + d * 0.05).clamp(0.0, 1.0);
                debounce_save = true;
            }
            2 => {
                self.settings.se_volume = (self.settings.se_volume + d * 0.05).clamp(0.0, 1.0);
                debounce_save = true;
            }
            3 => {
                self.settings.voice_volume =
                    (self.settings.voice_volume + d * 0.05).clamp(0.0, 1.0);
                debounce_save = true;
            }
            4 => {
                self.settings.typewriter_chars_per_sec =
                    (self.settings.typewriter_chars_per_sec + d * 15.0).clamp(10.0, 240.0);
                debounce_save = true;
            }
            5 => {
                self.settings.auto_advance_delay_secs =
                    (self.settings.auto_advance_delay_secs + d * 0.2).clamp(0.2, 6.0);
                debounce_save = true;
            }
            6 => self.settings.skip_unread = !self.settings.skip_unread,
            7 => self.settings.unlock_all_gallery = !self.settings.unlock_all_gallery,
            8 => {
                // Reset custom font back to system default if set; otherwise cycle font style.
                if self.settings.custom_font_path.is_some() {
                    let _ = self.set_custom_font(None, true);
                } else {
                    let next = self.settings.font_style.cycle(dir);
                    self.set_font_style(next);
                }
            }
            9 => self.settings.show_ruby = !self.settings.show_ruby,
            10 => {
                self.settings.font_scale = (self.settings.font_scale + d * 0.05).clamp(0.8, 1.4);
                debounce_save = true;
            }
            11 => {
                self.settings.dialogue_box_opacity =
                    (self.settings.dialogue_box_opacity + d * 0.05).clamp(0.35, 1.0);
                debounce_save = true;
            }
            12 => {
                self.settings.confirm_destructive_actions =
                    !self.settings.confirm_destructive_actions;
            }
            13 => self.settings.fullscreen = !self.settings.fullscreen,
            14 => self.settings.modern_ui = !self.settings.modern_ui,
            15 => {
                let next = self
                    .settings
                    .effective_ui_upscale_method()
                    .cycle(dir as i32);
                self.set_ui_upscale_method(next);
                self.sync_audio_settings(audio);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
                return;
            }
            16 => {
                const SCALES: [u8; 3] = [2, 3, 4];
                let cur = self.settings.ui_upscale_scale;
                let next = match SCALES.iter().position(|&s| s == cur) {
                    Some(idx) => {
                        let step = if dir < 0 { SCALES.len() - 1 } else { 1 };
                        SCALES[(idx + step) % SCALES.len()]
                    }
                    None => {
                        if dir < 0 {
                            4
                        } else {
                            2
                        }
                    }
                };
                self.set_ui_upscale_scale(next);
                self.sync_audio_settings(audio);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
                return;
            }
            17 => {
                let next = !self.settings.allow_loose_hd_packs;
                self.set_allow_loose_hd_packs(next);
                self.sync_audio_settings(audio);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
                return;
            }
            18 => {
                let next = self.settings.scene_upscale_filter.cycle(dir as i32);
                self.set_scene_upscale_filter(next);
                self.sync_audio_settings(audio);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
                return;
            }
            19 => {
                let next = (self.settings.scene_upscale_strength + d * 0.05).clamp(0.0, 1.0);
                self.settings.scene_upscale_strength = next;
                self.schedule_settings_save();
                self.notify(format!(
                    "Scene Sharpen Strength: {}%",
                    (next * 100.0).round() as u32
                ));
                self.sync_audio_settings(audio);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
                return;
            }
            _ => return,
        }
        if debounce_save {
            self.schedule_settings_save();
        } else {
            self.persist_settings();
        }
        self.sync_audio_settings(audio);
        self.play_ui_sfx(UiSfxKind::Cursor, audio);
    }

    /// Pans the Route Flowchart scroll offset by `(dx_virtual, dy_virtual)` in virtual `480×272` units.
    pub fn pan_flowchart(&mut self, dx_virtual: f32, dy_virtual: f32) {
        if self.overlay_mode != PlayerOverlayMode::Flowchart {
            return;
        }
        self.flowchart_scroll.0 = (self.flowchart_scroll.0 + dx_virtual).max(0.0);
        self.flowchart_scroll.1 = (self.flowchart_scroll.1 + dy_virtual).max(0.0);
    }

    /// Updates the Flowchart search query and jumps selection to the first matching node, if any.
    pub fn set_flowchart_search(&mut self, query: &str) {
        self.flowchart_search_query = query.trim().to_string();
        if let Some(&first_idx) = self.matching_flowchart_indices().first() {
            self.flowchart_selected = first_idx;
            self.scroll_flowchart_to_selected();
        }
    }

    /// Clears the active Flowchart search filter query.
    pub fn clear_flowchart_search(&mut self) {
        self.flowchart_search_query.clear();
    }

    /// Returns node indices matching `flowchart_search_query` (case-insensitive over id, title, script stem).
    pub fn matching_flowchart_indices(&self) -> Vec<usize> {
        let Some(ref graph) = self.flowchart else {
            return Vec::new();
        };
        let q = self.flowchart_search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return (0..graph.nodes.len()).collect();
        }
        graph
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.id.to_ascii_lowercase().contains(&q)
                    || n.title.to_ascii_lowercase().contains(&q)
                    || n.script_stem.to_ascii_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub(super) fn render_title_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        let backdrop_key = if let Some(ref bg) = self.title_backdrop {
            if let Some(img) = bg.layers.first() {
                let key = format!("title_bg#{}", bg.path);
                compositor.ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                Some(key)
            } else {
                None
            }
        } else {
            None
        };

        let (logo_key, logo_aspect) = if let Some(ref logo) = self.title_logo {
            if let Some(img) = logo.layers.first() {
                let key = format!("title_logo#{}", logo.path);
                compositor.ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                let aspect = img.width as f32 / img.height.max(1) as f32;
                (Some(key), aspect)
            } else {
                (None, 2.0)
            }
        } else {
            (None, 2.0)
        };

        let disc_id = self.runtime.host().disc_id().to_string();
        let game_title = lookup_known_game(&disc_id)
            .map(|g| g.title.to_string())
            .or_else(|| {
                self.runtime
                    .host()
                    .tables()
                    .envpsp
                    .as_ref()
                    .map(|e| e.active_title().to_string())
            })
            .unwrap_or_else(|| disc_id.clone());

        let gen_label = format_generation_label(self.runtime.host().generation());
        let disc_info = if self.runtime.can_switch_disc() {
            format!(
                "{disc_id} • Disc {}/{} • {gen_label}",
                self.runtime.active_disc_index() + 1,
                self.runtime.disc_count(),
            )
        } else {
            format!("{disc_id} • {gen_label}")
        };

        let has_save = self.has_any_save_cached();
        let can_switch = self.runtime.can_switch_disc();
        let items: Vec<TitleMenuItemView<'_>> = TitleMenuItem::ALL
            .iter()
            .enumerate()
            .map(|(i, &it)| {
                let enabled = match it {
                    TitleMenuItem::Continue => has_save,
                    TitleMenuItem::DiscSwitch => can_switch,
                    _ => true,
                };
                TitleMenuItemView {
                    index: i,
                    label: it.label(),
                    enabled,
                    selected: self.title_selected == i,
                }
            })
            .collect();

        let footer_hint = if self.show_touch_hud {
            "Tap Menu Item to Start  |  Switch Disc in Menu"
        } else {
            "Up/Down/Click: Select  |  Enter/Space: Confirm  |  F8: Disc Switch"
        };

        let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
        self.choice_hit_rects = push_title_screen_ui_styled(
            ui_quads,
            &mut self.glyph_atlas,
            &TitleScreenView {
                game_title: &game_title,
                subtitle: &disc_info,
                backdrop_tex_key: backdrop_key.as_deref(),
                logo_tex_key: logo_key.as_deref(),
                logo_aspect,
                items: &items,
                footer_hint,
            },
            vp_scale,
            &ui_style,
        );
    }

    pub(super) fn render_load_slot_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        const TOTAL_ROWS: usize = SAVE_TOTAL_ROWS;
        const PER_PAGE: usize = 6;
        let page = (self.load_slot_selected / PER_PAGE).min(1);
        let page_start = page * PER_PAGE;
        let page_end = (page_start + PER_PAGE).min(TOTAL_ROWS);

        self.ensure_save_slots_cached();
        let page_infos: Vec<(usize, String, Option<crate::save::SaveSlotInfo>)> = (page_start
            ..page_end)
            .map(|row_idx| {
                if row_idx == 0 {
                    (
                        row_idx,
                        "Quick Save".to_string(),
                        self.cached_quicksave_info.as_ref().and_then(|o| o.clone()),
                    )
                } else {
                    let s = row_idx - 1;
                    let info = self
                        .cached_save_slots
                        .as_deref()
                        .and_then(|slots| slots.iter().find(|item| item.slot == s).cloned());
                    (row_idx, format!("Slot {}", s + 1), info)
                }
            })
            .collect();

        struct SlotRowOwned {
            index: usize,
            label: String,
            summary: String,
            disc_id: String,
            chapter_title: String,
            play_time: String,
            dialogue_preview: String,
            saved_at_label: String,
            allow_delete: bool,
            thumb_tex_key: Option<String>,
            populated: bool,
        }

        let mut owned: Vec<SlotRowOwned> = Vec::with_capacity(page_infos.len());

        for (row_idx, label, info_opt) in page_infos {
            if let Some(info) = info_opt {
                let thumb_tex_key = if info.thumbnail_path.is_some() {
                    let cache_gen = self.slot_thumb_cache_gen;
                    let needs_reload = self
                        .slot_thumb_cache
                        .get(&row_idx)
                        .is_none_or(|(ts, gen, _)| *ts != info.saved_at_unix || *gen != cache_gen);
                    if needs_reload {
                        let loaded = if row_idx == 0 {
                            self.save_manager.load_quicksave_thumbnail()
                        } else {
                            self.save_manager.load_slot_thumbnail(row_idx - 1)
                        };
                        self.slot_thumb_cache
                            .insert(row_idx, (info.saved_at_unix, cache_gen, loaded));
                        self.slot_thumb_gpu_uploaded.remove(&row_idx);
                    }
                    if let Some((ts, gen, Some(img))) = self.slot_thumb_cache.get(&row_idx) {
                        let key = format!("save_thumb_{row_idx}");
                        if self.slot_thumb_gpu_uploaded.get(&row_idx) != Some(&(*ts, *gen)) {
                            compositor.upsert_texture(
                                device, queue, &key, img.width, img.height, &img.rgba,
                            );
                            self.slot_thumb_gpu_uploaded.insert(row_idx, (*ts, *gen));
                        }
                        Some(key)
                    } else {
                        None
                    }
                } else {
                    None
                };

                let chapter = info
                    .chapter_title
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&info.script_name)
                    .to_string();
                let play_time = format_play_time(info.play_time_secs);
                let preview = if !info.dialogue_preview.is_empty() {
                    info.dialogue_preview.clone()
                } else {
                    info.last_dialogue.replace('\n', " ")
                };
                owned.push(SlotRowOwned {
                    index: row_idx,
                    label,
                    summary: format!("[{}] {}", info.disc_id, info.script_name),
                    disc_id: info.disc_id.clone(),
                    chapter_title: chapter,
                    play_time,
                    dialogue_preview: preview,
                    saved_at_label: format_saved_timestamp(info.saved_at_unix),
                    allow_delete: row_idx >= 1,
                    thumb_tex_key,
                    populated: true,
                });
            } else {
                owned.push(SlotRowOwned {
                    index: row_idx,
                    label,
                    summary: "(empty)".into(),
                    disc_id: String::new(),
                    chapter_title: String::new(),
                    play_time: String::new(),
                    dialogue_preview: String::new(),
                    saved_at_label: String::new(),
                    allow_delete: false,
                    thumb_tex_key: None,
                    populated: false,
                });
            }
        }

        let rows: Vec<LoadSlotRowView<'_>> = owned
            .iter()
            .map(|r| LoadSlotRowView {
                index: r.index,
                label: &r.label,
                summary: &r.summary,
                disc_id: &r.disc_id,
                chapter_title: &r.chapter_title,
                play_time: &r.play_time,
                dialogue_preview: &r.dialogue_preview,
                thumb_tex_key: r.thumb_tex_key.as_deref(),
                populated: r.populated,
                selected: self.load_slot_selected == r.index,
            })
            .collect();
        let extras: Vec<SaveSlotCardExtras<'_>> = owned
            .iter()
            .map(|r| SaveSlotCardExtras {
                saved_at_label: &r.saved_at_label,
                allow_delete: r.allow_delete,
            })
            .collect();

        let is_save = self.overlay_mode == PlayerOverlayMode::SaveSlot;
        let can_toggle = self.return_mode == PlayerOverlayMode::InGame;
        let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
        self.choice_hit_rects = push_save_load_slot_overlay_styled(
            ui_quads,
            &mut self.glyph_atlas,
            is_save,
            can_toggle,
            &rows,
            &extras,
            page,
            TOTAL_ROWS.div_ceil(PER_PAGE),
            vp_scale,
            &ui_style,
        );
    }

    pub(super) fn render_flowchart_overlay(
        &mut self,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        self.ensure_flowchart_loaded();
        let visited = self.current_visited_flowchart_nodes();
        let unlock_all = self.settings.unlock_all_gallery;

        let search_trimmed = self.flowchart_search_query.trim();
        let search_q = search_trimmed.to_ascii_lowercase();
        let cache_valid = match (&self.flowchart, &self.flowchart_edges_cache) {
            (Some(graph), Some(cached)) => {
                cached.node_count == graph.nodes.len() && cached.edge_count == graph.edges.len()
            }
            _ => false,
        };
        if !cache_valid {
            if let Some(ref graph) = self.flowchart {
                let id_to_idx: HashMap<&str, usize> = graph
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (n.id.as_str(), i))
                    .collect();
                let edges: Vec<(usize, usize)> = graph
                    .edges
                    .iter()
                    .filter_map(|e| {
                        Some((
                            *id_to_idx.get(e.from_id.as_str())?,
                            *id_to_idx.get(e.to_id.as_str())?,
                        ))
                    })
                    .collect();
                self.flowchart_edges_cache = Some(super::FlowchartEdgesCache {
                    node_count: graph.nodes.len(),
                    edge_count: graph.edges.len(),
                    edges,
                });
            }
        }

        let Some(ref graph) = self.flowchart else {
            return;
        };
        let total = graph.nodes.len();
        let visited_cnt = graph.visited_count(&visited);
        let progress_label = if !search_q.is_empty() {
            let match_cnt = graph
                .nodes
                .iter()
                .filter(|n| {
                    n.id.to_ascii_lowercase().contains(&search_q)
                        || n.title.to_ascii_lowercase().contains(&search_q)
                        || n.script_stem.to_ascii_lowercase().contains(&search_q)
                })
                .count();
            format!("Search \"{search_trimmed}\": {match_cnt}/{total}")
        } else if unlock_all {
            format!("{total}/{total} unlocked (Unlock All ON)")
        } else {
            format!("{visited_cnt}/{total} visited")
        };

        let edge_views: Vec<FlowchartEdgeView> = self
            .flowchart_edges_cache
            .as_ref()
            .map(|cached| {
                cached
                    .edges
                    .iter()
                    .map(|&(from_idx, to_idx)| FlowchartEdgeView { from_idx, to_idx })
                    .collect()
            })
            .unwrap_or_default();

        let node_views: Vec<FlowchartNodeView<'_>> = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let is_visited = graph.is_node_unlocked(n, &visited, false);
                let is_unlocked = graph.is_node_unlocked(n, &visited, unlock_all);
                let (kind_tag, accent_rgb) = match n.kind {
                    FlowchartNodeKind::Start => ("START", [0.42, 0.94, 0.62]),
                    FlowchartNodeKind::Chapter => ("CHAPTER", [0.48, 0.80, 1.0]),
                    FlowchartNodeKind::Branch => ("BRANCH", [1.0, 0.78, 0.36]),
                    FlowchartNodeKind::Requirement => ("REQ", [0.82, 0.56, 1.0]),
                    FlowchartNodeKind::Ending => ("ENDING", [1.0, 0.46, 0.68]),
                    FlowchartNodeKind::Extra => ("EXTRA", [0.52, 0.94, 0.90]),
                };
                FlowchartNodeView {
                    index: i,
                    id: &n.id,
                    title: &n.title,
                    script_stem: &n.script_stem,
                    column: n.column,
                    row: n.row,
                    kind_tag,
                    accent_rgb,
                    unlocked: is_unlocked,
                    visited: is_visited,
                    selected: self.flowchart_selected == i,
                }
            })
            .collect();

        let (sel_title, sel_meta, sel_unlocked) =
            if let Some(n) = graph.nodes.get(self.flowchart_selected) {
                let unlocked = graph.is_node_unlocked(n, &visited, unlock_all);
                let req_str = if n.requirements.is_empty() {
                    String::new()
                } else {
                    format!("  |  Req: {}", n.requirements.join(", "))
                };
                let title = if unlocked {
                    format!("{} — {}", n.id, n.title)
                } else {
                    format!("{} — [LOCKED]", n.id)
                };
                let meta = format!(
                    "Script #{:03} ({}) @ insn {}{}",
                    n.script_id, n.script_stem, n.insn_index, req_str
                );
                (title, meta, unlocked)
            } else {
                ("No flowchart nodes".into(), String::new(), false)
            };

        let header_title = if graph.generation == ogw_vfs::EngineGeneration::Gen2_0b {
            "TIMELINE / PHASE-JUMP FLOWCHART"
        } else {
            "ROUTE FLOWCHART"
        };
        let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
        self.choice_hit_rects = push_flowchart_overlay_ui_styled(
            ui_quads,
            &mut self.glyph_atlas,
            &FlowchartOverlayView {
                header_title,
                progress_label: &progress_label,
                nodes: &node_views,
                edges: &edge_views,
                scroll_x: self.flowchart_scroll.0,
                scroll_y: self.flowchart_scroll.1,
                selected_detail_title: &sel_title,
                selected_detail_meta: &sel_meta,
                selected_unlocked: sel_unlocked,
            },
            vp_scale,
            &ui_style,
        );
    }

    pub(super) fn render_settings_overlay(
        &mut self,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        let s = &self.settings;
        let vals = [
            format!("{}%", (s.master_volume * 100.0).round() as u32),
            format!("{}%", (s.bgm_volume * 100.0).round() as u32),
            format!("{}%", (s.se_volume * 100.0).round() as u32),
            format!("{}%", (s.voice_volume * 100.0).round() as u32),
            if s.typewriter_chars_per_sec >= 220.0 {
                "Instant".to_string()
            } else {
                format!("{:.0} cps", s.typewriter_chars_per_sec)
            },
            format!("{:.1}s", s.auto_advance_delay_secs),
            if s.skip_unread {
                "ON (All Text)".to_string()
            } else {
                "OFF (Read Only)".to_string()
            },
            if s.unlock_all_gallery {
                "ON (All Unlocked)".to_string()
            } else {
                "OFF (Progress)".to_string()
            },
            s.custom_font_path
                .as_deref()
                .map(|p| {
                    let name = Path::new(p)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "font".to_string());
                    format!("Custom ({name}) [Click: Reset]")
                })
                .unwrap_or_else(|| {
                    let style = s.font_style.label();
                    let raw = self.glyph_atlas.font().source_label.as_str();
                    let name = Path::new(raw)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "default".to_string());
                    format!("{style} ({name})")
                }),
            if s.show_ruby {
                "ON".to_string()
            } else {
                "OFF".to_string()
            },
            format!("{}%", (s.font_scale * 100.0).round() as u32),
            format!("{}%", (s.dialogue_box_opacity * 100.0).round() as u32),
            if s.confirm_destructive_actions {
                "ON".to_string()
            } else {
                "OFF".to_string()
            },
            if s.fullscreen {
                "Fullscreen".to_string()
            } else {
                "Windowed".to_string()
            },
            if s.modern_ui {
                "Modern (OpenGuyzware)".to_string()
            } else {
                "Legacy (Native)".to_string()
            },
            s.effective_ui_upscale_method().label().to_string(),
            if s.ui_upscale_scale <= 1 {
                "1x (Off)".to_string()
            } else {
                format!("{}x", s.ui_upscale_scale)
            },
            if s.allow_loose_hd_packs {
                "ON".to_string()
            } else {
                "OFF".to_string()
            },
            s.scene_upscale_filter.label().to_string(),
            format!("{}%", (s.scene_upscale_strength * 100.0).round() as u32),
        ];

        let rows = [
            SettingsRowView {
                index: 0,
                label: "Master Volume",
                value_text: &vals[0],
                bar_fill: Some(s.master_volume),
                selected: self.settings_selected == 0,
            },
            SettingsRowView {
                index: 1,
                label: "BGM Volume",
                value_text: &vals[1],
                bar_fill: Some(s.bgm_volume),
                selected: self.settings_selected == 1,
            },
            SettingsRowView {
                index: 2,
                label: "SE / UI SFX Volume",
                value_text: &vals[2],
                bar_fill: Some(s.se_volume),
                selected: self.settings_selected == 2,
            },
            SettingsRowView {
                index: 3,
                label: "Voice Volume",
                value_text: &vals[3],
                bar_fill: Some(s.voice_volume),
                selected: self.settings_selected == 3,
            },
            SettingsRowView {
                index: 4,
                label: "Typewriter Speed",
                value_text: &vals[4],
                bar_fill: Some((s.typewriter_chars_per_sec - 10.0) / 230.0),
                selected: self.settings_selected == 4,
            },
            SettingsRowView {
                index: 5,
                label: "Auto-Advance Delay",
                value_text: &vals[5],
                bar_fill: Some((s.auto_advance_delay_secs - 0.2) / 5.8),
                selected: self.settings_selected == 5,
            },
            SettingsRowView {
                index: 6,
                label: "Skip Unread Dialogue",
                value_text: &vals[6],
                bar_fill: None,
                selected: self.settings_selected == 6,
            },
            SettingsRowView {
                index: 7,
                label: "Unlock All Gallery & Flow",
                value_text: &vals[7],
                bar_fill: None,
                selected: self.settings_selected == 7,
            },
            SettingsRowView {
                index: 8,
                label: "Display Font (.ttf/.otf)",
                value_text: &vals[8],
                bar_fill: None,
                selected: self.settings_selected == 8,
            },
            SettingsRowView {
                index: 9,
                label: "Show Ruby / Furigana",
                value_text: &vals[9],
                bar_fill: None,
                selected: self.settings_selected == 9,
            },
            SettingsRowView {
                index: 10,
                label: "Dialogue Font Scale",
                value_text: &vals[10],
                bar_fill: Some((s.font_scale - 0.8) / 0.6),
                selected: self.settings_selected == 10,
            },
            SettingsRowView {
                index: 11,
                label: "Dialogue Box Opacity",
                value_text: &vals[11],
                bar_fill: Some((s.dialogue_box_opacity - 0.35) / 0.65),
                selected: self.settings_selected == 11,
            },
            SettingsRowView {
                index: 12,
                label: "Confirm Destructive Actions",
                value_text: &vals[12],
                bar_fill: None,
                selected: self.settings_selected == 12,
            },
            SettingsRowView {
                index: 13,
                label: "Display Mode",
                value_text: &vals[13],
                bar_fill: None,
                selected: self.settings_selected == 13,
            },
            SettingsRowView {
                index: 14,
                label: "In-Game UI Mode",
                value_text: &vals[14],
                bar_fill: None,
                selected: self.settings_selected == 14,
            },
            SettingsRowView {
                index: 15,
                label: "UI Texture Upscale",
                value_text: &vals[15],
                bar_fill: None,
                selected: self.settings_selected == 15,
            },
            SettingsRowView {
                index: 16,
                label: "UI Upscale Scale",
                value_text: &vals[16],
                bar_fill: None,
                selected: self.settings_selected == 16,
            },
            SettingsRowView {
                index: 17,
                label: "Loose HD UI Packs",
                value_text: &vals[17],
                bar_fill: None,
                selected: self.settings_selected == 17,
            },
            SettingsRowView {
                index: 18,
                label: "Scene GPU Sharpen",
                value_text: &vals[18],
                bar_fill: None,
                selected: self.settings_selected == 18,
            },
            SettingsRowView {
                index: 19,
                label: "Scene Sharpen Strength",
                value_text: &vals[19],
                bar_fill: Some(s.scene_upscale_strength),
                selected: self.settings_selected == 19,
            },
        ];

        let footer = "Settings auto-saved";
        let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
        self.choice_hit_rects = push_settings_overlay_ui_styled(
            ui_quads,
            &mut self.glyph_atlas,
            &rows,
            footer,
            vp_scale,
            &ui_style,
        );
    }
}
