//! Intra-list drag reorder preview with pinned-partition guards, real-time sibling
//! displacement animation, and automatic cancellation when dragged outside the viewport.
//!
//! Adapted from QcClip (`src/windows/main/components/clipboard_list/reorder.rs`).

use std::time::Instant;

use gpui_kit::{Bounds, Pixels, Point};

const REORDER_SHIFT_SECONDS: f32 = 0.14;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClipboardItemDrag {
    pub(crate) item_id: i64,
    pub(crate) is_pinned: bool,
    pub(crate) source_index: usize,
    pub(crate) label: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ReorderPreviewState {
    pub(crate) source_id: Option<i64>,
    pub(crate) source_pinned: bool,
    pub(crate) source_index: usize,
    pub(crate) target_id: Option<i64>,
    pub(crate) target_index: Option<usize>,
    shift_started_at: Option<Instant>,
}

impl ReorderPreviewState {
    pub(crate) fn is_active(&self) -> bool {
        self.source_id.is_some()
    }

    pub(crate) fn begin(&mut self, item_id: i64, is_pinned: bool, source_index: usize) {
        self.source_id = Some(item_id);
        self.source_pinned = is_pinned;
        self.source_index = source_index;
        self.target_id = None;
        self.target_index = None;
        self.shift_started_at = None;
    }

    /// Update the live drop target while enforcing pinned/unpinned partition boundaries.
    ///
    /// - Dragging within the same partition targets `row_id` directly.
    /// - Dragging a pinned item over an unpinned item clamps to the last pinned row.
    /// - Dragging an unpinned item over a pinned item is ignored.
    pub(crate) fn hover_target(
        &mut self,
        row_id: i64,
        row_pinned: bool,
        row_index: usize,
        entries: &[(i64, bool)],
        now: Instant,
    ) -> bool {
        let Some(source_id) = self.source_id else {
            return false;
        };
        let (resolved_id, resolved_idx) = if row_pinned == self.source_pinned {
            (row_id, row_index)
        } else if self.source_pinned {
            // Clamp pinned drags to the last pinned entry in the visible list.
            let Some((idx, (id, _))) = entries
                .iter()
                .enumerate()
                .rev()
                .find(|(_, (_, pinned))| *pinned)
            else {
                return false;
            };
            (*id, idx)
        } else {
            return false;
        };

        if resolved_id == source_id {
            if self.target_id.is_some() {
                self.target_id = None;
                self.target_index = None;
                self.shift_started_at = Some(now);
                return true;
            }
            return false;
        }
        if self.target_id == Some(resolved_id) && self.target_index == Some(resolved_idx) {
            return false;
        }
        self.target_id = Some(resolved_id);
        self.target_index = Some(resolved_idx);
        self.shift_started_at = Some(now);
        true
    }

    /// Computes live displacement (in logical px) for a sibling row at `index` to make room
    /// for the dragged item. Returns `(offset_px, still_animating)`.
    pub(crate) fn displacement_for_index(
        &self,
        index: usize,
        row_extent: f32,
        animated: bool,
        now: Instant,
    ) -> (f32, bool) {
        let (Some(_), Some(target_index)) = (self.source_id, self.target_index) else {
            return (0.0, false);
        };
        let direction = if self.source_index < target_index
            && index > self.source_index
            && index <= target_index
        {
            -1.0_f32
        } else if self.source_index > target_index
            && index >= target_index
            && index < self.source_index
        {
            1.0_f32
        } else {
            return (0.0, false);
        };
        if !animated {
            return (direction * row_extent, false);
        }
        let elapsed = self.shift_started_at.map_or(REORDER_SHIFT_SECONDS, |t| {
            now.saturating_duration_since(t).as_secs_f32()
        });
        let raw = (elapsed / REORDER_SHIFT_SECONDS).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - raw).powi(3);
        (direction * row_extent * eased, raw < 1.0)
    }

    /// Cancels the live reorder preview immediately when the pointer leaves the list viewport.
    pub(crate) fn cancel_preview_if_outside(
        &mut self,
        pointer: Point<Pixels>,
        viewport: Bounds<Pixels>,
    ) -> bool {
        if self.source_id.is_none() || self.target_id.is_none() {
            return false;
        }
        if viewport.contains(&pointer) {
            return false;
        }
        self.target_id = None;
        self.target_index = None;
        self.shift_started_at = None;
        true
    }

    /// Finishes the drag gesture. Commits `(source_id, target_id)` only when released inside
    /// the viewport with a distinct target; otherwise cancels cleanly.
    pub(crate) fn finish(&mut self, inside_viewport: bool) -> Option<(i64, i64)> {
        let source = self.source_id.take();
        let target = self.target_id.take();
        self.target_index = None;
        self.shift_started_at = None;
        if inside_viewport {
            match (source, target) {
                (Some(s), Some(t)) if s != t => Some((s, t)),
                _ => None,
            }
        } else {
            None
        }
    }

    pub(crate) fn cancel(&mut self) -> bool {
        let had = self.source_id.is_some() || self.target_id.is_some();
        self.source_id = None;
        self.target_id = None;
        self.target_index = None;
        self.shift_started_at = None;
        had
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size};
    use std::time::Duration;

    #[test]
    fn enforces_pinned_partition_and_computes_sibling_displacement() {
        let entries = vec![(1, true), (2, true), (3, false), (4, false), (5, false)];
        let mut state = ReorderPreviewState::default();
        let now = Instant::now();

        // Dragging unpinned item 5 upward to unpinned item 3 shifts items 3 and 4 downward (+extent).
        state.begin(5, false, 4);
        assert!(state.hover_target(3, false, 2, &entries, now));
        assert_eq!(state.target_id, Some(3));
        assert_eq!(
            state.displacement_for_index(2, 56.0, false, now),
            (56.0, false)
        );
        assert_eq!(
            state.displacement_for_index(3, 56.0, false, now),
            (56.0, false)
        );
        assert_eq!(
            state.displacement_for_index(1, 56.0, false, now),
            (0.0, false)
        );
        let mid = now + Duration::from_millis(70);
        let (mid_shift, animating) = state.displacement_for_index(2, 56.0, true, mid);
        assert!(mid_shift > 0.0 && mid_shift < 56.0 && animating);

        // Unpinned item cannot intrude into pinned row 1.
        assert!(!state.hover_target(1, true, 0, &entries, now));
        assert_eq!(state.target_id, Some(3));

        // Pinned item 1 dragged over unpinned item 4 clamps to last pinned row 2.
        state.begin(1, true, 0);
        assert!(state.hover_target(4, false, 3, &entries, now));
        assert_eq!(state.target_id, Some(2));
        assert_eq!(state.target_index, Some(1));
    }

    #[test]
    fn dragging_outside_viewport_cancels_preview_and_release_does_not_commit() {
        let entries = vec![(10, false), (20, false)];
        let mut state = ReorderPreviewState::default();
        let now = Instant::now();
        let viewport = Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(400.0)));

        state.begin(10, false, 0);
        assert!(state.hover_target(20, false, 1, &entries, now));
        assert!(!state.cancel_preview_if_outside(point(px(50.0), px(50.0)), viewport));
        assert_eq!(state.target_id, Some(20));

        assert!(state.cancel_preview_if_outside(point(px(350.0), px(50.0)), viewport));
        assert_eq!(state.target_id, None);
        assert_eq!(state.finish(false), None);

        // Releasing inside with an active target commits.
        state.begin(10, false, 0);
        assert!(state.hover_target(20, false, 1, &entries, now));
        assert_eq!(state.finish(true), Some((10, 20)));
    }
}
