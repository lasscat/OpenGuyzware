use ogw_engine::{PlayerAction, PlayerOverlayMode, RuntimeBlock};
use winit::keyboard::KeyCode;
use winit::window::{Fullscreen, Window};

use crate::app::{AppMode, DesktopApp};
use crate::companion::sync_dialogue_snapshot;
use crate::library_ui::move_library_selection;

const FLOWCHART_DRAG_THRESHOLD_PX: f32 = 6.0;

/// Distinguishes short clicks (node selection/jump) from left-drag panning on the Flowchart overlay.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct FlowchartDragTracker {
    active: bool,
    dragging: bool,
    start_px: (f32, f32),
    last_px: (f32, f32),
}

impl FlowchartDragTracker {
    pub(crate) fn begin(&mut self, px: f32, py: f32) {
        self.active = true;
        self.dragging = false;
        self.start_px = (px, py);
        self.last_px = (px, py);
    }

    /// Updates drag position and returns `(dx_virtual, dy_virtual)` for `pan_flowchart`
    /// once pointer displacement exceeds [`FLOWCHART_DRAG_THRESHOLD_PX`].
    pub(crate) fn move_to(&mut self, px: f32, py: f32, viewport_scale: f32) -> Option<(f32, f32)> {
        if !self.active {
            return None;
        }
        if !self.dragging {
            let total_dx = px - self.start_px.0;
            let total_dy = py - self.start_px.1;
            if total_dx.hypot(total_dy) < FLOWCHART_DRAG_THRESHOLD_PX {
                return None;
            }
            self.dragging = true;
        }
        let dx = px - self.last_px.0;
        let dy = py - self.last_px.1;
        self.last_px = (px, py);
        let scale = viewport_scale.max(0.01);
        Some((-dx / scale, -dy / scale))
    }

    /// Finishes the pointer gesture. Returns `Some((px, py))` if it was a short click,
    /// or `None` if it was consumed as a drag pan or no gesture was active.
    pub(crate) fn end(&mut self, px: f32, py: f32) -> Option<(f32, f32)> {
        if !self.active {
            return None;
        }
        let was_dragging = self.dragging;
        self.cancel();
        if was_dragging {
            None
        } else {
            Some((px, py))
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.active = false;
        self.dragging = false;
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active
    }
}

/// Accumulates fractional trackpad/wheel scroll deltas into crisp integer line steps.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct WheelAccumulator {
    pending: f32,
}

impl WheelAccumulator {
    pub(crate) fn accumulate(&mut self, delta_lines: f32) -> i32 {
        if delta_lines.abs() < f32::EPSILON {
            return 0;
        }
        // Reset residual when scroll direction reverses for snappy response.
        if (self.pending > 0.0 && delta_lines < 0.0) || (self.pending < 0.0 && delta_lines > 0.0) {
            self.pending = 0.0;
        }
        self.pending += delta_lines;
        let steps = self.pending.trunc() as i32;
        self.pending -= steps as f32;
        steps
    }
}

pub(crate) fn set_window_fullscreen(window: &Window, fullscreen: bool) {
    let target = if fullscreen {
        Some(Fullscreen::Borderless(None))
    } else {
        None
    };
    if window.fullscreen().is_some() != fullscreen {
        window.set_fullscreen(target);
    }
}

impl DesktopApp {
    pub(crate) fn handle_library_key(&mut self, code: KeyCode) {
        self.library_view_cache.ensure_visible(
            &self.library,
            &self.library_filter,
            self.library_platform_filter,
            self.library_sort_order,
        );
        let visible_ids = &self.library_view_cache.visible_ids;
        let cols = self.library_grid_cols.max(1) as isize;
        match code {
            KeyCode::ArrowLeft => {
                if let Some(next) =
                    move_library_selection(visible_ids, self.library_selected.as_deref(), -1)
                {
                    self.library_selected = Some(next);
                }
            }
            KeyCode::ArrowRight => {
                if let Some(next) =
                    move_library_selection(visible_ids, self.library_selected.as_deref(), 1)
                {
                    self.library_selected = Some(next);
                }
            }
            KeyCode::ArrowUp => {
                if let Some(next) =
                    move_library_selection(visible_ids, self.library_selected.as_deref(), -cols)
                {
                    self.library_selected = Some(next);
                }
            }
            KeyCode::ArrowDown => {
                if let Some(next) =
                    move_library_selection(visible_ids, self.library_selected.as_deref(), cols)
                {
                    self.library_selected = Some(next);
                }
            }
            KeyCode::Enter => {
                if let Some(sel) = self.library_selected.clone() {
                    let can_launch = self
                        .library_view_cache
                        .status_for(&sel)
                        .is_some_and(|s| s.has_available_disc);
                    if can_launch {
                        self.launch_from_library(&sel, AppMode::Playable);
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_playable_key(&mut self, code: KeyCode) {
        if code == KeyCode::F1 {
            self.switch_mode(AppMode::Explorer);
            return;
        }
        let Some(ref mut vn) = self.vn else {
            return;
        };
        match code {
            KeyCode::Space | KeyCode::Enter => {
                let prev_mode = vn.core.overlay_mode;
                let companion_syncing =
                    self.companion.is_connected() && self.companion.config.sync_enabled;
                let before = companion_syncing.then(|| sync_dialogue_snapshot(vn));
                vn.handle_action(PlayerAction::Advance, &mut self.audio);
                if prev_mode == PlayerOverlayMode::Flowchart
                    && vn.core.overlay_mode == PlayerOverlayMode::InGame
                {
                    self.companion.clear_pending_text_sync();
                    let disc_id = vn.core.runtime.host().disc_id().to_string();
                    let sid = vn.core.runtime.vm().state().script_id;
                    let script_stem = vn
                        .core
                        .runtime
                        .host()
                        .resolved_scripts()
                        .get(sid)
                        .map(|r| r.stem.clone())
                        .unwrap_or_default();
                    let source_path = vn.core.runtime.host().vfs().umd().source_path();
                    self.companion
                        .teleport_for_script(&disc_id, &script_stem, Some(source_path));
                } else if let Some(before) = before {
                    let after = sync_dialogue_snapshot(vn);
                    self.companion.on_synced_advance(before, after, false);
                }
            }
            KeyCode::KeyP => {
                if *vn.core.runtime.block() == RuntimeBlock::Movie {
                    vn.toggle_movie_pause(&self.audio);
                }
            }
            KeyCode::ArrowUp => {
                vn.handle_action(PlayerAction::NavigateUp, &mut self.audio);
                self.companion
                    .mirror_player_action(PlayerAction::NavigateUp);
            }
            KeyCode::ArrowDown => {
                vn.handle_action(PlayerAction::NavigateDown, &mut self.audio);
                self.companion
                    .mirror_player_action(PlayerAction::NavigateDown);
            }
            KeyCode::ArrowLeft => {
                vn.handle_action(PlayerAction::NavigateLeft, &mut self.audio);
                self.companion
                    .mirror_player_action(PlayerAction::NavigateLeft);
            }
            KeyCode::ArrowRight => {
                vn.handle_action(PlayerAction::NavigateRight, &mut self.audio);
                self.companion
                    .mirror_player_action(PlayerAction::NavigateRight);
            }
            KeyCode::KeyA => {
                vn.handle_action(PlayerAction::ToggleAuto, &mut self.audio);
            }
            KeyCode::KeyS | KeyCode::Tab => {
                vn.handle_action(PlayerAction::ToggleSkipRead, &mut self.audio);
            }
            KeyCode::KeyB | KeyCode::KeyL => {
                vn.handle_action(PlayerAction::ToggleBacklog, &mut self.audio);
                self.companion
                    .mirror_player_action(PlayerAction::ToggleBacklog);
            }
            KeyCode::KeyH => {
                vn.handle_action(PlayerAction::ToggleUiHidden, &mut self.audio);
            }
            KeyCode::KeyI => {
                vn.handle_action(PlayerAction::ToggleInventory, &mut self.audio);
            }
            KeyCode::KeyF => {
                if vn.core.overlay_mode == PlayerOverlayMode::Flowchart {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                    self.companion
                        .mirror_player_action(PlayerAction::CancelOrHideUi);
                } else {
                    vn.stop_movie(&mut self.audio);
                    vn.handle_action(PlayerAction::OpenFlowchart, &mut self.audio);
                }
            }
            KeyCode::KeyG => {
                if vn.core.overlay_mode == PlayerOverlayMode::Gallery {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                    self.companion
                        .mirror_player_action(PlayerAction::CancelOrHideUi);
                } else {
                    vn.stop_movie(&mut self.audio);
                    vn.handle_action(PlayerAction::OpenGallery, &mut self.audio);
                }
            }
            KeyCode::KeyO => {
                if vn.core.overlay_mode == PlayerOverlayMode::Settings {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                    self.companion
                        .mirror_player_action(PlayerAction::CancelOrHideUi);
                } else {
                    vn.handle_action(PlayerAction::OpenSettings, &mut self.audio);
                }
            }
            KeyCode::Escape => {
                if vn.core.overlay_mode != PlayerOverlayMode::InGame {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                    self.companion
                        .mirror_player_action(PlayerAction::CancelOrHideUi);
                } else if vn.chapter_picker_open {
                    vn.chapter_picker_open = false;
                } else if vn.core.inventory_open {
                    vn.core.inventory_open = false;
                } else if vn.core.runtime.backlog_open {
                    vn.core.runtime.backlog_open = false;
                } else if vn.core.runtime.collapse_mp_topic() {
                    // Closed OP 803 intensity submenu
                } else if vn.core.runtime.ui_hidden {
                    vn.core.runtime.ui_hidden = false;
                } else {
                    vn.handle_action(PlayerAction::OpenTitleMenu, &mut self.audio);
                }
            }
            KeyCode::F2 => {
                self.companion.clear_pending_text_sync();
                vn.stop_movie(&mut self.audio);
                self.audio.stop_vn_all();
                if vn.core.runtime.host().resolved_scripts().len() > 1 {
                    let disc_id = vn.core.runtime.host().disc_id().to_string();
                    let script_stem = vn.core.runtime.host().resolved_scripts()[1].stem.clone();
                    let _ = vn.core.runtime.start_script_id(1);
                    vn.core.overlay_mode = PlayerOverlayMode::InGame;
                    vn.notify("Jumped to Script #1");
                    let source_path = vn.core.runtime.host().vfs().umd().source_path();
                    self.companion
                        .teleport_for_script(&disc_id, &script_stem, Some(source_path));
                }
            }
            KeyCode::F3 => {
                vn.chapter_picker_open = !vn.chapter_picker_open;
            }
            KeyCode::F4 => {
                vn.stop_movie(&mut self.audio);
                vn.handle_action(PlayerAction::OpenTitleMenu, &mut self.audio);
            }
            KeyCode::F5 => {
                if let Some(ref gpu) = self.gpu {
                    if vn.core.overlay_mode == PlayerOverlayMode::InGame {
                        vn.refresh_gpu_thumbnail(&gpu.device, &gpu.queue, &gpu.compositor);
                    }
                }
                vn.quick_save();
                let disc_id = vn.core.runtime.host().disc_id().to_string();
                self.companion.sync_quick_save(&disc_id);
            }
            KeyCode::F6 => {
                if matches!(
                    vn.core.overlay_mode,
                    PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot
                ) {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                    self.companion
                        .mirror_player_action(PlayerAction::CancelOrHideUi);
                } else {
                    if let Some(ref gpu) = self.gpu {
                        if vn.core.overlay_mode == PlayerOverlayMode::InGame {
                            vn.refresh_gpu_thumbnail(&gpu.device, &gpu.queue, &gpu.compositor);
                        }
                    }
                    let return_mode = if vn.core.overlay_mode == PlayerOverlayMode::Gen3Hub {
                        PlayerOverlayMode::Gen3Hub
                    } else {
                        PlayerOverlayMode::InGame
                    };
                    vn.core.open_save_slot_overlay(return_mode);
                }
            }
            KeyCode::F7 => {
                vn.handle_action(PlayerAction::OpenSettings, &mut self.audio);
            }
            KeyCode::F8 if self.modifiers.shift_key() => {
                self.companion.panel_open = !self.companion.panel_open;
            }
            KeyCode::F8 => {
                vn.switch_next_disc(&mut self.audio);
            }
            KeyCode::F9 if self.modifiers.shift_key() => {
                if self.reports_ui.open {
                    self.reports_ui.open = false;
                } else {
                    self.reports_ui.open_and_reload();
                }
            }
            KeyCode::F9 => {
                self.companion.clear_pending_text_sync();
                vn.quick_load(&mut self.audio);
                let disc_id = vn.core.runtime.host().disc_id().to_string();
                let source_path = vn.core.runtime.host().vfs().umd().source_path();
                self.companion.sync_quick_load(&disc_id, Some(source_path));
            }
            KeyCode::F10 if self.modifiers.shift_key() => {
                vn.handle_action(PlayerAction::ToggleVisualDebugBounds, &mut self.audio);
            }
            KeyCode::F10 => vn.handle_action(PlayerAction::ToggleDebugOverlay, &mut self.audio),
            KeyCode::F11 if self.modifiers.shift_key() => {
                vn.open_human_flag_modal();
            }
            KeyCode::F11 => vn.handle_action(PlayerAction::DumpDiagnosticSnapshot, &mut self.audio),
            KeyCode::F12 => {
                self.toggle_fullscreen();
                return;
            }
            KeyCode::Digit1
            | KeyCode::Digit2
            | KeyCode::Digit3
            | KeyCode::Digit4
            | KeyCode::Digit5
            | KeyCode::Digit6
            | KeyCode::Digit7
            | KeyCode::Digit8
            | KeyCode::Digit9 => {
                let idx = match code {
                    KeyCode::Digit1 => 0,
                    KeyCode::Digit2 => 1,
                    KeyCode::Digit3 => 2,
                    KeyCode::Digit4 => 3,
                    KeyCode::Digit5 => 4,
                    KeyCode::Digit6 => 5,
                    KeyCode::Digit7 => 6,
                    KeyCode::Digit8 => 7,
                    KeyCode::Digit9 => 8,
                    _ => 0,
                };
                vn.handle_action(PlayerAction::ChooseIndex(idx), &mut self.audio);
            }
            _ => {}
        }
        if vn.core.take_return_to_library_request() {
            self.switch_mode(AppMode::Library);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flowchart_drag_tracker_separates_click_from_pan() {
        let mut tracker = FlowchartDragTracker::default();
        tracker.begin(100.0, 100.0);
        // Sub-threshold jitter should not trigger pan and should still emit a click.
        assert_eq!(tracker.move_to(102.0, 103.0, 2.0), None);
        assert_eq!(tracker.end(102.0, 103.0), Some((102.0, 103.0)));

        // Larger movement triggers drag panning scaled by viewport scale and suppresses click.
        tracker.begin(200.0, 200.0);
        assert_eq!(tracker.move_to(220.0, 210.0, 2.0), Some((-10.0, -5.0)));
        assert_eq!(tracker.move_to(216.0, 218.0, 2.0), Some((2.0, -4.0)));
        assert_eq!(tracker.end(216.0, 218.0), None);
    }

    #[test]
    fn wheel_accumulator_emits_smooth_integer_steps_and_resets_on_reversal() {
        let mut acc = WheelAccumulator::default();
        assert_eq!(acc.accumulate(0.4), 0);
        assert_eq!(acc.accumulate(0.4), 0);
        assert_eq!(acc.accumulate(0.4), 1);
        assert_eq!(acc.accumulate(-0.5), 0);
        assert_eq!(acc.accumulate(-0.6), -1);
    }
}
