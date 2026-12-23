use gilrs::{Axis, Button, Event, EventType, Gilrs};
use ogw_engine::PlayerAction;

const STICK_DEADZONE: f32 = 0.55;
const STICK_REPEAT_SECS: f32 = 0.22;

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

/// Cross-platform desktop gamepad input handler backed by `gilrs`.
/// Degrades gracefully (no-op) on headless systems or when no controller is connected.
pub struct GamepadController {
    gilrs: Option<Gilrs>,
    stick: StickRepeater,
}

impl GamepadController {
    pub fn new() -> Self {
        Self {
            gilrs: Gilrs::new().ok(),
            stick: StickRepeater::default(),
        }
    }

    /// Polls all queued gamepad events and analog-stick repeats, returning ordered [`PlayerAction`]s.
    pub fn poll_actions(&mut self, dt_seconds: f32) -> Vec<PlayerAction> {
        let mut actions = Vec::new();
        let Some(ref mut gilrs) = self.gilrs else {
            return actions;
        };
        while let Some(Event { event, .. }) = gilrs.next_event() {
            match event {
                EventType::ButtonPressed(button, _) => {
                    if let Some(act) = map_gamepad_button(button) {
                        actions.push(act);
                    }
                }
                EventType::AxisChanged(axis, value, _) => {
                    if let Some(act) = self.stick.update_axis(axis, value) {
                        actions.push(act);
                    }
                }
                _ => {}
            }
        }
        if let Some(rep) = self.stick.tick(dt_seconds) {
            actions.push(rep);
        }
        actions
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
}
