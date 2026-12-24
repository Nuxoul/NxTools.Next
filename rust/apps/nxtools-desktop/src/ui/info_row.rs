//! Smooth 160ms hover expand/collapse controller for clipboard card info rows.
//!
//! Adapted directly from QcClip (`src/windows/main/components/clipboard_list/info_row.rs`).

use std::collections::HashMap;
use std::time::Instant;

pub(crate) const INFO_ROW_TRANSITION_SECONDS: f32 = 0.16;

struct InfoRowTransition {
    index: usize,
    from: f32,
    target: f32,
    started_at: Instant,
    /// Progress the list last measured this row with.
    measured: f32,
}

impl InfoRowTransition {
    fn progress(&self, now: Instant) -> f32 {
        if self.from == self.target {
            return self.target;
        }
        let elapsed = now.saturating_duration_since(self.started_at).as_secs_f32();
        let t = (elapsed / INFO_ROW_TRANSITION_SECONDS).clamp(0.0, 1.0);
        let eased = ease_in_out(t);
        self.from + (self.target - self.from) * eased
    }

    fn is_animating(&self, now: Instant) -> bool {
        self.from != self.target
            && now.saturating_duration_since(self.started_at).as_secs_f32()
                < INFO_ROW_TRANSITION_SECONDS
    }
}

fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(2) * 0.5
    }
}

#[derive(Default)]
pub(crate) struct InfoRowState {
    transitions: HashMap<i64, InfoRowTransition>,
}

impl InfoRowState {
    pub(crate) fn reset(&mut self) {
        self.transitions.clear();
    }

    pub(crate) fn set_hovered(
        &mut self,
        id: i64,
        index: usize,
        hovered: bool,
        animated: bool,
        now: Instant,
    ) -> Vec<usize> {
        let target = if hovered { 1.0 } else { 0.0 };
        let previous = self.transitions.get(&id);
        if previous.is_none_or(|p| p.target == target) && !hovered {
            return Vec::new();
        }
        if previous.is_some_and(|p| p.target == target) {
            return Vec::new();
        }
        let from = if animated {
            previous.map_or(0.0, |p| p.progress(now))
        } else {
            target
        };
        let measured = previous.map_or(0.0, |p| p.measured);
        let mut affected = Vec::new();
        if hovered {
            affected.extend(self.collapse(animated, now));
        }
        if !affected.contains(&index) {
            affected.push(index);
        }
        self.transitions.insert(
            id,
            InfoRowTransition {
                index,
                from,
                target,
                started_at: now,
                measured,
            },
        );
        affected
    }

    pub(crate) fn collapse(&mut self, animated: bool, now: Instant) -> Vec<usize> {
        let mut affected = Vec::new();
        for transition in self.transitions.values_mut() {
            if transition.target != 0.0 || !animated {
                transition.from = if animated {
                    transition.progress(now)
                } else {
                    0.0
                };
                transition.target = 0.0;
                transition.started_at = now;
                if !affected.contains(&transition.index) {
                    affected.push(transition.index);
                }
            }
        }
        affected
    }

    #[cfg(test)]
    pub(crate) fn progress_for(&self, id: i64, now: Instant) -> f32 {
        self.transitions
            .get(&id)
            .map_or(0.0, |transition| transition.progress(now))
    }

    /// Row progress for this frame, the row indices whose height moved since the last measured
    /// frame, and whether another frame is due. The frame that lands on the target reports its row
    /// too, so the height the list keeps is the settled one; later frames report nothing.
    pub(crate) fn frame(&mut self, now: Instant) -> (HashMap<i64, f32>, Vec<usize>, bool) {
        let mut progress = HashMap::with_capacity(self.transitions.len());
        let mut moved = Vec::new();
        let mut animating = false;
        self.transitions.retain(|id, transition| {
            let current = transition.progress(now);
            progress.insert(*id, current);
            if transition.measured != current {
                transition.measured = current;
                moved.push(transition.index);
            }
            let active = transition.is_animating(now);
            animating |= active;
            transition.target != 0.0 || active
        });
        (progress, moved, animating)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn hover_info_row_reverses_from_current_height_and_settles_collapsed() {
        let mut state = InfoRowState::default();
        let start = Instant::now();
        assert_eq!(state.set_hovered(1, 3, true, true, start), vec![3]);
        assert_eq!(state.frame(start).0[&1], 0.0);
        let middle = start + Duration::from_millis(80);
        let (frame, moved, _) = state.frame(middle);
        let progress = frame[&1];
        assert!(progress > 0.0 && progress < 1.0);
        assert_eq!(moved, vec![3]);
        assert_eq!(state.set_hovered(1, 3, false, true, middle), vec![3]);
        assert!((state.frame(middle).0[&1] - progress).abs() < 1e-4);
        let (frame, moved, animating) = state.frame(middle + Duration::from_millis(160));
        assert_eq!(frame[&1], 0.0);
        assert_eq!(moved, vec![3], "the settled height must be measured");
        assert!(!animating);
        assert!(
            state
                .frame(middle + Duration::from_millis(200))
                .0
                .is_empty()
        );
    }

    #[test]
    fn reduced_motion_and_collapse_leave_no_reserved_height() {
        let mut state = InfoRowState::default();
        let now = Instant::now();
        state.set_hovered(1, 0, true, false, now);
        assert_eq!(state.progress_for(1, now), 1.0);
        state.collapse(false, now);
        let (frame, _, animating) = state.frame(now);
        assert_eq!(frame[&1], 0.0);
        assert!(!animating);
    }
}
