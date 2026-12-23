//! Pure 4-direction adaptive placement geometry for the Selection Dot floating surface.
//! Computes logical DIP rectangles clamped to the active monitor work area while keeping
//! the dot-side edge anchored near the pointer on expansion, then converts once to device px.

use nxtools_core::{SelectionDotButtonStyle, SelectionDotDirection};
use nxtools_protocol::CursorMonitorSnapshot;

pub(crate) const DOT_WINDOW_SIZE_DIP: f32 = 24.0;
pub(crate) const DOT_ANCHOR_OFFSET_X_DIP: f32 = 6.0;
pub(crate) const DOT_ANCHOR_OFFSET_Y_DIP: f32 = 4.0;

pub(crate) const TOOLBAR_HORIZONTAL_HEIGHT_DIP: f32 = 36.0;
pub(crate) const TOOLBAR_VERTICAL_WIDTH_LABEL_DIP: f32 = 164.0;
pub(crate) const TOOLBAR_VERTICAL_WIDTH_ICON_DIP: f32 = 44.0;
pub(crate) const TOOLBAR_ROW_HEIGHT_DIP: f32 = 30.0;
pub(crate) const TOOLBAR_PADDING_DIP: f32 = 8.0;
pub(crate) const TOOLBAR_MAX_HORIZONTAL_WIDTH_DIP: f32 = 580.0;
pub(crate) const TOOLBAR_MAX_VERTICAL_HEIGHT_DIP: f32 = 360.0;
pub(crate) const SUB_LIST_ROW_HEIGHT_DIP: f32 = 28.0;
pub(crate) const SUB_LIST_MAX_ROWS: usize = 6;
pub(crate) const SUB_LIST_EXTRA_PADDING_DIP: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExpandDirection {
    Right,
    Left,
    Down,
    Up,
}

impl ExpandDirection {
    pub(crate) const fn is_horizontal(self) -> bool {
        matches!(self, Self::Right | Self::Left)
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Right => "right",
            Self::Left => "left",
            Self::Down => "down",
            Self::Up => "up",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LogicalRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl LogicalRect {
    pub(crate) fn right(self) -> f32 {
        self.x + self.width
    }

    pub(crate) fn bottom(self) -> f32 {
        self.y + self.height
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeviceBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MonitorWorkArea {
    pub logical: LogicalRect,
    pub scale: f32,
}

impl MonitorWorkArea {
    pub(crate) fn from_snapshot(snapshot: Option<CursorMonitorSnapshot>) -> Self {
        let Some(mon) = snapshot else {
            return Self {
                logical: LogicalRect {
                    x: 0.0,
                    y: 0.0,
                    width: 1920.0,
                    height: 1040.0,
                },
                scale: 1.0,
            };
        };
        let scale = (mon.dpi.max(96) as f32 / 96.0).max(1.0);
        let width = mon.work_width.max(320) as f32 / scale;
        let height = mon.work_height.max(240) as f32 / scale;
        Self {
            logical: LogicalRect {
                x: mon.work_left as f32 / scale,
                y: mon.work_top as f32 / scale,
                width,
                height,
            },
            scale,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ToolbarPlacement {
    pub direction: ExpandDirection,
    pub logical: LogicalRect,
    pub device: DeviceBounds,
}

pub(crate) fn to_device_bounds(rect: LogicalRect, scale: f32) -> DeviceBounds {
    let scale = scale.max(1.0);
    DeviceBounds {
        x: (rect.x * scale).round() as i32,
        y: (rect.y * scale).round() as i32,
        width: (rect.width * scale).round().max(1.0) as i32,
        height: (rect.height * scale).round().max(1.0) as i32,
    }
}

/// Computes the collapsed dot rectangle anchored at bottom-right of `(anchor_x_px, anchor_y_px)`.
pub(crate) fn compute_dot_placement(
    anchor_x_px: i32,
    anchor_y_px: i32,
    monitor: MonitorWorkArea,
) -> (LogicalRect, DeviceBounds) {
    let anchor_x = anchor_x_px as f32 / monitor.scale;
    let anchor_y = anchor_y_px as f32 / monitor.scale;
    let wa = monitor.logical;
    let max_x = (wa.right() - DOT_WINDOW_SIZE_DIP).max(wa.x);
    let max_y = (wa.bottom() - DOT_WINDOW_SIZE_DIP).max(wa.y);
    let logical = LogicalRect {
        x: (anchor_x + DOT_ANCHOR_OFFSET_X_DIP).clamp(wa.x, max_x),
        y: (anchor_y + DOT_ANCHOR_OFFSET_Y_DIP).clamp(wa.y, max_y),
        width: DOT_WINDOW_SIZE_DIP,
        height: DOT_WINDOW_SIZE_DIP,
    };
    let device = to_device_bounds(logical, monitor.scale);
    (logical, device)
}

/// Estimates horizontal and vertical toolbar logical sizes from rendered items.
pub(crate) fn estimate_toolbar_sizes(
    button_labels: &[String],
    inline_pills: &[String],
    has_search_switcher: bool,
    style: SelectionDotButtonStyle,
    sub_list_rows: usize,
) -> ((f32, f32), (f32, f32)) {
    let gap = 4.0;
    let mut h_width = TOOLBAR_PADDING_DIP + 2.0; // padding + borders
    let mut item_count = 0usize;

    for pill in inline_pills {
        let chars = pill.chars().count().clamp(4, 24) as f32;
        h_width += (chars * 8.0 + 20.0).clamp(64.0, 180.0);
        item_count += 1;
    }
    for label in button_labels {
        let w = match style {
            SelectionDotButtonStyle::IconAndLabel => {
                let cjk_or_wide = label
                    .chars()
                    .map(|c| if c.is_ascii() { 7.2 } else { 13.0 })
                    .sum::<f32>();
                (cjk_or_wide + 32.0).clamp(62.0, 138.0)
            }
            SelectionDotButtonStyle::IconOnly => 30.0,
        };
        h_width += w;
        item_count += 1;
    }
    if has_search_switcher {
        h_width += 22.0;
        item_count += 1;
    }
    if item_count > 1 {
        h_width += (item_count - 1) as f32 * gap;
    }

    let sub_rows = sub_list_rows.min(SUB_LIST_MAX_ROWS);
    let sub_height = if sub_rows > 0 {
        sub_rows as f32 * SUB_LIST_ROW_HEIGHT_DIP + SUB_LIST_EXTRA_PADDING_DIP
    } else {
        0.0
    };

    let h_size = (
        h_width.clamp(112.0, TOOLBAR_MAX_HORIZONTAL_WIDTH_DIP),
        TOOLBAR_HORIZONTAL_HEIGHT_DIP + sub_height,
    );

    let total_v_rows = (inline_pills.len() + button_labels.len()).max(1);
    let v_width = match style {
        SelectionDotButtonStyle::IconAndLabel => {
            if inline_pills.is_empty() {
                TOOLBAR_VERTICAL_WIDTH_LABEL_DIP
            } else {
                188.0
            }
        }
        SelectionDotButtonStyle::IconOnly => {
            if !inline_pills.is_empty() || sub_rows > 0 {
                168.0
            } else {
                TOOLBAR_VERTICAL_WIDTH_ICON_DIP
            }
        }
    };
    let v_height = (TOOLBAR_PADDING_DIP
        + 2.0
        + total_v_rows as f32 * TOOLBAR_ROW_HEIGHT_DIP
        + (total_v_rows.saturating_sub(1)) as f32 * 2.0
        + sub_height)
        .min(TOOLBAR_MAX_VERTICAL_HEIGHT_DIP);

    (h_size, (v_width, v_height))
}

/// Chooses the best expansion direction and clamps bounds into `monitor.logical` while
/// keeping the dot-side edge anchored to `dot` so the toolbar never jumps away from the cursor.
pub(crate) fn compute_toolbar_placement(
    dot: LogicalRect,
    preference: SelectionDotDirection,
    horizontal_size: (f32, f32),
    vertical_size: (f32, f32),
    monitor: MonitorWorkArea,
) -> ToolbarPlacement {
    let wa = monitor.logical;
    let h_w = horizontal_size.0.min((wa.width - 8.0).max(80.0));
    let h_h = horizontal_size.1.min((wa.height - 8.0).max(36.0));
    let v_w = vertical_size.0.min((wa.width - 8.0).max(40.0));
    let v_h = vertical_size.1.min((wa.height - 8.0).max(60.0));

    let candidates: &[ExpandDirection] = match preference {
        SelectionDotDirection::AutoHorizontal => &[
            ExpandDirection::Right,
            ExpandDirection::Left,
            ExpandDirection::Down,
            ExpandDirection::Up,
        ],
        SelectionDotDirection::AutoVertical => &[
            ExpandDirection::Down,
            ExpandDirection::Up,
            ExpandDirection::Right,
            ExpandDirection::Left,
        ],
        SelectionDotDirection::HorizontalOnly => &[ExpandDirection::Right, ExpandDirection::Left],
        SelectionDotDirection::VerticalOnly => &[ExpandDirection::Down, ExpandDirection::Up],
    };

    let candidate_rect = |dir: ExpandDirection| -> (LogicalRect, bool, f32) {
        match dir {
            ExpandDirection::Right => {
                let fits = dot.x + h_w <= wa.right() && dot.y + h_h <= wa.bottom() + 24.0;
                let slack = wa.right() - (dot.x + h_w);
                let rect = LogicalRect {
                    x: dot.x.clamp(wa.x, (wa.right() - h_w).max(wa.x)),
                    y: dot.y.clamp(wa.y, (wa.bottom() - h_h).max(wa.y)),
                    width: h_w,
                    height: h_h,
                };
                (rect, fits && dot.x >= wa.x, slack)
            }
            ExpandDirection::Left => {
                let raw_x = dot.right() - h_w;
                let fits = raw_x >= wa.x && dot.y + h_h <= wa.bottom() + 24.0;
                let slack = raw_x - wa.x;
                let rect = LogicalRect {
                    x: raw_x.clamp(wa.x, (wa.right() - h_w).max(wa.x)),
                    y: dot.y.clamp(wa.y, (wa.bottom() - h_h).max(wa.y)),
                    width: h_w,
                    height: h_h,
                };
                (rect, fits, slack)
            }
            ExpandDirection::Down => {
                let fits = dot.y + v_h <= wa.bottom() && dot.x + v_w <= wa.right() + 24.0;
                let slack = wa.bottom() - (dot.y + v_h);
                let rect = LogicalRect {
                    x: dot.x.clamp(wa.x, (wa.right() - v_w).max(wa.x)),
                    y: dot.y.clamp(wa.y, (wa.bottom() - v_h).max(wa.y)),
                    width: v_w,
                    height: v_h,
                };
                (rect, fits && dot.y >= wa.y, slack)
            }
            ExpandDirection::Up => {
                let raw_y = dot.bottom() - v_h;
                let fits = raw_y >= wa.y && dot.x + v_w <= wa.right() + 24.0;
                let slack = raw_y - wa.y;
                let rect = LogicalRect {
                    x: dot.x.clamp(wa.x, (wa.right() - v_w).max(wa.x)),
                    y: raw_y.clamp(wa.y, (wa.bottom() - v_h).max(wa.y)),
                    width: v_w,
                    height: v_h,
                };
                (rect, fits, slack)
            }
        }
    };

    for &dir in candidates {
        let (rect, fits, _) = candidate_rect(dir);
        if fits {
            return ToolbarPlacement {
                direction: dir,
                logical: rect,
                device: to_device_bounds(rect, monitor.scale),
            };
        }
    }

    // Fallback: pick candidate with maximum available slack on allowed directions.
    let mut best_dir = candidates[0];
    let (mut best_rect, _, mut best_slack) = candidate_rect(best_dir);
    for &dir in &candidates[1..] {
        let (rect, _, slack) = candidate_rect(dir);
        if slack > best_slack {
            best_dir = dir;
            best_rect = rect;
            best_slack = slack;
        }
    }
    ToolbarPlacement {
        direction: best_dir,
        logical: best_rect,
        device: to_device_bounds(best_rect, monitor.scale),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor_1080p() -> MonitorWorkArea {
        MonitorWorkArea {
            logical: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1040.0,
            },
            scale: 1.0,
        }
    }

    #[test]
    fn auto_horizontal_expands_right_normally_and_flips_left_near_right_edge() {
        let mon = monitor_1080p();
        let (dot_mid, _) = compute_dot_placement(400, 300, mon);
        let right = compute_toolbar_placement(
            dot_mid,
            SelectionDotDirection::AutoHorizontal,
            (320.0, 36.0),
            (164.0, 160.0),
            mon,
        );
        assert_eq!(right.direction, ExpandDirection::Right);
        assert!((right.logical.x - dot_mid.x).abs() < 0.01);

        let (dot_edge, _) = compute_dot_placement(1860, 300, mon);
        let left = compute_toolbar_placement(
            dot_edge,
            SelectionDotDirection::AutoHorizontal,
            (320.0, 36.0),
            (164.0, 160.0),
            mon,
        );
        assert_eq!(left.direction, ExpandDirection::Left);
        // Right edge stays anchored to dot's right edge!
        assert!((left.logical.right() - dot_edge.right()).abs() < 0.01);
        assert!(left.logical.x >= 0.0);
    }

    #[test]
    fn auto_vertical_expands_down_normally_and_flips_up_near_bottom_edge() {
        let mon = monitor_1080p();
        let (dot_top, _) = compute_dot_placement(400, 200, mon);
        let down = compute_toolbar_placement(
            dot_top,
            SelectionDotDirection::AutoVertical,
            (320.0, 36.0),
            (164.0, 180.0),
            mon,
        );
        assert_eq!(down.direction, ExpandDirection::Down);
        assert!((down.logical.y - dot_top.y).abs() < 0.01);

        let (dot_bottom, _) = compute_dot_placement(400, 990, mon);
        let up = compute_toolbar_placement(
            dot_bottom,
            SelectionDotDirection::AutoVertical,
            (320.0, 36.0),
            (164.0, 180.0),
            mon,
        );
        assert_eq!(up.direction, ExpandDirection::Up);
        // Bottom edge stays anchored to dot's bottom edge!
        assert!((up.logical.bottom() - dot_bottom.bottom()).abs() < 0.01);
    }

    #[test]
    fn auto_horizontal_falls_back_to_vertical_when_narrow_screen_cannot_fit_either_horizontal_side()
    {
        let narrow = MonitorWorkArea {
            logical: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 480.0,
                height: 800.0,
            },
            scale: 1.0,
        };
        let (dot_center, _) = compute_dot_placement(220, 200, narrow);
        let placement = compute_toolbar_placement(
            dot_center,
            SelectionDotDirection::AutoHorizontal,
            (320.0, 36.0),
            (164.0, 160.0),
            narrow,
        );
        assert_eq!(placement.direction, ExpandDirection::Down);
    }

    #[test]
    fn negative_origin_144_dpi_secondary_monitor_clamps_and_scales_accurately() {
        let snapshot = CursorMonitorSnapshot {
            display_id: 2,
            dpi: 144, // 1.5x
            work_left: -1920,
            work_top: 0,
            work_width: 1920,
            work_height: 1032,
        };
        let mon = MonitorWorkArea::from_snapshot(Some(snapshot));
        assert!((mon.scale - 1.5).abs() < 0.01);
        let (dot, dot_dev) = compute_dot_placement(-60, 300, mon);
        assert!(dot_dev.x + dot_dev.width <= 0);

        let bar = compute_toolbar_placement(
            dot,
            SelectionDotDirection::AutoHorizontal,
            (300.0, 36.0),
            (164.0, 160.0),
            mon,
        );
        assert_eq!(bar.direction, ExpandDirection::Left);
        assert!(bar.device.x >= -1920);
        assert!(bar.device.x + bar.device.width <= 0);
        assert_eq!(bar.device.height, 54); // 36 DIP * 1.5
    }
}
