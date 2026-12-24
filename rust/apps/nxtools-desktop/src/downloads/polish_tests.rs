//! Shared test helpers for download settings window navigation.
use super::*;
use gpui_kit::{Modifiers, VisualTestContext};

pub(super) fn official_download_navigation_bounds(
    window: &mut VisualTestContext,
    page: DownloadSettingsPage,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    window.refresh().expect("official download navigation");
    let page_id =
        gpui_kit::ElementId::from(gpui_kit::SharedString::from(format!("0-{}", page.index())));
    let item_id = gpui_kit::ElementId::from("sidebar-item");
    window
        .update(|window, _| gpui_kit::base::test_support::snapshots(window))
        .into_iter()
        .find(|snapshot| {
            let path = snapshot.path();
            path.len() >= 2 && path[path.len() - 2] == page_id && path[path.len() - 1] == item_id
        })
        .expect("published Settings menu node")
        .bounds()
}

pub(super) fn select_official_download_page(
    window: &mut VisualTestContext,
    page: DownloadSettingsPage,
) {
    let bounds = official_download_navigation_bounds(window, page);
    window.simulate_click(bounds.center(), Modifiers::default());
    window.run_until_parked();
    window.refresh().expect("official download page");
}

pub(super) fn reveal_download_setting(
    window: &mut VisualTestContext,
    selector: &'static str,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    for _ in 0..60 {
        window.refresh().expect("real setting frame");
        if let Some(bounds) = window.debug_bounds(selector)
            && bounds.top() >= px(110.0)
            && bounds.bottom() <= px(590.0)
        {
            return bounds;
        }
        window.simulate_event(gpui_kit::ScrollEvent {
            position: gpui_kit::point(px(900.0), px(320.0)),
            delta: gpui_kit::ScrollDelta::Lines(gpui_kit::point(0.0, -2.0)),
            modifiers: Modifiers::default(),
            touch_phase: gpui_kit::TouchPhase::Moved,
            source: Default::default(),
        });
        window.run_until_parked();
    }
    panic!("setting must be reachable inside fixed content viewport: {selector}");
}

pub(super) fn official_download_group_bounds(
    window: &mut VisualTestContext,
    page: DownloadSettingsPage,
    group: usize,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    window.refresh().expect("official group");
    let snapshots = window.update(|window, _| gpui_kit::base::test_support::snapshots(window));
    let group_id =
        gpui_kit::ElementId::from(gpui_kit::SharedString::from(format!("group-{group}")));
    snapshots
        .into_iter()
        .filter(|snapshot| {
            snapshot.path().iter().any(|id| id == &group_id)
                && snapshot.role() == Some(gpui_kit::Role::Group)
                && snapshot.label() == Some(page.label())
        })
        .max_by(|a, b| {
            a.bounds()
                .size
                .width
                .as_f32()
                .total_cmp(&b.bounds().size.width.as_f32())
        })
        .unwrap_or_else(|| {
            panic!(
                "current official group content: {} group{}",
                page.label(),
                group
            )
        })
        .bounds()
}
