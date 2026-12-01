//! Pure drawer geometry. Inputs are validated Core metadata and current native display facts.
//! All returned rectangles/offsets are device pixels, never GPUI logical coordinates.

use nxtools_core::{DesktopBasket, DesktopEdge};
use nxtools_protocol::desktop_management::{DesktopDisplay, DesktopEnvironment, DesktopRect};
use uuid::Uuid;

pub const TAB_THICKNESS_DIP: f64 = 32.0;
pub const TAB_MIN_VERTICAL_LENGTH_DIP: f64 = 76.0;
pub const TAB_MAX_VERTICAL_LENGTH_DIP: f64 = 168.0;
pub const TAB_MIN_HORIZONTAL_LENGTH_DIP: f64 = 88.0;
pub const TAB_MAX_HORIZONTAL_LENGTH_DIP: f64 = 180.0;
const TAB_GAP_DIP: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabOffset {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BasketPlacement {
    pub basket_id: Uuid,
    pub device_name: String,
    pub used_fallback: bool,
    pub dpi: u32,
    pub edge: DesktopEdge,
    /// Collapsed native client bounds: no hidden panel or adjacent-display overhang.
    pub tab_rect: DesktopRect,
    /// Expanded native client bounds, including the attached tab.
    pub panel_rect: DesktopRect,
    /// Tab origin within panel_rect. Collapsed local origin is always (0, 0).
    pub tab_offset: TabOffset,
    /// No separated slot remained; the requested clamped position is still returned.
    pub edge_exhausted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedPlacement {
    pub display_device_name: String,
    pub edge: DesktopEdge,
    /// Fraction of usable tab travel: 0 is the first fully visible slot, 1 the last.
    /// A tab filling its entire edge has anchor 0.5.
    pub anchor: f64,
}

/// Computes all drawers without changing saved bindings, anchors or DIP dimensions.
/// Output follows input order; collision priority is ascending stable basket ID, so
/// changing enumeration order does not move drawers. Equal-distance slots prefer
/// the smaller screen coordinate. Empty display facts produce no placements.
///
/// Left and right edges use a slim vertical edge tab (32 DIP wide); top and bottom edges
/// use a slim horizontal edge tab (32 DIP tall). Only a work area smaller than the control
/// may reduce its native extent.
pub fn compute_placements(
    baskets: &[DesktopBasket],
    displays: &[DesktopDisplay],
) -> Vec<BasketPlacement> {
    let mut priority: Vec<_> = baskets.iter().enumerate().collect();
    priority.sort_by_key(|(_, basket)| basket.id);
    let mut placed: Vec<(usize, BasketPlacement)> = Vec::with_capacity(baskets.len());
    for (index, basket) in priority {
        let Some(display) = resolve_display(&basket.display_device_name, displays) else {
            continue;
        };
        let area = display.work_area;
        let (tab_width, tab_height) = tab_size(&basket.name, basket.edge, display);
        let (minimum, length) = edge_axis(area, basket.edge);
        let extent = if vertical(basket.edge) {
            tab_height
        } else {
            tab_width
        };
        let desired = minimum + (f64::from(length - extent) * basket.anchor).round() as i32;
        let occupied = occupied_slots(
            placed.iter().map(|(_, placement)| placement),
            &display.device_name,
            basket.edge,
        );
        let (start, edge_exhausted) = nearest_free(
            desired,
            minimum,
            length,
            extent,
            scaled(TAB_GAP_DIP, display.dpi),
            &occupied,
        );
        let tab_rect = match basket.edge {
            DesktopEdge::Left => rect_at(area.left, start, tab_width, tab_height),
            DesktopEdge::Right => rect_at(area.right - tab_width, start, tab_width, tab_height),
            DesktopEdge::Top => rect_at(start, area.top, tab_width, tab_height),
            DesktopEdge::Bottom => rect_at(start, area.bottom - tab_height, tab_width, tab_height),
        };
        let panel_width = scaled(f64::from(basket.panel_width), display.dpi)
            .max(tab_width)
            .min(width(area));
        let panel_height = scaled(f64::from(basket.panel_height), display.dpi)
            .max(tab_height)
            .min(height(area));
        let centered_x = (tab_rect.left - (panel_width - tab_width) / 2)
            .clamp(area.left, area.right - panel_width);
        let centered_y = (tab_rect.top - (panel_height - tab_height) / 2)
            .clamp(area.top, area.bottom - panel_height);
        let (panel_x, panel_y) = match basket.edge {
            DesktopEdge::Left => (area.left, centered_y),
            DesktopEdge::Right => (area.right - panel_width, centered_y),
            DesktopEdge::Top => (centered_x, area.top),
            DesktopEdge::Bottom => (centered_x, area.bottom - panel_height),
        };
        let panel_rect = rect_at(panel_x, panel_y, panel_width, panel_height);
        placed.push((
            index,
            BasketPlacement {
                basket_id: basket.id,
                device_name: display.device_name.clone(),
                used_fallback: !display
                    .device_name
                    .eq_ignore_ascii_case(&basket.display_device_name),
                dpi: display.dpi,
                edge: basket.edge,
                tab_rect,
                panel_rect,
                tab_offset: TabOffset {
                    x: tab_rect.left - panel_x,
                    y: tab_rect.top - panel_y,
                },
                edge_exhausted,
            },
        ));
    }
    placed.sort_by_key(|(index, _)| *index);
    placed.into_iter().map(|(_, placement)| placement).collect()
}

/// Initial cursor-display/right-edge nearest-free center, ready to save at creation.
/// Existing saved bindings are never rewritten, including temporary fallback drawers.
/// If cursor facts are stale, uses the primary display instead. None means no displays.
pub fn initial_placement(
    name: &str,
    baskets: &[DesktopBasket],
    environment: &DesktopEnvironment,
) -> Option<SavedPlacement> {
    let display = resolve_display(&environment.cursor_device_name, &environment.displays)?;
    let placed = compute_placements(baskets, &environment.displays);
    let edge = DesktopEdge::Right;
    let (_, extent) = tab_size(name, edge, display);
    let (minimum, length) = edge_axis(display.work_area, edge);
    let occupied = occupied_slots(placed.iter(), &display.device_name, edge);
    let (start, _) = nearest_free(
        minimum + (length - extent) / 2,
        minimum,
        length,
        extent,
        scaled(TAB_GAP_DIP, display.dpi),
        &occupied,
    );
    Some(SavedPlacement {
        display_device_name: display.device_name.clone(),
        edge,
        anchor: anchor_from_center(
            f64::from(start) + f64::from(extent) / 2.0,
            minimum,
            length,
            extent,
        ),
    })
}

/// Snap the actual final *collapsed tab client* rectangle after a completed native
/// move. Collapse before starting that gesture; cancellation must not call this API.
/// Display ownership uses greatest overlap with display bounds, then nearest bounds;
/// ties prefer primary, then stable device name. Edges use the selected work area,
/// with equal distances resolved Left, Right, Top, Bottom. The final native center
/// is normalized using the destination DPI/tab size, without scaling native pixels.
/// Collision displacement is runtime-only and is not folded into the saved anchor.
pub fn snap_placement(
    basket: &DesktopBasket,
    final_tab_rect: DesktopRect,
    displays: &[DesktopDisplay],
) -> Option<SavedPlacement> {
    if !final_tab_rect.is_valid() {
        return None;
    }
    let display = displays
        .iter()
        .filter(|display| usable(display))
        .min_by(|a, b| {
            overlap(final_tab_rect, b.bounds)
                .cmp(&overlap(final_tab_rect, a.bounds))
                .then_with(|| {
                    bounds_distance(final_tab_rect, a.bounds)
                        .total_cmp(&bounds_distance(final_tab_rect, b.bounds))
                })
                .then_with(|| display_priority(a, b))
        })?;
    let area = display.work_area;
    // Compare movement to fully reachable edge slots, not infinite edge lines.
    let clamped_x = final_tab_rect.left.clamp(
        area.left,
        (area.right - width(final_tab_rect)).max(area.left),
    );
    let clamped_y = final_tab_rect.top.clamp(
        area.top,
        (area.bottom - height(final_tab_rect)).max(area.top),
    );
    let x_shift = f64::from(clamped_x) - f64::from(final_tab_rect.left);
    let y_shift = f64::from(clamped_y) - f64::from(final_tab_rect.top);
    let distances = [
        (
            DesktopEdge::Left,
            (f64::from(final_tab_rect.left) - f64::from(area.left)).powi(2) + y_shift.powi(2),
        ),
        (
            DesktopEdge::Right,
            (f64::from(final_tab_rect.right) - f64::from(area.right)).powi(2) + y_shift.powi(2),
        ),
        (
            DesktopEdge::Top,
            (f64::from(final_tab_rect.top) - f64::from(area.top)).powi(2) + x_shift.powi(2),
        ),
        (
            DesktopEdge::Bottom,
            (f64::from(final_tab_rect.bottom) - f64::from(area.bottom)).powi(2) + x_shift.powi(2),
        ),
    ];
    let edge = distances.iter().min_by(|a, b| a.1.total_cmp(&b.1))?.0;
    let (tab_width, tab_height) = tab_size(&basket.name, edge, display);
    let (minimum, length) = edge_axis(area, edge);
    let (start, final_extent) = edge_axis(final_tab_rect, edge);
    let extent = if vertical(edge) {
        tab_height
    } else {
        tab_width
    };
    Some(SavedPlacement {
        display_device_name: display.device_name.clone(),
        edge,
        anchor: anchor_from_center(
            f64::from(start) + f64::from(final_extent) / 2.0,
            minimum,
            length,
            extent,
        ),
    })
}

/// Computes the saved along-edge anchor that keeps an expanded panel centered at `panel_rect`
/// after an interactive edge resize without jumping on release.
pub fn anchor_for_panel_rect(
    basket: &DesktopBasket,
    panel_rect: DesktopRect,
    displays: &[DesktopDisplay],
) -> Option<f64> {
    if !panel_rect.is_valid() {
        return None;
    }
    let display = resolve_display(&basket.display_device_name, displays)?;
    let (tab_width, tab_height) = tab_size(&basket.name, basket.edge, display);
    let (minimum, length) = edge_axis(display.work_area, basket.edge);
    let (start, panel_extent) = edge_axis(panel_rect, basket.edge);
    let tab_extent = if vertical(basket.edge) {
        tab_height
    } else {
        tab_width
    };
    Some(anchor_from_center(
        f64::from(start) + f64::from(panel_extent) / 2.0,
        minimum,
        length,
        tab_extent,
    ))
}

fn usable(display: &DesktopDisplay) -> bool {
    display.dpi > 0 && display.bounds.is_valid() && display.work_area.is_valid()
}

fn display_priority(a: &DesktopDisplay, b: &DesktopDisplay) -> std::cmp::Ordering {
    b.is_primary
        .cmp(&a.is_primary)
        .then_with(|| a.device_name.cmp(&b.device_name))
}

fn resolve_display<'a>(
    preferred: &str,
    displays: &'a [DesktopDisplay],
) -> Option<&'a DesktopDisplay> {
    displays
        .iter()
        .filter(|display| usable(display))
        .min_by(|a, b| {
            let a_matches = a.device_name.eq_ignore_ascii_case(preferred);
            let b_matches = b.device_name.eq_ignore_ascii_case(preferred);
            b_matches
                .cmp(&a_matches)
                .then_with(|| display_priority(a, b))
        })
}

fn scaled(dip: f64, dpi: u32) -> i32 {
    (dip * f64::from(dpi) / 96.0).round().max(1.0) as i32
}

fn tab_size(name: &str, edge: DesktopEdge, display: &DesktopDisplay) -> (i32, i32) {
    if vertical(edge) {
        let height_dip = (name.chars().count() as f64 * 16.0 + 28.0)
            .clamp(TAB_MIN_VERTICAL_LENGTH_DIP, TAB_MAX_VERTICAL_LENGTH_DIP);
        (
            scaled(TAB_THICKNESS_DIP, display.dpi).min(width(display.work_area)),
            scaled(height_dip, display.dpi).min(height(display.work_area)),
        )
    } else {
        // Approximate label advance plus official horizontal padding; rendering ellipsizes.
        let text_width: f64 = name
            .chars()
            .map(|ch| if ch.is_ascii() { 7.0 } else { 14.0 })
            .sum();
        let width_dip =
            (text_width + 32.0).clamp(TAB_MIN_HORIZONTAL_LENGTH_DIP, TAB_MAX_HORIZONTAL_LENGTH_DIP);
        (
            scaled(width_dip, display.dpi).min(width(display.work_area)),
            scaled(TAB_THICKNESS_DIP, display.dpi).min(height(display.work_area)),
        )
    }
}

fn vertical(edge: DesktopEdge) -> bool {
    matches!(edge, DesktopEdge::Left | DesktopEdge::Right)
}

fn edge_axis(rect: DesktopRect, edge: DesktopEdge) -> (i32, i32) {
    if vertical(edge) {
        (rect.top, height(rect))
    } else {
        (rect.left, width(rect))
    }
}

fn occupied_slots<'a>(
    placements: impl Iterator<Item = &'a BasketPlacement>,
    device: &str,
    edge: DesktopEdge,
) -> Vec<(i32, i32)> {
    placements
        .filter(|placed| placed.device_name == device && placed.edge == edge)
        .map(|placed| {
            let (start, extent) = edge_axis(placed.tab_rect, edge);
            (start, start + extent)
        })
        .collect()
}

fn nearest_free(
    desired: i32,
    minimum: i32,
    length: i32,
    extent: i32,
    gap: i32,
    occupied: &[(i32, i32)],
) -> (i32, bool) {
    let maximum = minimum + length - extent;
    let desired = desired.clamp(minimum, maximum);
    let mut candidates = vec![desired, minimum, maximum];
    for &(start, end) in occupied {
        candidates.extend([start - extent - gap, end + gap]);
    }
    let free = candidates
        .into_iter()
        .filter(|&start| start >= minimum && start <= maximum)
        .filter(|&start| {
            occupied.iter().all(|&(other_start, other_end)| {
                start + extent + gap <= other_start || start >= other_end + gap
            })
        })
        .min_by_key(|&start| ((i64::from(start) - i64::from(desired)).abs(), start));
    match free {
        Some(start) => (start, false),
        None => (desired, true),
    }
}

fn anchor_from_center(center: f64, minimum: i32, length: i32, extent: i32) -> f64 {
    let travel = length - extent;
    if travel == 0 {
        0.5
    } else {
        ((center - f64::from(minimum) - f64::from(extent) / 2.0) / f64::from(travel))
            .clamp(0.0, 1.0)
    }
}

fn width(rect: DesktopRect) -> i32 {
    rect.right - rect.left
}
fn height(rect: DesktopRect) -> i32 {
    rect.bottom - rect.top
}
fn rect_at(left: i32, top: i32, width: i32, height: i32) -> DesktopRect {
    DesktopRect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn overlap(a: DesktopRect, b: DesktopRect) -> i64 {
    i64::from((a.right.min(b.right) - a.left.max(b.left)).max(0))
        * i64::from((a.bottom.min(b.bottom) - a.top.max(b.top)).max(0))
}

fn bounds_distance(a: DesktopRect, b: DesktopRect) -> f64 {
    let dx = f64::from((b.left - a.right).max(a.left - b.right).max(0));
    let dy = f64::from((b.top - a.bottom).max(a.top - b.bottom).max(0));
    dx * dx + dy * dy
}

#[cfg(test)]
#[path = "placement/tests.rs"]
mod tests;
