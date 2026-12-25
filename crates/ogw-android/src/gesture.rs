use std::collections::HashMap;

/// Normalized pointer touch lifecycle phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Down,
    Move,
    Up,
    Cancel,
}

/// High-level mobile touch gesture emitted by [`TouchGestureRecognizer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TouchGesture {
    /// Single-finger tap at physical surface coordinates `(x, y)`.
    Tap { x: f32, y: f32 },
    /// Pointer move while pressed within tap slop (used for choice/topic hover feedback).
    Hover { x: f32, y: f32 },
    /// Continuous single-finger drag delta in physical surface pixels (used for Flowchart pan).
    DragMove { dx: f32, dy: f32 },
    /// Quick two-finger tap (toggles Hide UI).
    TwoFingerTap,
    /// Stationary single-finger press held >= 0.55s (toggles Hide UI).
    LongPress,
    /// Vertical swipe upward (opens/scrolls Backlog).
    SwipeUp,
    /// Vertical swipe downward (scrolls/closes Backlog).
    SwipeDown,
    /// Horizontal swipe left (Save/Load next page, Gallery next item/tab).
    SwipeLeft,
    /// Horizontal swipe right (Save/Load previous page, Gallery previous item/tab).
    SwipeRight,
}

#[derive(Debug, Clone, Copy)]
struct ActivePointer {
    start_x: f32,
    start_y: f32,
    last_x: f32,
    last_y: f32,
}

/// Stateful mobile touch gesture recognizer supporting:
/// - Single tap (`Tap`) for advancing dialogue, selecting choices/topics, O.I.S. hit-testing, Tsukkomi, and HUD buttons
/// - Continuous drag (`DragMove`) for panning the Route Flowchart
/// - Two-finger tap (`TwoFingerTap`) to toggle Hide UI
/// - Long-press (`LongPress`) to toggle Hide UI
/// - Vertical swipes (`SwipeUp` / `SwipeDown`) to open & scroll Backlog
/// - Horizontal swipes (`SwipeLeft` / `SwipeRight`) to turn Save/Load pages & step Gallery items
#[derive(Debug, Clone)]
pub struct TouchGestureRecognizer {
    pointers: HashMap<i32, ActivePointer>,
    max_simultaneous: usize,
    elapsed_since_down: f32,
    long_press_fired: bool,
    moved_far: bool,
    /// Minimum displacement (physical pixels) for swipe detection.
    pub swipe_threshold_px: f32,
    /// Maximum drift (physical pixels) still considered a stationary tap or long-press.
    pub tap_slop_px: f32,
    /// Hold duration in seconds required to fire `LongPress`.
    pub long_press_secs: f32,
}

impl Default for TouchGestureRecognizer {
    fn default() -> Self {
        Self {
            pointers: HashMap::new(),
            max_simultaneous: 0,
            elapsed_since_down: 0.0,
            long_press_fired: false,
            moved_far: false,
            swipe_threshold_px: 56.0,
            tap_slop_px: 18.0,
            long_press_secs: 0.55,
        }
    }
}

impl TouchGestureRecognizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Advances the internal hold timer; returns `Some(TouchGesture::LongPress)` once when a
    /// single stationary pointer stays pressed for at least `long_press_secs`.
    pub fn tick(&mut self, dt_seconds: f32) -> Option<TouchGesture> {
        if self.pointers.is_empty() {
            return None;
        }
        self.elapsed_since_down += dt_seconds.max(0.0);
        if self.pointers.len() == 1
            && self.max_simultaneous == 1
            && !self.moved_far
            && !self.long_press_fired
            && self.elapsed_since_down >= self.long_press_secs
        {
            self.long_press_fired = true;
            return Some(TouchGesture::LongPress);
        }
        None
    }

    /// Feeds a pointer event in physical surface pixels and returns any recognized gesture.
    pub fn on_touch(
        &mut self,
        pointer_id: i32,
        phase: TouchPhase,
        x: f32,
        y: f32,
    ) -> Option<TouchGesture> {
        match phase {
            TouchPhase::Down => {
                if self.pointers.is_empty() {
                    self.max_simultaneous = 0;
                    self.elapsed_since_down = 0.0;
                    self.long_press_fired = false;
                    self.moved_far = false;
                }
                self.pointers.insert(
                    pointer_id,
                    ActivePointer {
                        start_x: x,
                        start_y: y,
                        last_x: x,
                        last_y: y,
                    },
                );
                self.max_simultaneous = self.max_simultaneous.max(self.pointers.len());
                Some(TouchGesture::Hover { x, y })
            }
            TouchPhase::Move => {
                let mut delta = (0.0f32, 0.0f32);
                if let Some(p) = self.pointers.get_mut(&pointer_id) {
                    delta = (x - p.last_x, y - p.last_y);
                    p.last_x = x;
                    p.last_y = y;
                    let dx = x - p.start_x;
                    let dy = y - p.start_y;
                    if (dx * dx + dy * dy).sqrt() > self.tap_slop_px {
                        self.moved_far = true;
                    }
                }
                if self.pointers.len() == 1 {
                    if self.moved_far {
                        Some(TouchGesture::DragMove {
                            dx: delta.0,
                            dy: delta.1,
                        })
                    } else {
                        Some(TouchGesture::Hover { x, y })
                    }
                } else {
                    None
                }
            }
            TouchPhase::Up => {
                let removed = self.pointers.remove(&pointer_id);
                if !self.pointers.is_empty() {
                    // Wait until all fingers lift before classifying multi-touch tap
                    return None;
                }
                let gesture = if self.long_press_fired {
                    None
                } else if self.max_simultaneous >= 2 {
                    if !self.moved_far && self.elapsed_since_down <= 0.6 {
                        Some(TouchGesture::TwoFingerTap)
                    } else {
                        None
                    }
                } else if let Some(p) = removed {
                    let dx = x - p.start_x;
                    let dy = y - p.start_y;
                    let abs_x = dx.abs();
                    let abs_y = dy.abs();
                    if abs_y >= self.swipe_threshold_px && abs_y > abs_x * 1.4 {
                        if dy < 0.0 {
                            Some(TouchGesture::SwipeUp)
                        } else {
                            Some(TouchGesture::SwipeDown)
                        }
                    } else if abs_x >= self.swipe_threshold_px && abs_x > abs_y * 1.4 {
                        if dx < 0.0 {
                            Some(TouchGesture::SwipeLeft)
                        } else {
                            Some(TouchGesture::SwipeRight)
                        }
                    } else if !self.moved_far {
                        Some(TouchGesture::Tap { x, y })
                    } else {
                        None
                    }
                } else {
                    None
                };

                self.reset();
                gesture
            }
            TouchPhase::Cancel => {
                self.reset();
                None
            }
        }
    }

    pub fn reset(&mut self) {
        self.pointers.clear();
        self.max_simultaneous = 0;
        self.elapsed_since_down = 0.0;
        self.long_press_fired = false;
        self.moved_far = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_single_tap_two_finger_tap_long_press_and_swipes() {
        let mut rec = TouchGestureRecognizer::new();

        // Single tap
        assert_eq!(
            rec.on_touch(0, TouchPhase::Down, 120.0, 200.0),
            Some(TouchGesture::Hover { x: 120.0, y: 200.0 })
        );
        assert_eq!(
            rec.on_touch(0, TouchPhase::Up, 124.0, 202.0),
            Some(TouchGesture::Tap { x: 124.0, y: 202.0 })
        );

        // Two-finger tap -> Hide UI
        rec.on_touch(0, TouchPhase::Down, 100.0, 100.0);
        rec.on_touch(1, TouchPhase::Down, 300.0, 100.0);
        assert_eq!(rec.on_touch(0, TouchPhase::Up, 102.0, 101.0), None);
        assert_eq!(
            rec.on_touch(1, TouchPhase::Up, 301.0, 102.0),
            Some(TouchGesture::TwoFingerTap)
        );

        // Long press -> Hide UI (and subsequent lift does NOT double-fire Tap)
        rec.on_touch(0, TouchPhase::Down, 200.0, 200.0);
        assert_eq!(rec.tick(0.3), None);
        assert_eq!(rec.tick(0.3), Some(TouchGesture::LongPress));
        assert_eq!(rec.on_touch(0, TouchPhase::Up, 200.0, 200.0), None);

        // Swipe up -> Backlog open/scroll (emits DragMove once beyond slop)
        rec.on_touch(0, TouchPhase::Down, 240.0, 300.0);
        assert_eq!(
            rec.on_touch(0, TouchPhase::Move, 242.0, 200.0),
            Some(TouchGesture::DragMove {
                dx: 2.0,
                dy: -100.0
            })
        );
        assert_eq!(
            rec.on_touch(0, TouchPhase::Up, 245.0, 180.0),
            Some(TouchGesture::SwipeUp)
        );

        // Swipe down -> Backlog scroll down
        rec.on_touch(0, TouchPhase::Down, 240.0, 100.0);
        rec.on_touch(0, TouchPhase::Move, 238.0, 220.0);
        assert_eq!(
            rec.on_touch(0, TouchPhase::Up, 238.0, 260.0),
            Some(TouchGesture::SwipeDown)
        );
    }

    #[test]
    fn recognizes_horizontal_swipes_and_drag_deltas() {
        let mut rec = TouchGestureRecognizer::new();

        // Swipe left
        rec.on_touch(0, TouchPhase::Down, 300.0, 200.0);
        assert_eq!(
            rec.on_touch(0, TouchPhase::Move, 290.0, 200.0),
            Some(TouchGesture::Hover { x: 290.0, y: 200.0 })
        );
        assert_eq!(
            rec.on_touch(0, TouchPhase::Move, 260.0, 204.0),
            Some(TouchGesture::DragMove { dx: -30.0, dy: 4.0 })
        );
        assert_eq!(
            rec.on_touch(0, TouchPhase::Move, 220.0, 204.0),
            Some(TouchGesture::DragMove { dx: -40.0, dy: 0.0 })
        );
        assert_eq!(
            rec.on_touch(0, TouchPhase::Up, 220.0, 204.0),
            Some(TouchGesture::SwipeLeft)
        );

        // Swipe right
        rec.on_touch(0, TouchPhase::Down, 120.0, 200.0);
        rec.on_touch(0, TouchPhase::Move, 180.0, 202.0);
        assert_eq!(
            rec.on_touch(0, TouchPhase::Up, 210.0, 205.0),
            Some(TouchGesture::SwipeRight)
        );
    }
}
