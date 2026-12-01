//! Geometry of one bounded icon page, independent of persisted size intent.
use nxtools_core::{DesktopBasketLayout, DesktopTileSize};
use std::ops::Range;

pub(super) const PAGE_DURATION_MS: u64 = 180;
pub(super) const GAP: f32 = 8.;
const MIN_CELL_WIDTH: f32 = 64.;
const MIN_CELL_HEIGHT: f32 = 60.;

pub(super) fn tile_dimensions(tile_size: DesktopTileSize) -> (f32, f32, f32) {
    match tile_size {
        DesktopTileSize::Small => (72., 68., 26.),
        DesktopTileSize::Medium => (92., 84., 32.),
        DesktopTileSize::Large => (116., 104., 44.),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PageLayout {
    pub columns: usize,
    pub rows: usize,
    pub cell_width: f32,
    pub cell_height: f32,
    pub icon_size: f32,
}

impl Default for PageLayout {
    fn default() -> Self {
        Self::from_layout(DesktopBasketLayout::default(), 344., 180.)
    }
}

impl PageLayout {
    pub fn from_layout(layout: DesktopBasketLayout, width: f32, height: f32) -> Self {
        let width = width.max(0.);
        let height = height.max(0.);
        let (tile_w, tile_h, icon_size) = tile_dimensions(layout.tile_size);
        let (columns, rows, max_w, max_h) = if layout.auto_grid {
            let cols = ((width + GAP) / (tile_w + GAP)).floor().clamp(1., 12.) as usize;
            let rows = ((height + GAP) / (tile_h + GAP)).floor().clamp(1., 12.) as usize;
            (cols, rows, tile_w + 8., tile_h + 6.)
        } else {
            let max_cols = ((width + GAP) / (MIN_CELL_WIDTH + GAP)).floor().max(1.) as usize;
            let max_rows = ((height + GAP) / (MIN_CELL_HEIGHT + GAP)).floor().max(1.) as usize;
            let cols = usize::from(layout.columns.clamp(1, 8)).min(max_cols);
            let rows = usize::from(layout.rows.clamp(1, 8)).min(max_rows);
            (cols, rows, tile_w + 16., tile_h + 12.)
        };
        Self {
            columns,
            rows,
            cell_width: ((width - GAP * (columns - 1) as f32) / columns as f32)
                .min(max_w)
                .max(0.),
            cell_height: ((height - GAP * (rows - 1) as f32) / rows as f32)
                .min(max_h)
                .max(0.),
            icon_size,
        }
    }

    pub fn capacity(self) -> usize {
        self.columns * self.rows
    }

    pub fn pages(self, count: usize) -> usize {
        count.div_ceil(self.capacity()).max(1)
    }

    pub fn clamp(self, page: usize, count: usize) -> usize {
        page.min(self.pages(count) - 1)
    }

    pub fn range(self, page: usize, count: usize) -> Range<usize> {
        let start = (self.clamp(page, count) * self.capacity()).min(count);
        start..(start + self.capacity()).min(count)
    }

    pub fn page_for(self, index: usize) -> usize {
        index / self.capacity()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_slices_are_row_major_bounded_and_include_partial_tail() {
        let layout = PageLayout::from_layout(DesktopBasketLayout::default(), 344., 180.);
        assert_eq!(layout.capacity(), 6);
        assert_eq!(layout.range(0, 8), 0..6);
        assert_eq!(layout.range(1, 8), 6..8);
        assert_eq!(layout.range(900, 8), 6..8);
        assert_eq!(layout.range(0, 0), 0..0);
        assert_eq!(layout.pages(0), 1);
        assert_eq!(layout.page_for(6), 1);
    }

    #[test]
    fn actual_content_budget_reduces_grid_and_fills_cells_without_persistence() {
        let wide = PageLayout::from_layout(DesktopBasketLayout::default(), 626., 224.);
        assert_eq!((wide.columns, wide.rows), (6, 2));
        assert!(
            wide.cell_width <= 100. && wide.cell_height <= 90.,
            "widening the drawer must flow more columns instead of stretching giant tiles: {wide:?}"
        );
        let small = PageLayout::from_layout(
            DesktopBasketLayout {
                tile_size: DesktopTileSize::Small,
                ..Default::default()
            },
            626.,
            224.,
        );
        assert!(small.columns > wide.columns && small.cell_width < wide.cell_width);
        let large = PageLayout::from_layout(
            DesktopBasketLayout {
                tile_size: DesktopTileSize::Large,
                ..Default::default()
            },
            626.,
            224.,
        );
        assert!(large.columns < wide.columns && large.icon_size > wide.icon_size);
        let constrained = PageLayout::from_layout(DesktopBasketLayout::default(), 164., 110.);
        assert_eq!((constrained.columns, constrained.rows), (1, 1));
        assert!(constrained.cell_width <= 100. && constrained.cell_height <= 90.);
        let fixed = PageLayout::from_layout(
            DesktopBasketLayout {
                columns: 8,
                rows: 8,
                auto_grid: false,
                ..Default::default()
            },
            1000.,
            800.,
        );
        assert_eq!(fixed.capacity(), 64);
        assert_eq!(fixed.range(1, 129), 64..128);
        assert_eq!(fixed.range(2, 129), 128..129);
    }
}
