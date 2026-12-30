use gilrs::{Axis, Button, Event, EventType, Gilrs};
use ogw_engine::PlayerAction;

const STICK_DEADZONE: f32 = 0.55;
const STICK_REPEAT_SECS: f32 = 0.22;
const SCROLL_REPEAT_SECS: f32 = 0.14;

/// Batched per-frame gamepad input: discrete [`PlayerAction`]s plus overlay scroll lines
/// produced by the Right Stick vertical axis.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GamepadInput {
    pub actions: Vec<PlayerAction>,
    pub scroll_lines: i32,
}

impl GamepadInput {
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.scroll_lines == 0
    }

    pub fn extend(&mut self, other: GamepadInput) {
        self.actions.extend(other.actions);
        self.scroll_lines += other.scroll_lines;
    }
}

/// Maps a standard controller button press into a platform-independent [`PlayerAction`].
pub fn map_gamepad_button(button: Button) -> Option<PlayerAction> {
    match button {
        Button::South => Some(PlayerAction::Advance),
        Button::East => Some(PlayerAction::CancelOrHideUi),
        Button::North => Some(PlayerAction::ToggleAuto),
        Button::West => Some(PlayerAction::ToggleInventory),
        Button::DPadUp => Some(PlayerAction::NavigateUp),
        Button::DPadDown => Some(PlayerAction::NavigateDown),
        Button::DPadLeft => Some(PlayerAction::NavigateLeft),
        Button::DPadRight => Some(PlayerAction::NavigateRight),
        Button::LeftTrigger => Some(PlayerAction::ToggleBacklog),
        Button::RightTrigger => Some(PlayerAction::ToggleSkipRead),
        Button::LeftTrigger2 => Some(PlayerAction::QuickLoad),
        Button::RightTrigger2 => Some(PlayerAction::SwitchDisc),
        Button::Start => Some(PlayerAction::ToggleSaveModal),
        Button::Select => Some(PlayerAction::QuickSave),
        _ => None,
    }
}

/// Stateful analog stick -> discrete navigation repeater (deadzone + repeat rate).
#[derive(Debug, Default)]
pub struct StickRepeater {
    axis_x: f32,
    axis_y: f32,
    active_dir: Option<PlayerAction>,
    repeat_timer: f32,
}

impl StickRepeater {
    pub fn update_axis(&mut self, axis: Axis, value: f32) -> Option<PlayerAction> {
        match axis {
            Axis::LeftStickX => self.axis_x = value,
            Axis::LeftStickY => self.axis_y = value,
            _ => return None,
        }
        let next = self.classify_dir();
        if next != self.active_dir {
            self.active_dir = next;
            self.repeat_timer = STICK_REPEAT_SECS;
            return next;
        }
        None
    }

    pub fn tick(&mut self, dt_seconds: f32) -> Option<PlayerAction> {
        let dir = self.active_dir?;
        self.repeat_timer -= dt_seconds.max(0.0);
        if self.repeat_timer <= 0.0 {
            self.repeat_timer = STICK_REPEAT_SECS;
            return Some(dir);
        }
        None
    }

    fn classify_dir(&self) -> Option<PlayerAction> {
        if self.axis_y.abs() >= self.axis_x.abs() {
            if self.axis_y > STICK_DEADZONE {
                Some(PlayerAction::NavigateUp)
            } else if self.axis_y < -STICK_DEADZONE {
                Some(PlayerAction::NavigateDown)
            } else {
                None
            }
        } else if self.axis_x < -STICK_DEADZONE {
            Some(PlayerAction::NavigateLeft)
        } else if self.axis_x > STICK_DEADZONE {
            Some(PlayerAction::NavigateRight)
        } else {
            None
        }
    }
}

/// Stateful Right Stick vertical repeater emitting discrete line-scroll deltas for overlays
/// (Backlog, Flowchart, Gallery, Save/Load, Settings).
#[derive(Debug, Default)]
pub struct ScrollStickRepeater {
    axis_y: f32,
    active_dir: i32,
    repeat_timer: f32,
}

impl ScrollStickRepeater {
    pub fn update_axis(&mut self, axis: Axis, value: f32) -> i32 {
        if axis != Axis::RightStickY {
            return 0;
        }
        self.axis_y = value;
        let next = if self.axis_y > STICK_DEADZONE {
            1
        } else if self.axis_y < -STICK_DEADZONE {
            -1
        } else {
            0
        };
        if next != self.active_dir {
            self.active_dir = next;
            self.repeat_timer = SCROLL_REPEAT_SECS;
            return next;
        }
        0
    }

    pub fn tick(&mut self, dt_seconds: f32) -> i32 {
        if self.active_dir == 0 {
            return 0;
        }
        self.repeat_timer -= dt_seconds.max(0.0);
        if self.repeat_timer <= 0.0 {
            self.repeat_timer = SCROLL_REPEAT_SECS;
            return self.active_dir;
        }
        0
    }
}

/// Cross-platform desktop gamepad input handler backed by `gilrs`.
/// Degrades gracefully (no-op) on headless systems or when no controller is connected.
pub struct GamepadController {
    gilrs: Option<Gilrs>,
    stick: StickRepeater,
    scroll_stick: ScrollStickRepeater,
}

impl GamepadController {
    pub fn new() -> Self {
        Self {
            gilrs: Gilrs::new().ok(),
            stick: StickRepeater::default(),
            scroll_stick: ScrollStickRepeater::default(),
        }
    }

    /// Returns `true` if `gilrs` initialized successfully on this system.
    pub fn is_available(&self) -> bool {
        self.gilrs.is_some()
    }

    /// Returns `true` if at least one gamepad is currently connected.
    pub fn has_connected_gamepad(&self) -> bool {
        self.gilrs
            .as_ref()
            .is_some_and(|g| g.gamepads().any(|(_, gp)| gp.is_connected()))
    }

    /// Polls all queued gamepad events and analog-stick repeats, returning discrete actions and scroll deltas.
    pub fn poll_inputs(&mut self, dt_seconds: f32) -> GamepadInput {
        let mut input = GamepadInput::default();
        let Some(ref mut gilrs) = self.gilrs else {
            return input;
        };
        while let Some(Event { event, .. }) = gilrs.next_event() {
            match event {
                EventType::ButtonPressed(button, _) => {
                    if let Some(act) = map_gamepad_button(button) {
                        input.actions.push(act);
                    }
                }
                EventType::AxisChanged(axis, value, _) => {
                    if let Some(act) = self.stick.update_axis(axis, value) {
                        input.actions.push(act);
                    }
                    input.scroll_lines += self.scroll_stick.update_axis(axis, value);
                }
                _ => {}
            }
        }
        if let Some(rep) = self.stick.tick(dt_seconds) {
            input.actions.push(rep);
        }
        input.scroll_lines += self.scroll_stick.tick(dt_seconds);
        input
    }

    /// Polls all queued gamepad events and analog-stick repeats, returning ordered [`PlayerAction`]s.
    #[allow(dead_code)]
    pub fn poll_actions(&mut self, dt_seconds: f32) -> Vec<PlayerAction> {
        self.poll_inputs(dt_seconds).actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_standard_controller_buttons_and_analog_stick_repeat() {
        assert_eq!(
            map_gamepad_button(Button::South),
            Some(PlayerAction::Advance)
        );
        assert_eq!(
            map_gamepad_button(Button::East),
            Some(PlayerAction::CancelOrHideUi)
        );
        assert_eq!(
            map_gamepad_button(Button::LeftTrigger),
            Some(PlayerAction::ToggleBacklog)
        );
        assert_eq!(
            map_gamepad_button(Button::RightTrigger),
            Some(PlayerAction::ToggleSkipRead)
        );
        assert_eq!(
            map_gamepad_button(Button::Start),
            Some(PlayerAction::ToggleSaveModal)
        );
        assert_eq!(
            map_gamepad_button(Button::Select),
            Some(PlayerAction::QuickSave)
        );
        assert_eq!(
            map_gamepad_button(Button::RightTrigger2),
            Some(PlayerAction::SwitchDisc)
        );

        let mut stick = StickRepeater::default();
        assert_eq!(stick.update_axis(Axis::LeftStickY, 0.2), None);
        assert_eq!(
            stick.update_axis(Axis::LeftStickY, 0.8),
            Some(PlayerAction::NavigateUp)
        );
        assert_eq!(stick.tick(0.1), None);
        assert_eq!(stick.tick(0.15), Some(PlayerAction::NavigateUp));
        assert_eq!(stick.update_axis(Axis::LeftStickY, 0.0), None);
        assert_eq!(stick.tick(0.5), None);
    }

    #[test]
    fn right_stick_vertical_scrolls_overlays_with_deadzone_and_repeat() {
        let mut scroll = ScrollStickRepeater::default();
        assert_eq!(scroll.update_axis(Axis::RightStickX, 0.9), 0);
        assert_eq!(scroll.update_axis(Axis::RightStickY, 0.3), 0);
        assert_eq!(scroll.update_axis(Axis::RightStickY, 0.8), 1);
        assert_eq!(scroll.tick(0.05), 0);
        assert_eq!(scroll.tick(0.10), 1);
        assert_eq!(scroll.update_axis(Axis::RightStickY, -0.75), -1);
        assert_eq!(scroll.tick(0.15), -1);
        assert_eq!(scroll.update_axis(Axis::RightStickY, 0.0), 0);
        assert_eq!(scroll.tick(0.5), 0);
    }

    #[test]
    fn gamepad_input_is_empty_and_extend_batches_events() {
        let mut buf = GamepadInput::default();
        assert!(buf.is_empty());
        buf.extend(GamepadInput {
            actions: vec![PlayerAction::Advance],
            scroll_lines: 1,
        });
        assert!(!buf.is_empty());
        buf.extend(GamepadInput {
            actions: vec![PlayerAction::ToggleBacklog],
            scroll_lines: -2,
        });
        assert_eq!(
            buf.actions,
            vec![PlayerAction::Advance, PlayerAction::ToggleBacklog]
        );
        assert_eq!(buf.scroll_lines, -1);
    }
}
