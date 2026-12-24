//! 7-level usage-frequency Heat Scrollbar overlay.
//!
//! Adapted directly from QcClip (`src/windows/main/state/heatmap.rs` and
//! `src/windows/main/components/clipboard_list/heat_scrollbar.rs`):
//! - Compresses arbitrary list sizes into up to 256 buckets while preserving isolated peak indices.
//! - Auto-hidden when idle or unscrollable; expands when hovering the right/bottom edge.
//! - Clicking or dragging scrubs smoothly or jumps directly to high-frequency buckets.

use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, Axis, Bounds, Hsla, MouseButton, Pixels, Task, Window, div, hsla, prelude::*, px,
};

use crate::theme::Theme;
use crate::ui::metrics::RADIUS_CONTROL;
use crate::ui::typography::TEXT_META;

pub(crate) const MAX_HEAT_BUCKETS: usize = 256;
pub(crate) const HEAT_SCROLL_HIDE_DELAY: Duration = Duration::from_millis(900);
pub(crate) const HEAT_HOVER_HIDE_DELAY: Duration = Duration::from_millis(350);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HeatBucket {
    pub(crate) range: Range<usize>,
    pub(crate) total_count: u64,
    pub(crate) max_count: u64,
    pub(crate) peak_index: usize,
}

impl HeatBucket {
    pub(crate) fn new(counts: &[u64], range: Range<usize>) -> Self {
        let mut bucket = Self {
            peak_index: range.start,
            range,
            total_count: 0,
            max_count: 0,
        };
        for index in bucket.range.clone() {
            let count = counts[index];
            bucket.total_count = bucket.total_count.saturating_add(count);
            if count > bucket.max_count {
                bucket.max_count = count;
                bucket.peak_index = index;
            }
        }
        bucket
    }
}

#[derive(Default)]
pub(crate) struct ListHeatmap {
    counts: Vec<u64>,
    buckets: Rc<Vec<HeatBucket>>,
    dirty: bool,
}

impl ListHeatmap {
    pub(crate) fn replace(&mut self, counts: Vec<u64>) {
        if self.counts == counts {
            return;
        }
        self.counts = counts;
        self.buckets = Rc::default();
        self.dirty = true;
    }

    pub(crate) fn len(&self) -> usize {
        self.counts.len()
    }

    pub(crate) fn buckets(&mut self) -> Rc<Vec<HeatBucket>> {
        if self.dirty {
            let count = self.counts.len().min(MAX_HEAT_BUCKETS);
            self.buckets = Rc::new(
                (0..count)
                    .map(|slot| {
                        let start = slot * self.counts.len() / count;
                        let end = (slot + 1) * self.counts.len() / count;
                        HeatBucket::new(&self.counts, start..end)
                    })
                    .collect(),
            );
            self.dirty = false;
        }
        self.buckets.clone()
    }
}

#[derive(Default)]
pub(crate) struct HeatScrollbarState {
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) visible: bool,
    pub(crate) hovered: bool,
    pub(crate) hovered_bucket: Option<usize>,
    pub(crate) dragging: bool,
    pub(crate) hide_deadline: Option<Instant>,
    pub(crate) hide_task: Option<Task<()>>,
    last_scroll_offset: Option<Pixels>,
}

impl HeatScrollbarState {
    pub(crate) fn expanded(&self) -> bool {
        self.hovered || self.dragging
    }

    pub(crate) fn observe_scroll_offset(&mut self, offset: Pixels) -> bool {
        self.last_scroll_offset
            .replace(offset)
            .is_some_and(|prev| (prev - offset).abs() > px(0.5))
    }

    pub(crate) fn clear_on_exit(&mut self) -> bool {
        let changed =
            (!self.dragging && self.visible) || self.hovered || self.hovered_bucket.is_some();
        self.visible &= self.dragging;
        self.hovered = false;
        self.hovered_bucket = None;
        self.hide_deadline = None;
        self.hide_task = None;
        changed
    }
}

/// Maps item usage count to 7 heat intensity levels (`0..=6`), matching QcClip thresholds.
pub(crate) const fn heat_level(count: u64) -> u8 {
    match count {
        0 => 0,
        1..=9 => 1,
        10..=49 => 2,
        50..=99 => 3,
        100..=199 => 4,
        200..=499 => 5,
        _ => 6,
    }
}

/// 7-level semantic heat color ramp derived from HSL (adapts automatically to Light & Dark themes).
/// Level 0 (never pasted) stays a quiet neutral track so only genuinely used entries highlight.
pub(crate) fn heat_level_color(level: u8, dark: bool) -> Hsla {
    if dark {
        match level {
            0 => hsla(0.0, 0.0, 0.55, 0.14),
            1 => hsla(152.0 / 360.0, 0.28, 0.36, 0.72),
            2 => hsla(142.0 / 360.0, 0.36, 0.44, 0.85),
            3 => hsla(47.0 / 360.0, 0.52, 0.48, 0.90),
            4 => hsla(26.0 / 360.0, 0.58, 0.50, 0.92),
            5 => hsla(8.0 / 360.0, 0.52, 0.50, 0.95),
            _ => hsla(358.0 / 360.0, 0.58, 0.48, 1.00),
        }
    } else {
        match level {
            0 => hsla(0.0, 0.0, 0.45, 0.12),
            1 => hsla(152.0 / 360.0, 0.32, 0.56, 0.65),
            2 => hsla(146.0 / 360.0, 0.38, 0.44, 0.80),
            3 => hsla(45.0 / 360.0, 0.65, 0.55, 0.88),
            4 => hsla(27.0 / 360.0, 0.70, 0.56, 0.92),
            5 => hsla(8.0 / 360.0, 0.58, 0.55, 0.95),
            _ => hsla(1.0 / 360.0, 0.55, 0.50, 1.00),
        }
    }
}

pub(crate) fn bucket_index_at(
    buckets: &[HeatBucket],
    track_origin: Pixels,
    track_length: Pixels,
    pointer: Pixels,
) -> Option<usize> {
    if buckets.is_empty() || track_length <= px(0.0) {
        return None;
    }
    let ratio = ((pointer - track_origin) / track_length).clamp(0.0, 1.0);
    let idx = ((ratio * buckets.len() as f32).floor() as usize).min(buckets.len() - 1);
    Some(idx)
}

pub(crate) fn merged_overview_buckets(
    buckets: Rc<Vec<HeatBucket>>,
    max_slots: usize,
) -> Rc<Vec<HeatBucket>> {
    let slots = max_slots.clamp(1, MAX_HEAT_BUCKETS);
    if buckets.len() <= slots {
        return buckets;
    }
    Rc::new(
        (0..slots)
            .map(|slot| {
                let start = slot * buckets.len() / slots;
                let end = (slot + 1) * buckets.len() / slots;
                let mut merged = buckets[start].clone();
                for bucket in &buckets[start + 1..end] {
                    merged.range.end = bucket.range.end;
                    merged.total_count = merged.total_count.saturating_add(bucket.total_count);
                    if bucket.max_count > merged.max_count {
                        merged.max_count = bucket.max_count;
                        merged.peak_index = bucket.peak_index;
                    }
                }
                merged
            })
            .collect(),
    )
}

#[allow(clippy::type_complexity)]
pub(crate) struct HeatScrollbarCallbacks {
    pub(crate) on_hover: Rc<dyn Fn(bool, &mut Window, &mut gpui_kit::App)>,
    pub(crate) on_hover_bucket: Rc<dyn Fn(Option<usize>, &mut Window, &mut gpui_kit::App)>,
    pub(crate) on_jump_index: Rc<dyn Fn(usize, &mut Window, &mut gpui_kit::App)>,
    pub(crate) on_scrub_ratio: Rc<dyn Fn(f32, &mut Window, &mut gpui_kit::App)>,
    pub(crate) on_drag_end: Rc<dyn Fn(&mut Window, &mut gpui_kit::App)>,
    pub(crate) on_bounds: Rc<dyn Fn(Bounds<Pixels>, &mut gpui_kit::App)>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_heat_scrollbar(
    id: &'static str,
    theme: Theme,
    dark: bool,
    buckets: Rc<Vec<HeatBucket>>,
    state: &HeatScrollbarState,
    scroll_progress: f32,
    viewport_fraction: f32,
    scrollable: bool,
    axis: Axis,
    callbacks: HeatScrollbarCallbacks,
) -> AnyElement {
    if buckets.is_empty() || !scrollable {
        return div().into_any_element();
    }
    let horizontal = axis == Axis::Horizontal;
    let display_buckets = merged_overview_buckets(buckets, 48);
    let visible = state.visible || state.expanded();
    let expanded = state.expanded();
    let rail_thickness = if expanded { 6.0 } else { 3.0 };
    let hit_thickness = 10.0;
    let hovered_bucket = state.hovered_bucket;

    let hover_cb = Rc::clone(&callbacks.on_hover);
    let move_buckets = Rc::clone(&display_buckets);
    let move_hover_bucket = Rc::clone(&callbacks.on_hover_bucket);
    let move_scrub = Rc::clone(&callbacks.on_scrub_ratio);
    let down_buckets = Rc::clone(&display_buckets);
    let down_jump = Rc::clone(&callbacks.on_jump_index);
    let up_cb = Rc::clone(&callbacks.on_drag_end);
    let up_out_cb = Rc::clone(&callbacks.on_drag_end);
    let bounds_cb = Rc::clone(&callbacks.on_bounds);
    let track_bounds = state.bounds;
    let dragging = state.dragging;

    let thumb_fraction = viewport_fraction.clamp(0.12, 1.0);
    let thumb_pos_pct = (scroll_progress.clamp(0.0, 1.0) * (1.0 - thumb_fraction)).clamp(0.0, 1.0);

    let hovered_badge = hovered_bucket
        .and_then(|slot| display_buckets.get(slot))
        .map(|bucket| {
            let label = if bucket.max_count > 0 {
                format!(
                    "使用热度 · 第 {} 条（已贴 {} 次）",
                    bucket.peak_index + 1,
                    bucket.max_count
                )
            } else {
                format!("快速定位 · 第 {} 条", bucket.peak_index + 1)
            };
            div()
                .debug_selector(|| "clipboard-heat-tooltip".into())
                .absolute()
                .when(!horizontal, |el| el.right(px(hit_thickness + 4.0)).top_2())
                .when(horizontal, |el| {
                    el.bottom(px(hit_thickness + 4.0)).right_2()
                })
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(RADIUS_CONTROL))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_raised)
                .shadow_sm()
                .text_size(px(TEXT_META))
                .text_color(theme.text)
                .whitespace_nowrap()
                .child(label)
        });

    div()
        .id(id)
        .debug_selector(|| "clipboard-heat-scrollbar".into())
        .absolute()
        .when(!horizontal, |el| {
            el.right_0().top_0().bottom_0().w(px(hit_thickness))
        })
        .when(horizontal, |el| {
            el.left_0().right_0().bottom_0().h(px(hit_thickness))
        })
        .flex()
        .when(!horizontal, |el| el.justify_end().py_1().pr(px(2.0)))
        .when(horizontal, |el| el.items_end().px_1().pb(px(2.0)))
        .cursor_pointer()
        .on_hover(move |hovered, window, cx| {
            hover_cb(*hovered, window, cx);
        })
        .on_mouse_move(move |event, window, cx| {
            let (origin, length, pointer) = if horizontal {
                (
                    track_bounds.origin.x,
                    track_bounds.size.width,
                    event.position.x,
                )
            } else {
                (
                    track_bounds.origin.y,
                    track_bounds.size.height,
                    event.position.y,
                )
            };
            if length <= px(0.0) {
                return;
            }
            if dragging && event.pressed_button == Some(MouseButton::Left) {
                let ratio = ((pointer - origin) / length).clamp(0.0, 1.0);
                move_scrub(ratio, window, cx);
                cx.stop_propagation();
            } else {
                let slot = bucket_index_at(&move_buckets, origin, length, pointer);
                move_hover_bucket(slot, window, cx);
            }
        })
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            let (origin, length, pointer) = if horizontal {
                (
                    track_bounds.origin.x,
                    track_bounds.size.width,
                    event.position.x,
                )
            } else {
                (
                    track_bounds.origin.y,
                    track_bounds.size.height,
                    event.position.y,
                )
            };
            if let Some(slot) = bucket_index_at(&down_buckets, origin, length, pointer)
                && let Some(bucket) = down_buckets.get(slot)
            {
                down_jump(bucket.peak_index, window, cx);
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, window, cx| {
            up_cb(window, cx);
        })
        .on_mouse_up_out(MouseButton::Left, move |_, window, cx| {
            up_out_cb(window, cx);
        })
        .child(
            gpui_kit::canvas(
                move |bounds, _, cx| {
                    bounds_cb(bounds, cx);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .relative()
                .when(!horizontal, |el| {
                    el.w(px(rail_thickness)).h_full().flex().flex_col()
                })
                .when(horizontal, |el| {
                    el.h(px(rail_thickness)).w_full().flex().flex_row()
                })
                .rounded_full()
                .overflow_hidden()
                .opacity(if visible { 1.0 } else { 0.0 })
                .children(display_buckets.iter().enumerate().map(|(slot, bucket)| {
                    let level = heat_level(bucket.max_count);
                    let mut color = heat_level_color(level, dark);
                    if hovered_bucket == Some(slot) {
                        color = theme.accent.into();
                    }
                    div().flex_1().min_h(px(1.0)).min_w(px(1.0)).bg(color)
                }))
                .child(
                    // Viewport position thumb indicator on top of the heat track.
                    div()
                        .absolute()
                        .rounded_full()
                        .border_1()
                        .border_color(theme.text.opacity(0.65))
                        .bg(theme.surface_raised.opacity(0.35))
                        .when(!horizontal, |el| {
                            el.left_0()
                                .right_0()
                                .top(gpui_kit::relative(thumb_pos_pct))
                                .h(gpui_kit::relative(thumb_fraction))
                        })
                        .when(horizontal, |el| {
                            el.top_0()
                                .bottom_0()
                                .left(gpui_kit::relative(thumb_pos_pct))
                                .w(gpui_kit::relative(thumb_fraction))
                        }),
                ),
        )
        .when(expanded, |rail| rail.children(hovered_badge))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heatmap_preserves_isolated_peaks_and_level_thresholds() {
        let mut map = ListHeatmap::default();
        let mut counts = vec![0; 1_000];
        counts[777] = 250;
        counts[999] = 8;
        map.replace(counts);
        let buckets = map.buckets();
        assert_eq!(buckets.len(), MAX_HEAT_BUCKETS);
        assert_eq!(buckets.first().expect("first bucket").range.start, 0);
        assert_eq!(buckets.last().expect("last bucket").range.end, 1_000);
        let hot = buckets
            .iter()
            .find(|b| b.range.contains(&777))
            .expect("bucket containing peak 777");
        assert_eq!(hot.peak_index, 777);
        assert_eq!(hot.max_count, 250);
        assert_eq!(heat_level(0), 0);
        assert_eq!(heat_level(5), 1);
        assert_eq!(heat_level(25), 2);
        assert_eq!(heat_level(75), 3);
        assert_eq!(heat_level(150), 4);
        assert_eq!(heat_level(250), 5);
        assert_eq!(heat_level(600), 6);
    }

    #[test]
    fn merged_overview_buckets_keeps_peak_and_bucket_at_clamps() {
        let mut map = ListHeatmap::default();
        let mut counts = vec![0; 500];
        counts[420] = 520;
        map.replace(counts);
        let merged = merged_overview_buckets(map.buckets(), 32);
        assert_eq!(merged.len(), 32);
        let peak = merged
            .iter()
            .find(|b| b.range.contains(&420))
            .expect("merged bucket containing peak 420");
        assert_eq!(peak.peak_index, 420);
        assert_eq!(peak.max_count, 520);
        assert_eq!(
            bucket_index_at(&merged, px(10.0), px(320.0), px(0.0)),
            Some(0)
        );
        assert_eq!(
            bucket_index_at(&merged, px(10.0), px(320.0), px(999.0)),
            Some(31)
        );
    }
}
