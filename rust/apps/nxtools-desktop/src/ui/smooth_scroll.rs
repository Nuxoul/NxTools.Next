//! Exponential mouse-wheel smooth scrolling that detects `TouchPhase` to leave precision
//! touchpad gestures 1:1 untouched.
//!
//! Adapted directly from QcClip (`src/ui/smooth_scroll.rs`).

use std::time::Instant;

use gpui_kit::{
    Axis, Bounds, IsZero, ListState, Pixels, Point, ScrollEvent, ScrollHandle, TouchPhase, Window,
    point, px,
};

const SMOOTHING_SECONDS: f32 = 0.11;
const SETTLE_DISTANCE: f32 = 0.5;
const MAX_FRAME_SECONDS: f32 = 0.1;
const PAGE_MIN_FRACTION: f32 = 0.875;
const PAGE_MAX_OVERLAP: f32 = 40.0;

pub(crate) trait SmoothScrollTarget {
    fn current_offset(&self) -> Point<Pixels>;
    fn max_scroll_offset(&self) -> Point<Pixels>;
    fn viewport(&self) -> Bounds<Pixels>;
    fn apply_offset(&self, offset: Point<Pixels>);
}

impl SmoothScrollTarget for ScrollHandle {
    fn current_offset(&self) -> Point<Pixels> {
        self.offset()
    }

    fn max_scroll_offset(&self) -> Point<Pixels> {
        self.max_offset()
    }

    fn viewport(&self) -> Bounds<Pixels> {
        self.bounds()
    }

    fn apply_offset(&self, offset: Point<Pixels>) {
        self.set_offset(offset);
    }
}

impl SmoothScrollTarget for ListState {
    fn current_offset(&self) -> Point<Pixels> {
        self.scroll_px_offset_for_scrollbar()
    }

    fn max_scroll_offset(&self) -> Point<Pixels> {
        self.max_offset_for_scrollbar()
    }

    fn viewport(&self) -> Bounds<Pixels> {
        self.viewport_bounds()
    }

    fn apply_offset(&self, offset: Point<Pixels>) {
        self.set_offset_from_scrollbar(offset);
    }
}

#[derive(Clone, Copy)]
struct ScrollAnimation {
    target: Pixels,
    last_offset: Pixels,
    last_frame_at: Instant,
}

pub(crate) struct SmoothScroll {
    enabled: bool,
    animation: Option<ScrollAnimation>,
    frame_scheduled: bool,
    axis: Axis,
    touch_gesture_active: bool,
}

impl Default for SmoothScroll {
    fn default() -> Self {
        Self::new(true)
    }
}

impl SmoothScroll {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            animation: None,
            frame_scheduled: false,
            axis: Axis::Vertical,
            touch_gesture_active: false,
        }
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.reset();
        }
    }

    pub(crate) fn reset(&mut self) {
        self.animation = None;
        self.frame_scheduled = false;
    }

    pub(crate) fn set_axis(&mut self, axis: Axis) {
        if self.axis != axis {
            self.reset();
            self.axis = axis;
        }
    }

    pub(crate) fn handle_wheel<T: SmoothScrollTarget>(
        &mut self,
        target_handle: &T,
        event: &ScrollEvent,
        window: &Window,
        animations_enabled: bool,
    ) -> bool {
        self.track_touch_phase(event.touch_phase);
        let mut delta = wheel_delta(
            event.delta.pixel_delta(window.line_height()),
            self.axis,
            event.modifiers.shift,
        );
        if delta.is_zero() {
            return false;
        }
        let touch_gesture = event.delta.precise() && self.touch_gesture_active;
        if !touch_gesture {
            let extent = match self.axis {
                Axis::Horizontal => target_handle.viewport().size.width,
                Axis::Vertical => target_handle.viewport().size.height,
            };
            let page = page_step(extent);
            if page > Pixels::ZERO {
                delta = delta.clamp(-page, page);
            }
        }

        let current_offset = target_handle.current_offset();
        let current = coord(current_offset, self.axis);
        let max_offset = coord(target_handle.max_scroll_offset(), self.axis).max(Pixels::ZERO);
        let should_smooth = self.enabled && animations_enabled && !touch_gesture;
        let target = if should_smooth {
            let base = self
                .animation
                .filter(|anim| (anim.last_offset - current).abs() <= px(1.0))
                .map(|anim| anim.target)
                .unwrap_or(current);
            (base + delta).clamp(-max_offset, Pixels::ZERO)
        } else {
            (current + delta).clamp(-max_offset, Pixels::ZERO)
        };

        if should_smooth {
            let last_frame_at = self
                .animation
                .filter(|anim| (anim.last_offset - current).abs() <= px(1.0))
                .map(|anim| anim.last_frame_at)
                .unwrap_or_else(Instant::now);
            self.animation = Some(ScrollAnimation {
                target,
                last_offset: current,
                last_frame_at,
            });
            self.schedule_next_frame(window);
        } else {
            target_handle.apply_offset(with_coord(current_offset, self.axis, target));
            self.animation = None;
        }
        true
    }

    fn track_touch_phase(&mut self, phase: TouchPhase) {
        match phase {
            TouchPhase::Started => self.touch_gesture_active = true,
            TouchPhase::Ended | TouchPhase::Cancelled => self.touch_gesture_active = false,
            TouchPhase::Moved => {}
        }
    }

    pub(crate) fn advance<T: SmoothScrollTarget>(
        &mut self,
        target_handle: &T,
        window: &Window,
    ) -> bool {
        self.frame_scheduled = false;
        let Some(mut animation) = self.animation.take() else {
            return false;
        };

        let current_offset = target_handle.current_offset();
        let current = coord(current_offset, self.axis);
        if (current - animation.last_offset).abs() > px(1.5) {
            return false;
        }

        let max_offset = coord(target_handle.max_scroll_offset(), self.axis).max(Pixels::ZERO);
        animation.target = animation.target.clamp(-max_offset, Pixels::ZERO);
        let now = Instant::now();
        let elapsed = now
            .saturating_duration_since(animation.last_frame_at)
            .as_secs_f32()
            .min(MAX_FRAME_SECONDS);
        animation.last_frame_at = now;

        let distance = animation.target - current;
        if distance.abs() <= px(SETTLE_DISTANCE) {
            target_handle.apply_offset(with_coord(current_offset, self.axis, animation.target));
            return true;
        }

        let progress = 1.0 - (-elapsed / SMOOTHING_SECONDS).exp();
        let next = current + distance * progress;
        animation.last_offset = next;
        target_handle.apply_offset(with_coord(current_offset, self.axis, next));
        self.animation = Some(animation);
        self.schedule_next_frame(window);
        true
    }

    fn schedule_next_frame(&mut self, window: &Window) {
        if self.frame_scheduled {
            return;
        }
        self.frame_scheduled = true;
        window.on_next_frame(|window, _| window.refresh());
    }
}

fn coord(pt: Point<Pixels>, axis: Axis) -> Pixels {
    match axis {
        Axis::Horizontal => pt.x,
        Axis::Vertical => pt.y,
    }
}

fn with_coord(pt: Point<Pixels>, axis: Axis, value: Pixels) -> Point<Pixels> {
    match axis {
        Axis::Horizontal => point(value, pt.y),
        Axis::Vertical => point(pt.x, value),
    }
}

fn page_step(extent: Pixels) -> Pixels {
    (extent * PAGE_MIN_FRACTION)
        .max(extent - px(PAGE_MAX_OVERLAP))
        .max(Pixels::ZERO)
}

pub(crate) fn vertical_wheel_delta(delta: Point<Pixels>, shift: bool) -> Pixels {
    if shift && delta.y.is_zero() {
        delta.x
    } else {
        delta.y
    }
}

pub(crate) fn wheel_delta(delta: Point<Pixels>, axis: Axis, shift: bool) -> Pixels {
    match axis {
        Axis::Vertical => vertical_wheel_delta(delta, shift),
        Axis::Horizontal if delta.x.abs() > delta.y.abs() => delta.x,
        Axis::Horizontal => delta.y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_and_vertical_wheel_mapping_and_shift_fallback() {
        for (x, y, expected_h) in [(0.0, -40.0, -40.0), (-30.0, -2.0, -30.0), (2.0, 30.0, 30.0)] {
            let delta = point(px(x), px(y));
            assert_eq!(wheel_delta(delta, Axis::Horizontal, false), px(expected_h));
            assert_eq!(wheel_delta(delta, Axis::Vertical, false), px(y));
        }
        let shifted = point(px(-40.0), px(0.0));
        assert_eq!(wheel_delta(shifted, Axis::Vertical, true), px(-40.0));
        assert_eq!(wheel_delta(shifted, Axis::Horizontal, true), px(-40.0));
        assert_eq!(wheel_delta(shifted, Axis::Vertical, false), px(0.0));
    }

    #[test]
    fn touch_phase_bypasses_smoothing_for_precision_touchpad_only() {
        let mut scroll = SmoothScroll::default();
        for (phase, active) in [
            (TouchPhase::Moved, false),
            (TouchPhase::Started, true),
            (TouchPhase::Moved, true),
            (TouchPhase::Ended, false),
            (TouchPhase::Started, true),
            (TouchPhase::Cancelled, false),
        ] {
            scroll.track_touch_phase(phase);
            assert_eq!(scroll.touch_gesture_active, active);
        }
    }

    #[test]
    fn page_step_and_axis_switch_reset_match_contract() {
        assert_eq!(page_step(px(200.0)), px(175.0));
        assert_eq!(page_step(px(800.0)), px(760.0));
        assert_eq!(page_step(px(0.0)), px(0.0));

        let mut scroll = SmoothScroll {
            animation: Some(ScrollAnimation {
                target: px(-120.0),
                last_offset: px(-20.0),
                last_frame_at: Instant::now(),
            }),
            ..Default::default()
        };
        scroll.set_axis(Axis::Horizontal);
        assert!(scroll.animation.is_none());
    }
}
