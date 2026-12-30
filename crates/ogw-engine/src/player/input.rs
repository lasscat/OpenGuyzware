use ogw_gfx::{
    TouchHudButton, HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_BACK, HIT_CONFIRM_CANCEL,
    HIT_CONFIRM_OK, HIT_DELETE_BASE, SETTINGS_SLIDER_X,
};

use super::{
    AudioOutputBackend, GalleryTab, PendingConfirmAction, PlayerAction, PlayerOverlayMode,
    TitleMenuItem, VnPlayerCore, SAVE_TOTAL_ROWS, SETTINGS_ROW_COUNT,
};
use crate::assets::UiSfxKind;
use crate::scene::RuntimeBlock;

impl VnPlayerCore {
    /// Unified high-level player action handler (keyboard, gamepad, and Android touch gestures).
    pub fn handle_action(&mut self, action: PlayerAction, audio: &mut impl AudioOutputBackend) {
        if self.pending_confirm.is_some() {
            self.handle_confirm_action(action, audio);
            return;
        }
        // Global overlay shortcut actions work from any screen
        match action {
            PlayerAction::ToggleDebugOverlay => {
                self.debug_overlay_visible = !self.debug_overlay_visible;
                return;
            }
            PlayerAction::ToggleVisualDebugBounds => {
                self.visual_debug_bounds_visible = !self.visual_debug_bounds_visible;
                self.notify(if self.visual_debug_bounds_visible {
                    "Visual Debug Bounds: ON"
                } else {
                    "Visual Debug Bounds: OFF"
                });
                return;
            }
            PlayerAction::DumpDiagnosticSnapshot => {
                self.diagnostic_dump_requested = true;
                return;
            }
            PlayerAction::OpenTitleMenu => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                if self.overlay_mode == PlayerOverlayMode::TitleMenu {
                    if self.runtime.state().gen3.progression.hub_active {
                        self.overlay_mode = PlayerOverlayMode::Gen3Hub;
                    } else if *self.runtime.block() != RuntimeBlock::Halted {
                        self.overlay_mode = PlayerOverlayMode::InGame;
                    }
                } else {
                    self.enter_title_screen(audio);
                }
                return;
            }
            PlayerAction::OpenFlowchart => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                let ret = match self.overlay_mode {
                    PlayerOverlayMode::InGame => PlayerOverlayMode::InGame,
                    PlayerOverlayMode::Gen3Hub => PlayerOverlayMode::Gen3Hub,
                    _ => PlayerOverlayMode::TitleMenu,
                };
                self.open_flowchart(ret);
                return;
            }
            PlayerAction::OpenGallery => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                let ret = match self.overlay_mode {
                    PlayerOverlayMode::InGame => PlayerOverlayMode::InGame,
                    PlayerOverlayMode::Gen3Hub => PlayerOverlayMode::Gen3Hub,
                    _ => PlayerOverlayMode::TitleMenu,
                };
                self.open_gallery(ret);
                return;
            }
            PlayerAction::OpenSettings => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                let ret = match self.overlay_mode {
                    PlayerOverlayMode::InGame => PlayerOverlayMode::InGame,
                    PlayerOverlayMode::Gen3Hub => PlayerOverlayMode::Gen3Hub,
                    _ => PlayerOverlayMode::TitleMenu,
                };
                self.open_settings(ret);
                return;
            }
            _ => {}
        }

        match self.overlay_mode {
            PlayerOverlayMode::TitleMenu => self.handle_title_action(action, audio),
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                self.handle_load_slot_action(action, audio)
            }
            PlayerOverlayMode::Flowchart => self.handle_flowchart_action(action, audio),
            PlayerOverlayMode::Gallery => self.handle_gallery_action(action, audio),
            PlayerOverlayMode::Settings => self.handle_settings_action(action, audio),
            PlayerOverlayMode::Gen3Hub => self.handle_gen3_hub_action(action, audio),
            PlayerOverlayMode::InGame => self.handle_ingame_action(action, audio),
        }
    }

    fn handle_ingame_action(&mut self, action: PlayerAction, audio: &mut impl AudioOutputBackend) {
        match action {
            PlayerAction::Advance => {
                if self.inventory_open {
                    self.inventory_open = false;
                    return;
                }
                if self.gallery_ui.return_to_movie_theater
                    && *self.runtime.block() == RuntimeBlock::Movie
                {
                    if self.movie_loading {
                        return;
                    }
                    let _ = self.runtime.skip_movie();
                    self.active_video_frame_key = None;
                    self.movie_loading = false;
                    self.gallery_ui.return_to_movie_theater = false;
                    self.overlay_mode = PlayerOverlayMode::Gallery;
                    self.gallery_ui.tab = GalleryTab::Movies;
                    return;
                }
                if *self.runtime.block() == RuntimeBlock::Movie && self.movie_loading {
                    return;
                }
                if *self.runtime.block() == RuntimeBlock::Halted {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    if self.should_enter_gen3_hub_on_halt() {
                        self.enter_gen3_hub(audio);
                    } else {
                        self.enter_title_screen(audio);
                    }
                    return;
                }
                let _ = self.runtime.advance();
                self.dispatch_audio(audio);
            }
            PlayerAction::CancelOrHideUi => {
                if self.gallery_ui.return_to_movie_theater
                    && *self.runtime.block() == RuntimeBlock::Movie
                {
                    let _ = self.runtime.skip_movie();
                    self.active_video_frame_key = None;
                    self.movie_loading = false;
                    self.gallery_ui.return_to_movie_theater = false;
                    self.overlay_mode = PlayerOverlayMode::Gallery;
                    self.gallery_ui.tab = GalleryTab::Movies;
                } else if self.inventory_open {
                    self.inventory_open = false;
                } else if self.runtime.backlog_open {
                    self.runtime.backlog_open = false;
                } else if self.runtime.collapse_mp_topic() {
                    // Returned from Toradora OP 803 intensity submenu to topic list
                } else {
                    self.runtime.toggle_ui_hidden();
                }
            }
            PlayerAction::NavigateUp | PlayerAction::NavigateLeft => {
                if self.runtime.backlog_open {
                    self.scroll_backlog(1);
                } else {
                    self.runtime.move_choice_selection(-1);
                }
            }
            PlayerAction::NavigateDown | PlayerAction::NavigateRight => {
                if self.runtime.backlog_open {
                    self.scroll_backlog(-1);
                } else {
                    self.runtime.move_choice_selection(1);
                }
            }
            PlayerAction::ChooseIndex(idx) => {
                if self.runtime.choose(idx).is_ok() {
                    self.dispatch_audio(audio);
                }
            }
            PlayerAction::ToggleAuto => {
                self.runtime.toggle_auto();
                self.notify(if self.runtime.auto_mode {
                    "Auto Mode: ON"
                } else {
                    "Auto Mode: OFF"
                });
            }
            PlayerAction::ToggleSkipRead => {
                self.runtime.toggle_skip_read();
                let label = if self.runtime.skip_unread {
                    "Skip-All"
                } else {
                    "Skip-Read"
                };
                self.notify(if self.runtime.skip_read_mode {
                    format!("{label} Mode: ON")
                } else {
                    format!("{label} Mode: OFF")
                });
            }
            PlayerAction::ToggleBacklog => {
                self.runtime.toggle_backlog();
            }
            PlayerAction::ScrollBacklog(delta) => {
                self.scroll_backlog(delta);
            }
            PlayerAction::ToggleUiHidden => {
                self.runtime.toggle_ui_hidden();
            }
            PlayerAction::ToggleInventory => {
                self.inventory_open = !self.inventory_open;
            }
            PlayerAction::QuickSave => {
                self.quick_save();
            }
            PlayerAction::QuickLoad => {
                self.quick_load(audio);
            }
            PlayerAction::SwitchDisc => {
                self.switch_next_disc(audio);
            }
            PlayerAction::ToggleSaveModal => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_save_slot_overlay(PlayerOverlayMode::InGame);
            }
            PlayerAction::ToggleDebugOverlay
            | PlayerAction::ToggleVisualDebugBounds
            | PlayerAction::DumpDiagnosticSnapshot
            | PlayerAction::OpenTitleMenu
            | PlayerAction::OpenFlowchart
            | PlayerAction::OpenGallery
            | PlayerAction::OpenSettings
            | PlayerAction::SnapFreePhoto => {}
        }
    }

    /// Handles mouse-wheel scrolling across Backlog, Flowchart, Gallery lists, Save/Load pages, and Settings.
    pub fn handle_mouse_wheel(&mut self, delta_lines: i32, audio: &mut dyn AudioOutputBackend) {
        if delta_lines == 0 {
            return;
        }
        match self.overlay_mode {
            PlayerOverlayMode::InGame => {
                if self.runtime.backlog_open || delta_lines > 0 {
                    self.scroll_backlog(delta_lines as isize);
                }
            }
            PlayerOverlayMode::Flowchart => {
                self.flowchart_scroll.1 =
                    (self.flowchart_scroll.1 - delta_lines as f32 * 24.0).max(0.0);
            }
            PlayerOverlayMode::Gallery => {
                if self.gallery_ui.tab == GalleryTab::FreePhoto {
                    self.handle_pinch_zoom((delta_lines as f32 * 0.12).clamp(-0.45, 0.45));
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                } else {
                    let step = if self.gallery_ui.tab == GalleryTab::Cg {
                        if delta_lines > 0 {
                            -3
                        } else {
                            3
                        }
                    } else if delta_lines > 0 {
                        -1
                    } else {
                        1
                    };
                    self.step_gallery_selection(step);
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
            }
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                let total_pages = SAVE_TOTAL_ROWS.div_ceil(6) as i32;
                let page = (self.load_slot_selected / 6) as i32;
                let delta_page = if delta_lines > 0 { -1 } else { 1 };
                let next_page = (page + delta_page).rem_euclid(total_pages) as usize;
                self.load_slot_selected = next_page * 6;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerOverlayMode::Settings => {
                let step = if delta_lines > 0 {
                    SETTINGS_ROW_COUNT - 1
                } else {
                    1
                };
                self.settings_selected = (self.settings_selected + step) % SETTINGS_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerOverlayMode::Gen3Hub => {
                let delta = if delta_lines > 0 { -1 } else { 1 };
                self.step_gen3_hub_scroll(delta);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerOverlayMode::TitleMenu => {}
        }
    }

    /// Handles pointer hover movement in physical surface pixels.
    pub fn handle_pointer_moved(&mut self, px: f32, py: f32) {
        let Some((vx, vy)) = self.last_viewport.physical_to_virtual(px, py) else {
            return;
        };
        if let Some((pending, _)) = self.pending_confirm {
            if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                match hit.index {
                    HIT_CONFIRM_OK => self.pending_confirm = Some((pending, true)),
                    HIT_CONFIRM_CANCEL => self.pending_confirm = Some((pending, false)),
                    _ => {}
                }
            }
            return;
        }
        match self.overlay_mode {
            PlayerOverlayMode::TitleMenu => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    if hit.index < TitleMenuItem::ALL.len() {
                        self.title_selected = hit.index;
                    }
                }
            }
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    if hit.index < SAVE_TOTAL_ROWS {
                        self.load_slot_selected = hit.index;
                    }
                }
            }
            PlayerOverlayMode::Settings => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    if hit.index < SETTINGS_ROW_COUNT {
                        self.settings_selected = hit.index;
                    }
                }
            }
            PlayerOverlayMode::Flowchart
            | PlayerOverlayMode::Gallery
            | PlayerOverlayMode::Gen3Hub => {}
            PlayerOverlayMode::InGame => {
                if self.runtime.backlog_open || self.runtime.ui_hidden || self.inventory_open {
                    return;
                }
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let mut preview_changed = false;
                    if let Some(ref mut ch) = self.runtime.host_mut().state.choice {
                        ch.selected = hit.index;
                    } else if let Some(ref mut ois) = self.runtime.host_mut().state.ois_choice {
                        ois.selected = hit.index;
                    } else if let Some(ref mut ms) = self.runtime.host_mut().state.map_select {
                        let clamped = hit.index.min(ms.places.len().saturating_sub(1));
                        if ms.selected != clamped {
                            ms.selected = clamped;
                            preview_changed = true;
                        }
                    } else if let Some(ref mut mp) = self.runtime.host_mut().state.mp_topic_menu {
                        if mp.expanded_topic.is_some() {
                            mp.selected_option = hit.index;
                        } else {
                            mp.selected_topic = hit.index;
                        }
                    }
                    if preview_changed {
                        self.runtime.sync_toradora_map_preview_zone();
                    }
                }
            }
        }
    }

    /// Handles a primary pointer click or touch tap in physical surface pixels.
    pub fn handle_pointer_tap(
        &mut self,
        px: f32,
        py: f32,
        audio: &mut impl AudioOutputBackend,
    ) -> Option<TouchHudButton> {
        let Some((vx, vy)) = self.last_viewport.physical_to_virtual(px, py) else {
            if self.overlay_mode == PlayerOverlayMode::InGame && self.runtime.ui_hidden {
                self.runtime.ui_hidden = false;
            }
            return None;
        };

        // Route active confirmation dialog clicks/taps before underlying overlays
        if self.pending_confirm.is_some() {
            if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                match hit.index {
                    HIT_CONFIRM_OK | HIT_ACTION_A | 0 => {
                        self.handle_confirm_action(PlayerAction::ChooseIndex(0), audio)
                    }
                    HIT_CONFIRM_CANCEL | HIT_ACTION_B | HIT_BACK | 1 => {
                        self.handle_confirm_action(PlayerAction::ChooseIndex(1), audio)
                    }
                    _ => {}
                }
            }
            return None;
        }

        // Route clicks/taps to active native overlay first
        match self.overlay_mode {
            PlayerOverlayMode::TitleMenu => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    if idx < TitleMenuItem::ALL.len() {
                        self.title_selected = idx;
                        self.activate_title_item(idx, audio);
                    }
                }
                return None;
            }
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    if idx == HIT_BACK {
                        self.play_ui_sfx(UiSfxKind::Cancel, audio);
                        self.overlay_mode = self.return_mode;
                    } else if idx == HIT_ACTION_A && self.return_mode == PlayerOverlayMode::InGame {
                        self.overlay_mode = if self.overlay_mode == PlayerOverlayMode::SaveSlot {
                            PlayerOverlayMode::LoadSlot
                        } else {
                            PlayerOverlayMode::SaveSlot
                        };
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    } else if idx == HIT_ACTION_B {
                        // Previous page (6 slots per page)
                        let page = self.load_slot_selected / 6;
                        let next_page = (page + 2 - 1) % 2;
                        self.load_slot_selected = next_page * 6;
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    } else if idx == HIT_ACTION_C {
                        // Next page
                        let page = self.load_slot_selected / 6;
                        let next_page = (page + 1) % 2;
                        self.load_slot_selected = next_page * 6;
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    } else if idx >= HIT_DELETE_BASE {
                        let row = idx - HIT_DELETE_BASE;
                        if (1..SAVE_TOTAL_ROWS).contains(&row) {
                            let slot = row - 1;
                            if self.save_manager.slot_path(slot).is_file() {
                                self.request_confirm(PendingConfirmAction::DeleteSave(slot), audio);
                            }
                        }
                    } else if idx < SAVE_TOTAL_ROWS {
                        self.load_slot_selected = idx;
                        self.activate_load_slot_row(idx, audio);
                    }
                }
                return None;
            }
            PlayerOverlayMode::Flowchart => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    if idx == HIT_BACK {
                        self.play_ui_sfx(UiSfxKind::Cancel, audio);
                        self.overlay_mode = self.return_mode;
                    } else if idx == HIT_ACTION_A {
                        self.jump_to_selected_flowchart_node(audio);
                    } else if idx < HIT_BACK {
                        if self.flowchart_selected == idx {
                            self.jump_to_selected_flowchart_node(audio);
                        } else {
                            self.flowchart_selected = idx;
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                    }
                }
                return None;
            }
            PlayerOverlayMode::Gallery => {
                self.handle_gallery_tap(vx, vy, audio);
                return None;
            }
            PlayerOverlayMode::Gen3Hub => {
                self.handle_gen3_hub_tap(vx, vy, audio);
                return None;
            }
            PlayerOverlayMode::Settings => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    if idx == HIT_BACK {
                        self.flush_pending_settings_save();
                        self.play_ui_sfx(UiSfxKind::Cancel, audio);
                        self.overlay_mode = self.return_mode;
                    } else if idx < SETTINGS_ROW_COUNT {
                        self.settings_selected = idx;
                        if !self.set_settings_slider_from_virtual_x(idx, vx, audio) {
                            let is_slider = idx <= 5 || idx == 10 || idx == 11 || idx == 19;
                            let dir = if is_slider && vx < SETTINGS_SLIDER_X {
                                -1
                            } else {
                                1
                            };
                            self.adjust_setting_row(idx, dir, audio);
                        }
                    }
                }
                return None;
            }
            PlayerOverlayMode::InGame => {}
        }

        if self.runtime.ui_hidden {
            self.runtime.ui_hidden = false;
            return None;
        }

        // 1. Mobile Touch HUD bar buttons
        if self.show_touch_hud {
            if let Some(hud_hit) = self.hud_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                let btn = hud_hit.button;
                match btn {
                    TouchHudButton::Menu => {
                        self.handle_action(PlayerAction::OpenTitleMenu, audio);
                    }
                    TouchHudButton::Auto => self.handle_action(PlayerAction::ToggleAuto, audio),
                    TouchHudButton::SkipRead => {
                        self.handle_action(PlayerAction::ToggleSkipRead, audio)
                    }
                    TouchHudButton::Backlog => {
                        self.handle_action(PlayerAction::ToggleBacklog, audio)
                    }
                    TouchHudButton::QuickSave => self.handle_action(PlayerAction::QuickSave, audio),
                    TouchHudButton::QuickLoad => self.handle_action(PlayerAction::QuickLoad, audio),
                    TouchHudButton::HideUi => {
                        self.handle_action(PlayerAction::ToggleUiHidden, audio)
                    }
                    TouchHudButton::SwitchDisc => {
                        self.handle_action(PlayerAction::SwitchDisc, audio)
                    }
                }
                return Some(btn);
            }
        }

        if self.inventory_open {
            self.inventory_open = false;
            return None;
        }
        if self.runtime.backlog_open {
            if let Some(hit) = self.backlog_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                let entry_idx = hit.index;
                self.replay_backlog_entry(entry_idx, audio);
                return None;
            }
            self.runtime.backlog_open = false;
            return None;
        }

        match *self.runtime.block() {
            RuntimeBlock::Choice | RuntimeBlock::OisChoice | RuntimeBlock::MpTopicMenu => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    let _ = self.runtime.choose(idx);
                    self.dispatch_audio(audio);
                    return None;
                }
                if *self.runtime.block() == RuntimeBlock::OisChoice {
                    if let Some(l2d_hit) = self.runtime.hit_test_live2d_virtual(vx, vy) {
                        self.notify(format!(
                            "O.I.S. Hit: {} (Zone {})",
                            l2d_hit.mask_name, l2d_hit.zone_index
                        ));
                    }
                }
            }
            RuntimeBlock::MapSelect => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    let _ = self.runtime.select_map_place(idx);
                    self.dispatch_audio(audio);
                    return None;
                }
            }
            RuntimeBlock::AaaChoice => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    let _ = self.runtime.resolve_aaa_choice(idx);
                    self.dispatch_audio(audio);
                    return None;
                }
            }
            RuntimeBlock::Tsukkomi => {
                let _ = self.runtime.click_tsukkomi_virtual(vx, vy);
                self.dispatch_audio(audio);
            }
            _ => {
                if self.runtime.state().ois_active
                    && !self.runtime.state().live2d_portraits.is_empty()
                    && vy < 184.0
                {
                    if let Some(l2d_hit) = self.runtime.hit_test_live2d_virtual(vx, vy) {
                        self.notify(format!(
                            "O.I.S. Hit: {} (Zone {})",
                            l2d_hit.mask_name, l2d_hit.zone_index
                        ));
                        return None;
                    }
                }
                self.handle_ingame_action(PlayerAction::Advance, audio);
            }
        }
        None
    }
}
