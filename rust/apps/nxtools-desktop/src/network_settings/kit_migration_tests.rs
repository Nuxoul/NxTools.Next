//! Shared test helpers for global settings window navigation and focus.
use super::*;
use gpui_kit::base::test_support;
use gpui_kit::{AppContext, TestAppContext, VisualTestContext};

pub(super) fn fixture(
    cx: &mut TestAppContext,
) -> (
    Entity<NetworkSettingsApplication>,
    Entity<NetworkSettingsView>,
    VisualTestContext,
    PathBuf,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = std::env::temp_dir().join(format!("nxtools-queue09-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).expect("temp config directory");
    let config = AppConfig::default();
    let path = directory.join("config.json");
    config.save_to(&path).expect("synthetic config");
    let policy = NetworkPolicy::new(config.network.clone()).expect("isolated policy");
    let application = cx.update(|cx| {
        let notifications = cx.new(|_| NotificationCenter::default());
        cx.new(|_| {
            NetworkSettingsApplication::new(
                policy,
                config,
                path,
                notifications,
                None,
                Rc::new(RefCell::new(SystemSettings::default())),
                false,
            )
        })
    });
    cx.update(|cx| application.update(cx, |application, cx| application.open_window(cx)));
    cx.run_until_parked();
    let (handle, view) = cx.read(|cx| {
        let app = application.read(cx);
        (
            app.window.expect("window"),
            app.settings_view.clone().expect("view"),
        )
    });
    let mut surface = VisualTestContext::from_window(handle, cx);
    surface.simulate_resize(size(px(720.0), px(480.0)));
    surface.update(|window, _| window.activate_window());
    surface.refresh().expect("actual global settings");
    (application, view, surface, directory)
}

pub(super) fn select_page(surface: &mut VisualTestContext, index: usize) {
    let nodes = surface.update(|window, _| test_support::snapshots(window));
    let node = nodes
        .iter()
        .find(|node| node.path().last() == Some(&format!("0-{index}").into()))
        .expect("official Settings Sidebar page");
    surface.simulate_click(node.bounds().center(), Default::default());
    surface.refresh().expect("selected official page");
}

pub(super) fn page_bounds(
    surface: &mut VisualTestContext,
    index: usize,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    let nodes = surface.update(|window, _| test_support::snapshots(window));
    nodes
        .iter()
        .find(|node| node.path().last() == Some(&format!("0-{index}").into()))
        .expect("official page")
        .bounds()
}

pub(super) fn control_bounds(
    surface: &mut VisualTestContext,
    id: &str,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    surface
        .update(|window, _| test_support::snapshots(window))
        .iter()
        .find(|node| node.path().last() == Some(&id.to_owned().into()))
        .expect("actual control")
        .bounds()
}

pub(super) fn focus_control(surface: &mut VisualTestContext, id: &str) {
    for _ in 0..60 {
        surface.update(|window, cx| {
            window.activate_window();
            window.focus_next(cx);
        });
        surface.refresh().expect("actual Tab frame");
        let focused = surface
            .update(|window, _| test_support::snapshots(window))
            .iter()
            .any(|node| {
                node.path().last() == Some(&id.to_owned().into()) && node.focused() == Some(true)
            });
        if focused {
            return;
        }
    }
    panic!("actual Tab cannot reach {id}");
}
