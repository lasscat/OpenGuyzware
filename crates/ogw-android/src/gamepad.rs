use ogw_engine::PlayerAction;

const STICK_DEADZONE: f32 = 0.55;
const STICK_REPEAT_SECS: f32 = 0.22;
const TRIGGER_PRESS_THRESHOLD: f32 = 0.60;
const TRIGGER_RELEASE_THRESHOLD: f32 = 0.30;

/// Hardware gamepad analog stick + D-pad hat + L2/R2 analog trigger state machine for Android.
///
/// Pure Rust & host-testable: handles left-stick / hat-axis menu & backlog scrolling with
/// deadzone + repeat rate, plus rising-edge L2 (`QuickLoad`) and R2 (`SwitchDisc`) trigger detection.
#[derive(Debug, Default)]
pub struct AndroidGamepadState {
    stick_x: f32,
    stick_y: f32,
    hat_x: f32,
    hat_y: f32,
    active_dir: Option<PlayerAction>,
    repeat_timer: f32,
    l2_pressed: bool,
    r2_pressed: bool,
}

impl AndroidGamepadState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_active_repeat(&self) -> bool {
        self.active_dir.is_some()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Updates Android joystick axis values (`AXIS_X`, `AXIS_Y`, `AXIS_HAT_X`, `AXIS_HAT_Y`,
    /// `AXIS_LTRIGGER`/`AXIS_BRAKE`, `AXIS_RTRIGGER`/`AXIS_GAS`) and returns any immediately
    /// triggered [`PlayerAction`]s.
    pub fn update_axes(
        &mut self,
        stick_x: f32,
        stick_y: f32,
        hat_x: f32,
        hat_y: f32,
        l2_value: f32,
        r2_value: f32,
    ) -> Vec<PlayerAction> {
        self.stick_x = stick_x;
        self.stick_y = stick_y;
        self.hat_x = hat_x;
        self.hat_y = hat_y;

        let mut actions = Vec::new();

        // Analog L2 -> QuickLoad (rising edge with hysteresis)
        if !self.l2_pressed && l2_value >= TRIGGER_PRESS_THRESHOLD {
            self.l2_pressed = true;
            actions.push(PlayerAction::QuickLoad);
        } else if self.l2_pressed && l2_value <= TRIGGER_RELEASE_THRESHOLD {
            self.l2_pressed = false;
        }

        // Analog R2 -> SwitchDisc (rising edge with hysteresis)
        if !self.r2_pressed && r2_value >= TRIGGER_PRESS_THRESHOLD {
            self.r2_pressed = true;
            actions.push(PlayerAction::SwitchDisc);
        } else if self.r2_pressed && r2_value <= TRIGGER_RELEASE_THRESHOLD {
            self.r2_pressed = false;
        }

        // Combined left stick + D-pad hat direction (Android Y-axis is negative UP, positive DOWN)
        let next_dir = self.classify_dir();
        if next_dir != self.active_dir {
            self.active_dir = next_dir;
            self.repeat_timer = STICK_REPEAT_SECS;
            if let Some(dir) = next_dir {
                actions.push(dir);
            }
        }

        actions
    }

    /// Advances the analog stick auto-repeat timer by `dt_seconds`.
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
        let x = if self.hat_x.abs() > self.stick_x.abs() {
            self.hat_x
        } else {
            self.stick_x
        };
        let y = if self.hat_y.abs() > self.stick_y.abs() {
            self.hat_y
        } else {
            self.stick_y
        };

        if y.abs() >= x.abs() {
            // Android MotionEvent: Y < 0 is UP, Y > 0 is DOWN
            if y < -STICK_DEADZONE {
                Some(PlayerAction::NavigateUp)
            } else if y > STICK_DEADZONE {
                Some(PlayerAction::NavigateDown)
            } else {
                None
            }
        } else if x < -STICK_DEADZONE {
            Some(PlayerAction::NavigateLeft)
        } else if x > STICK_DEADZONE {
            Some(PlayerAction::NavigateRight)
        } else {
            None
        }
    }
}

/// Maps standard Android `AKEYCODE_*` hardware gamepad / navigation keycodes to [`PlayerAction`].
///
/// Keycode constants match `android/keycodes.h` (`AKEYCODE_BACK = 4`, `AKEYCODE_BUTTON_A = 96`,
/// `AKEYCODE_BUTTON_L2 = 104`, `AKEYCODE_BUTTON_R2 = 105`, etc.) so this mapping is unit-tested
/// identically on host and Android targets.
pub fn map_android_raw_keycode(raw_keycode: i32) -> Option<PlayerAction> {
    match raw_keycode {
        // BACK (4), ESCAPE (111), BUTTON_B (97) -> Back overlay navigation / Hide UI
        4 | 97 | 111 => Some(PlayerAction::CancelOrHideUi),
        // DPAD_UP (19), DPAD_DOWN (20), DPAD_LEFT (21), DPAD_RIGHT (22)
        19 => Some(PlayerAction::NavigateUp),
        20 => Some(PlayerAction::NavigateDown),
        21 => Some(PlayerAction::NavigateLeft),
        22 => Some(PlayerAction::NavigateRight),
        // DPAD_CENTER (23), SPACE (62), ENTER (66), BUTTON_A (96)
        23 | 62 | 66 | 96 => Some(PlayerAction::Advance),
        // MENU (82)
        82 => Some(PlayerAction::OpenTitleMenu),
        // BUTTON_X (99)
        99 => Some(PlayerAction::ToggleInventory),
        // BUTTON_Y (100)
        100 => Some(PlayerAction::ToggleAuto),
        // BUTTON_L1 (102)
        102 => Some(PlayerAction::ToggleBacklog),
        // BUTTON_R1 (103)
        103 => Some(PlayerAction::ToggleSkipRead),
        // BUTTON_L2 (104) -> Quick Load
        104 => Some(PlayerAction::QuickLoad),
        // BUTTON_R2 (105) -> Disc Switch
        105 => Some(PlayerAction::SwitchDisc),
        // BUTTON_START (108) -> Open native Save/Load Slots overlay
        108 => Some(PlayerAction::ToggleSaveModal),
        // BUTTON_SELECT (109) -> Quick Save
        109 => Some(PlayerAction::QuickSave),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_android_gamepad_buttons_analog_stick_triggers_and_back_key() {
        assert_eq!(map_android_raw_keycode(96), Some(PlayerAction::Advance)); // BUTTON_A
        assert_eq!(
            map_android_raw_keycode(4),
            Some(PlayerAction::CancelOrHideUi)
        ); // BACK
        assert_eq!(map_android_raw_keycode(104), Some(PlayerAction::QuickLoad)); // BUTTON_L2
        assert_eq!(map_android_raw_keycode(105), Some(PlayerAction::SwitchDisc)); // BUTTON_R2
        assert_eq!(
            map_android_raw_keycode(108),
            Some(PlayerAction::ToggleSaveModal)
        ); // START
        assert_eq!(map_android_raw_keycode(109), Some(PlayerAction::QuickSave)); // SELECT

        let mut gp = AndroidGamepadState::new();
        // Inside deadzone -> no events
        assert!(gp.update_axes(0.2, -0.2, 0.0, 0.0, 0.1, 0.1).is_empty());

        // Push left stick up (negative Y on Android) -> NavigateUp + repeat after 0.22s
        assert_eq!(
            gp.update_axes(0.0, -0.85, 0.0, 0.0, 0.0, 0.0),
            vec![PlayerAction::NavigateUp]
        );
        assert_eq!(gp.tick(0.10), None);
        assert_eq!(gp.tick(0.15), Some(PlayerAction::NavigateUp));

        // Analog L2 and R2 triggers fire once on press and require release below hysteresis threshold
        assert_eq!(
            gp.update_axes(0.0, 0.0, 0.0, 0.0, 0.8, 0.9),
            vec![PlayerAction::QuickLoad, PlayerAction::SwitchDisc]
        );
        assert!(gp.update_axes(0.0, 0.0, 0.0, 0.0, 0.7, 0.7).is_empty());
        assert!(gp.update_axes(0.0, 0.0, 0.0, 0.0, 0.1, 0.1).is_empty());
        assert_eq!(
            gp.update_axes(0.0, 0.0, 0.0, 0.0, 0.9, 0.0),
            vec![PlayerAction::QuickLoad]
        );
    }
}
