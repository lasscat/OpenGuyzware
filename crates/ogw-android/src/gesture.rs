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
    /// Continuous single-finger drag delta in physical surface pixels (used for Flowchart pan,
    /// Free Photo 3D orbit, SNS scrolling, and Toradora 3D card orbit).
    DragMove { dx: f32, dy: f32 },
    /// Continuous two-finger midpoint translation in physical surface pixels
    /// (used for Free Photo 3D camera panning).
    TwoFingerDrag { dx: f32, dy: f32 },
    /// Two-finger pinch zoom delta (positive = fingers spreading apart to zoom in,
    /// matching `VnPlayerCore::handle_pinch_zoom`).
    PinchZoom(f32),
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
/// - Continuous drag (`DragMove`) for panning the Route Flowchart, orbiting 3D viewers, and scrolling SNS
/// - Two-finger pan (`TwoFingerDrag`) for panning the Free Photo 3D camera
/// - Two-finger pinch (`PinchZoom`) for zooming 3D viewers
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
    two_finger_baseline: Option<(f32, (f32, f32))>,
    two_finger_prev: Option<(f32, (f32, f32))>,
    two_finger_engaged: bool,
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
            two_finger_baseline: None,
            two_finger_prev: None,
            two_finger_engaged: false,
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

    pub fn has_active_timer(&self) -> bool {
        self.pointers.len() == 1
            && self.max_simultaneous == 1
            && !self.moved_far
            && !self.long_press_fired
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

    fn two_finger_geometry(&self) -> Option<(f32, (f32, f32))> {
        if self.pointers.len() < 2 {
            return None;
        }
        let mut iter = self.pointers.iter();
        let mut first = iter.next()?;
        let mut second = iter.next()?;
        if second.0 < first.0 {
            std::mem::swap(&mut first, &mut second);
        }
        for entry in iter {
            if entry.0 < first.0 {
                second = first;
                first = entry;
            } else if entry.0 < second.0 {
                second = entry;
            }
        }
        let dx = second.1.last_x - first.1.last_x;
        let dy = second.1.last_y - first.1.last_y;
        let span = dx.hypot(dy);
        let mid = (
            (first.1.last_x + second.1.last_x) * 0.5,
            (first.1.last_y + second.1.last_y) * 0.5,
        );
        Some((span, mid))
    }

    fn clear_two_finger_state(&mut self) {
        self.two_finger_baseline = None;
        self.two_finger_prev = None;
        self.two_finger_engaged = false;
    }

    fn init_two_finger_state(&mut self) {
        let geom = self.two_finger_geometry();
        self.two_finger_baseline = geom;
        self.two_finger_prev = geom;
        self.two_finger_engaged = false;
    }

    fn update_pointer_move(&mut self, pointer_id: i32, x: f32, y: f32) -> (f32, f32) {
        if let Some(p) = self.pointers.get_mut(&pointer_id) {
            let delta = (x - p.last_x, y - p.last_y);
            p.last_x = x;
            p.last_y = y;
            let dx = x - p.start_x;
            let dy = y - p.start_y;
            if (dx * dx + dy * dy).sqrt() > self.tap_slop_px {
                self.moved_far = true;
            }
            delta
        } else {
            (0.0, 0.0)
        }
    }

    fn classify_two_finger_move(&mut self) -> Option<TouchGesture> {
        let (new_span, new_mid) = self.two_finger_geometry()?;
        let (base_span, base_mid) = *self.two_finger_baseline.get_or_insert((new_span, new_mid));
        let (prev_span, prev_mid) = *self.two_finger_prev.get_or_insert((new_span, new_mid));

        let span_from_base = (new_span - base_span).abs();
        let mid_from_base = (new_mid.0 - base_mid.0).hypot(new_mid.1 - base_mid.1);
        if !self.two_finger_engaged
            && span_from_base <= self.tap_slop_px
            && mid_from_base <= self.tap_slop_px
        {
            return None;
        }

        let d_span = new_span - prev_span;
        let d_mid_x = new_mid.0 - prev_mid.0;
        let d_mid_y = new_mid.1 - prev_mid.1;
        let d_mid_dist = d_mid_x.hypot(d_mid_y);

        if d_span.abs() >= d_mid_dist * 0.65 && d_span.abs() >= 1.5 {
            self.two_finger_engaged = true;
            self.moved_far = true;
            self.two_finger_prev = Some((new_span, new_mid));
            let delta = (d_span / prev_span.max(40.0)).clamp(-0.5, 0.5);
            Some(TouchGesture::PinchZoom(delta))
        } else if d_mid_dist >= 1.0 {
            self.two_finger_engaged = true;
            self.moved_far = true;
            self.two_finger_prev = Some((new_span, new_mid));
            Some(TouchGesture::TwoFingerDrag {
                dx: d_mid_x,
                dy: d_mid_y,
            })
        } else {
            None
        }
    }

    /// Feeds a simultaneous batch of pointer move updates (e.g., from a single Android
    /// `MotionEvent::ACTION_MOVE`) so multi-touch pinch and parallel pan compute deltas atomically.
    pub fn on_pointers_move(&mut self, updates: &[(i32, f32, f32)]) -> Option<TouchGesture> {
        if updates.is_empty() {
            return None;
        }
        let mut last_single_delta = (0.0f32, 0.0f32);
        let mut last_single_pos = (0.0f32, 0.0f32);
        for &(pointer_id, x, y) in updates {
            last_single_delta = self.update_pointer_move(pointer_id, x, y);
            last_single_pos = (x, y);
        }
        if self.pointers.len() == 1 {
            if self.moved_far {
                Some(TouchGesture::DragMove {
                    dx: last_single_delta.0,
                    dy: last_single_delta.1,
                })
            } else {
                Some(TouchGesture::Hover {
                    x: last_single_pos.0,
                    y: last_single_pos.1,
                })
            }
        } else if self.pointers.len() >= 2 {
            self.classify_two_finger_move()
        } else {
            None
        }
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
                    self.clear_two_finger_state();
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
                if self.pointers.len() == 2 {
                    self.init_two_finger_state();
                }
                Some(TouchGesture::Hover { x, y })
            }
            TouchPhase::Move => {
                let delta = self.update_pointer_move(pointer_id, x, y);
                if self.pointers.len() == 1 {
                    if self.moved_far {
                        Some(TouchGesture::DragMove {
                            dx: delta.0,
                            dy: delta.1,
                        })
                    } else {
                        Some(TouchGesture::Hover { x, y })
                    }
                } else if self.pointers.len() >= 2 {
                    self.classify_two_finger_move()
                } else {
                    None
                }
            }
            TouchPhase::Up => {
                let removed = self.pointers.remove(&pointer_id);
                if self.pointers.len() < 2 {
                    self.clear_two_finger_state();
                }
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
        self.clear_two_finger_state();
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

    #[test]
    fn recognizes_pinch_zoom_spread_and_pinch_without_two_finger_tap() {
        let mut rec = TouchGestureRecognizer::new();

        // Spread apart via batched move -> positive PinchZoom (zoom in)
        rec.on_touch(0, TouchPhase::Down, 100.0, 200.0);
        rec.on_touch(1, TouchPhase::Down, 300.0, 200.0);
        let spread = rec.on_pointers_move(&[(0, 80.0, 200.0), (1, 320.0, 200.0)]);
        match spread {
            Some(TouchGesture::PinchZoom(delta)) => {
                assert!((delta - 0.2).abs() < 1e-4, "expected ~0.2, got {delta}");
            }
            other => panic!("expected PinchZoom(+), got {other:?}"),
        }

        // Pinch closer via single-pointer sequential move -> negative PinchZoom (zoom out)
        let pinch = rec.on_touch(0, TouchPhase::Move, 120.0, 200.0);
        match pinch {
            Some(TouchGesture::PinchZoom(delta)) => {
                assert!(delta < 0.0, "expected negative pinch delta, got {delta}");
            }
            other => panic!("expected PinchZoom(-), got {other:?}"),
        }

        // Lifting both fingers after pinch must NOT fire TwoFingerTap
        assert_eq!(rec.on_touch(0, TouchPhase::Up, 120.0, 200.0), None);
        assert_eq!(rec.on_touch(1, TouchPhase::Up, 320.0, 200.0), None);

        // Quick slightly shaky two-finger tap within tap_slop_px STILL fires TwoFingerTap
        rec.on_touch(0, TouchPhase::Down, 100.0, 200.0);
        rec.on_touch(1, TouchPhase::Down, 300.0, 200.0);
        assert_eq!(
            rec.on_pointers_move(&[(0, 103.0, 202.0), (1, 298.0, 199.0)]),
            None
        );
        assert_eq!(rec.on_touch(0, TouchPhase::Up, 103.0, 202.0), None);
        assert_eq!(
            rec.on_touch(1, TouchPhase::Up, 298.0, 199.0),
            Some(TouchGesture::TwoFingerTap)
        );
    }

    #[test]
    fn recognizes_two_finger_drag_pan_without_two_finger_tap() {
        let mut rec = TouchGestureRecognizer::new();

        // Parallel horizontal two-finger pan along the finger axis via atomic batch
        rec.on_touch(0, TouchPhase::Down, 100.0, 200.0);
        rec.on_touch(1, TouchPhase::Down, 300.0, 200.0);
        assert_eq!(
            rec.on_pointers_move(&[(0, 140.0, 200.0), (1, 340.0, 200.0)]),
            Some(TouchGesture::TwoFingerDrag { dx: 40.0, dy: 0.0 })
        );
        assert_eq!(
            rec.on_pointers_move(&[(0, 150.0, 225.0), (1, 350.0, 225.0)]),
            Some(TouchGesture::TwoFingerDrag { dx: 10.0, dy: 25.0 })
        );
        assert_eq!(rec.on_touch(0, TouchPhase::Up, 150.0, 225.0), None);
        assert_eq!(rec.on_touch(1, TouchPhase::Up, 350.0, 225.0), None);

        // Perpendicular vertical two-finger pan via sequential single-pointer moves
        rec.on_touch(0, TouchPhase::Down, 100.0, 200.0);
        rec.on_touch(1, TouchPhase::Down, 300.0, 200.0);
        assert_eq!(
            rec.on_touch(0, TouchPhase::Move, 100.0, 240.0),
            Some(TouchGesture::TwoFingerDrag { dx: 0.0, dy: 20.0 })
        );
        assert_eq!(
            rec.on_touch(1, TouchPhase::Move, 300.0, 240.0),
            Some(TouchGesture::TwoFingerDrag { dx: 0.0, dy: 20.0 })
        );
        assert_eq!(rec.on_touch(0, TouchPhase::Up, 100.0, 240.0), None);
        assert_eq!(rec.on_touch(1, TouchPhase::Up, 300.0, 240.0), None);
    }

    #[test]
    fn pinch_delta_clamps_and_guards_tiny_span() {
        let mut rec = TouchGestureRecognizer::new();

        rec.on_touch(0, TouchPhase::Down, 200.0, 200.0);
        rec.on_touch(1, TouchPhase::Down, 204.0, 200.0);
        assert_eq!(
            rec.on_pointers_move(&[(0, 100.0, 200.0), (1, 304.0, 200.0)]),
            Some(TouchGesture::PinchZoom(0.5))
        );
    }
}
