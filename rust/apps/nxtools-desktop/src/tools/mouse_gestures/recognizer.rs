//! Pure 4-direction polyline recognizer mirroring PlatformHost's native state machine,
//! with raw stroke capture for the settings dialog's interactive left-drag drawing pad.

use nxtools_core::mouse_gestures::MAX_PATTERN_LEN;

const MAX_RAW_STROKE_POINTS: usize = 256;

#[derive(Debug, Default, Clone)]
pub(crate) struct StrokeRecorder {
    active: bool,
    started: bool,
    start_x: f32,
    start_y: f32,
    anchor_x: f32,
    anchor_y: f32,
    pattern: String,
    raw_points: Vec<(f32, f32)>,
}

impl StrokeRecorder {
    pub(crate) fn begin(&mut self, x: f32, y: f32) {
        self.active = true;
        self.started = false;
        self.start_x = x;
        self.start_y = y;
        self.anchor_x = x;
        self.anchor_y = y;
        self.pattern.clear();
        self.raw_points.clear();
        self.raw_points.push((x, y));
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    pub(crate) fn pattern(&self) -> &str {
        &self.pattern
    }

    pub(crate) fn raw_points(&self) -> &[(f32, f32)] {
        &self.raw_points
    }

    pub(crate) fn move_to(&mut self, x: f32, y: f32, threshold: f32, segment: f32) -> bool {
        if !self.active {
            return false;
        }
        let mut changed = false;
        if let Some(&(lx, ly)) = self.raw_points.last() {
            let rdx = x - lx;
            let rdy = y - ly;
            if self.raw_points.len() < MAX_RAW_STROKE_POINTS && rdx * rdx + rdy * rdy >= 9.0 {
                self.raw_points.push((x, y));
                changed = true;
            }
        }

        let threshold = threshold.max(4.0);
        let segment = segment.max(8.0);
        if !self.started {
            let dx = x - self.start_x;
            let dy = y - self.start_y;
            if dx * dx + dy * dy < threshold * threshold {
                return changed;
            }
            let Some(dir) = classify_direction(dx, dy) else {
                return changed;
            };
            self.started = true;
            self.pattern.clear();
            self.pattern.push(dir);
            self.anchor_x = x;
            self.anchor_y = y;
            return true;
        }

        let dx = x - self.anchor_x;
        let dy = y - self.anchor_y;
        let Some(last) = self.pattern.chars().last() else {
            return changed;
        };
        if dx * dx + dy * dy >= segment * segment {
            if let Some(next) = classify_direction(dx, dy) {
                if next == last {
                    self.anchor_x = x;
                    self.anchor_y = y;
                } else if self.pattern.len() < MAX_PATTERN_LEN {
                    self.pattern.push(next);
                    self.anchor_x = x;
                    self.anchor_y = y;
                    return true;
                }
            }
        } else if is_advancing_along(last, dx, dy) {
            self.anchor_x = x;
            self.anchor_y = y;
        }
        changed
    }

    pub(crate) fn finish(&mut self) -> Option<String> {
        if !self.active {
            return None;
        }
        self.active = false;
        self.started = false;
        if self.pattern.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.pattern))
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.active = false;
        self.started = false;
        self.pattern.clear();
        self.raw_points.clear();
    }
}

pub(crate) fn classify_direction(dx: f32, dy: f32) -> Option<char> {
    let ax = dx.abs();
    let ay = dy.abs();
    if ax == 0.0 && ay == 0.0 {
        return None;
    }
    if ax >= ay {
        if ax < ay * 1.35 {
            return None;
        }
        Some(if dx > 0.0 { 'R' } else { 'L' })
    } else {
        if ay < ax * 1.35 {
            return None;
        }
        Some(if dy > 0.0 { 'D' } else { 'U' })
    }
}

fn is_advancing_along(direction: char, dx: f32, dy: f32) -> bool {
    match direction {
        'R' => dx > 0.0 && dy.abs() <= dx * 0.55,
        'L' => dx < 0.0 && dy.abs() <= -dx * 0.55,
        'D' => dy > 0.0 && dx.abs() <= dy * 0.55,
        'U' => dy < 0.0 && dx.abs() <= -dy * 0.55,
        _ => false,
    }
}
