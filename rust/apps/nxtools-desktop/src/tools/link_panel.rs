//! 链接识别 floating panel: capture identifies targets; rows open them and
//! a separate Copy link/path action writes the clipboard. The owning window
//! closes before either action is deferred to the clipboard application.

use crate::clipboard::ClipboardApplication;
use crate::theme::Theme;
use crate::tools::link_detector::DetectedLinkKind;
use crate::ui::metrics::{RADIUS_FLOATING, SPACING_4};
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyWindowHandle, Context, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, px,
};
use tracing::info;

pub(crate) type DetectedLinkRow = crate::tools::link_detector::DetectedLink;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkPanelRoute {
    Copy,
    Browser,
    OpenShell {
        action: nxtools_protocol::ShellOpenAction,
    },
}

pub(crate) fn link_panel_route(kind: DetectedLinkKind) -> LinkPanelRoute {
    match kind {
        DetectedLinkKind::Web => LinkPanelRoute::Browser,
        DetectedLinkKind::LocalFile => LinkPanelRoute::OpenShell {
            action: nxtools_protocol::ShellOpenAction::SelectInExplorer,
        },
        DetectedLinkKind::LocalDirectory => LinkPanelRoute::OpenShell {
            action: nxtools_protocol::ShellOpenAction::Open,
        },
    }
}
pub(crate) fn link_panel_shell_command(
    route: LinkPanelRoute,
    target: &str,
    target_kind: DetectedLinkKind,
) -> Option<nxtools_protocol::PlatformCommand> {
    let (target, action) = match (route, target_kind) {
        (LinkPanelRoute::Copy, _) => return None,
        (LinkPanelRoute::Browser, DetectedLinkKind::Web) => (
            if target.contains("://") {
                target.to_owned()
            } else {
                format!("https://{target}")
            },
            nxtools_protocol::ShellOpenAction::Open,
        ),
        (
            LinkPanelRoute::OpenShell { action },
            DetectedLinkKind::LocalFile | DetectedLinkKind::LocalDirectory,
        ) => (target.to_owned(), action),
        _ => return None,
    };
    Some(nxtools_protocol::PlatformCommand::OpenShellTarget(
        nxtools_protocol::OpenShellTargetCommand { target, action },
    ))
}

fn kind_is_download_target(kind: DetectedLinkKind, target: &str) -> bool {
    kind == DetectedLinkKind::Web
        && crate::downloads::DownloadApplication::admits_link_download(target)
}

pub(crate) const LINK_PANEL_WIDTH: f32 = 420.0;
/// Rendered row height (`.h(px(28.0))` on each link row below).
const LINK_PANEL_ROW_HEIGHT: f32 = 28.0;
/// Rendered expander height (`.h(px(24.0))` on the expander row below).
const LINK_PANEL_EXPANDER_HEIGHT: f32 = 24.0;
/// Released StatusBar text and vertical padding require a 29px rail.
const LINK_PANEL_FOOTER_HEIGHT: f32 = 29.0;
/// Footer's `.mt(px(2.0))`.
const LINK_PANEL_FOOTER_MARGIN_TOP: f32 = 2.0;
/// Container's `.py(px(4.0))` top and bottom.
const LINK_PANEL_VERTICAL_PADDING: f32 = 8.0;

/// Natural client height: visible rows, optional expander, count footer,
/// vertical padding and the one-pixel top/bottom borders.
pub(crate) fn link_panel_height(total_rows: usize, expanded: bool) -> f32 {
    let visible_rows = if expanded || total_rows <= 1 {
        total_rows
    } else {
        1
    };
    let expander = if total_rows > 1 && !expanded {
        LINK_PANEL_EXPANDER_HEIGHT
    } else {
        0.0
    };
    2.0 + LINK_PANEL_VERTICAL_PADDING
        + visible_rows as f32 * LINK_PANEL_ROW_HEIGHT
        + expander
        + LINK_PANEL_FOOTER_MARGIN_TOP
        + LINK_PANEL_FOOTER_HEIGHT
}

#[derive(Default)]
pub(crate) struct LinkPanelSession {
    pub(crate) window: Option<AnyWindowHandle>,
    pub(crate) native_window_handle: i64,
    pub(crate) monitor: Option<nxtools_protocol::CursorMonitorSnapshot>,
    #[cfg(test)]
    pub(crate) test_native_window_handle: Option<i64>,
    pub(crate) generation: u64,
    pub(crate) last_fingerprint: Option<(bool, String)>,
    pub(crate) last_fingerprint_at_unix_ms: i64,
    /// Text the panel itself just put on the clipboard; captures carrying
    /// this value are the panel's own echo and must not reopen it.
    pub(crate) last_panel_copied: Option<(String, i64)>,
}

pub(crate) struct LinkPanelAutoHide {
    hovered: bool,
    _task: gpui_kit::Task<()>,
}

fn panel_hovered(window: &Window) -> bool {
    let position = window.mouse_position();
    let owns_pointer = window.is_window_hovered();
    // TestWindow has no native hover callback and resets its pointer to (0, 0) on resize.
    #[cfg(test)]
    let owns_pointer = owns_pointer || position != Default::default();
    owns_pointer && window.is_visible() && window.visual_viewport_bounds().contains(&position)
}

pub(crate) struct LinkPanelView {
    pub(crate) links: Vec<DetectedLinkRow>,
    pub(crate) application: WeakEntity<ClipboardApplication>,
    pub(crate) expanded: bool,
    pub(crate) auto_hide_ms: u64,
    pub(crate) window_handle: Option<AnyWindowHandle>,
    pub(crate) auto_hide_task: Option<LinkPanelAutoHide>,
}

impl LinkPanelView {
    /// Restages the reused panel window with a fresh capture's links and
    /// re-arms the window-scoped auto-hide.
    pub(crate) fn swap_links(
        &mut self,
        links: Vec<DetectedLinkRow>,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.links = links;
        self.expanded = false;
        self.arm_auto_hide(window_handle, cx);
    }

    pub(crate) fn arm_auto_hide(&mut self, window_handle: AnyWindowHandle, cx: &mut Context<Self>) {
        self.schedule_auto_hide(window_handle, false, cx);
    }

    fn sync_auto_hide(&mut self, window: &Window, cx: &mut Context<Self>) {
        let hovered = panel_hovered(window);
        if self
            .auto_hide_task
            .as_ref()
            .is_some_and(|clock| clock.hovered != hovered)
        {
            self.schedule_auto_hide(window.window_handle(), hovered, cx);
        }
    }

    fn schedule_auto_hide(
        &mut self,
        window_handle: AnyWindowHandle,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        // Replacing the task cancels the previous capture or hover interval.
        let delay = if hovered {
            std::time::Duration::from_secs(1)
        } else {
            std::time::Duration::from_millis(self.auto_hide_ms)
        };
        let task = cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(delay).await;
            let _ = window_handle.update(cx, |_, window, cx| {
                if window.is_window_hovered() {
                    // A missed native leave can stale both the hover bit and the last
                    // mouse event. Resample client coordinates through GPUI, not IPC.
                    window.bounds_changed(cx);
                }
                let still_inside = panel_hovered(window);
                if !hovered && !still_inside {
                    window.remove_window();
                } else {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.schedule_auto_hide(window_handle, still_inside, cx);
                    });
                }
            });
        });
        self.auto_hide_task = Some(LinkPanelAutoHide {
            hovered,
            _task: task,
        });
    }
}

impl Render for LinkPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme::observe_theme(window, cx);
        let theme = Theme::active(cx);
        let application = self.application.clone();
        let visible_count = if self.expanded || self.links.len() <= 1 {
            self.links.len()
        } else {
            1
        };
        let needs_expander = self.links.len() > 1 && !self.expanded;
        // Windows can refresh hover ownership without sending a final mouse move.
        self.sync_auto_hide(window, cx);
        let mut container = div()
            .id("link-panel-root")
            .debug_selector(|| "link-panel".into())
            .size_full()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(RADIUS_FLOATING))
            .overflow_hidden()
            .flex()
            .flex_col()
            .py(px(SPACING_4))
            .on_hover(cx.listener(|this, _: &bool, window, cx| {
                this.sync_auto_hide(window, cx);
            }));
        let mut rows = div().w_full().flex().flex_col();
        for (index, link) in self.links.iter().enumerate().take(visible_count) {
            let application = application.clone();
            let copy_application = application.clone();
            let download_application = application.clone();
            let explicit_download_value = link.copy_value.clone();
            let download_enabled = kind_is_download_target(link.kind, &link.copy_value);
            let explicit_copy_value = link.copy_value.clone();
            let copy_value = link.copy_value.clone();
            let kind = link.kind;
            let tooltip_value = link.copy_value.clone();
            let route = link_panel_route(kind);
            let panel_window = window.window_handle();
            let focus = window
                .use_keyed_state(("link-panel-focus", index), cx, |_, cx| {
                    cx.focus_handle().tab_stop(true)
                })
                .read(cx)
                .clone();
            rows = rows.child(
                ListItem::new(("link-panel-row", index))
                    .accessibility_label(format!("链接 {}", index + 1))
                    .track_focus(&focus)
                    .focus_visible(move |style| style.bg(theme.element_selected))
                    .on_key_down(move |event, window, cx| {
                        if focus.is_focused(window)
                            && event.keystroke.key == "tab"
                            && !event.keystroke.modifiers.control
                            && !event.keystroke.modifiers.alt
                            && !event.keystroke.modifiers.platform
                        {
                            if event.keystroke.modifiers.shift {
                                window.focus_prev(cx);
                            } else {
                                window.focus_next(cx);
                            }
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    })
                    .debug_selector(move || format!("link-panel-row-{index}"))
                    .h(px(LINK_PANEL_ROW_HEIGHT))
                    .flex_none()
                    .min_w_0()
                    .mx(px(SPACING_4))
                    .tooltip(move |window, cx| Tooltip::new(tooltip_value.clone()).build(window, cx))
                    .child(
                        div()
                            .w_full()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .debug_selector(move || {
                                                format!("link-panel-icon-{index}")
                                            })
                                            .size(px(16.0))
                                            .flex_none()
                                            .child(
                                                Icon::new(match kind {
                                                    DetectedLinkKind::Web => {
                                                        crate::icons::MaterialIcon::Language
                                                    }
                                                    DetectedLinkKind::LocalFile
                                                    | DetectedLinkKind::LocalDirectory => {
                                                        crate::icons::MaterialIcon::Folder
                                                    }
                                                })
                                                .size(px(16.0))
                                                .text_color(theme.text_secondary),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .debug_selector(move || {
                                                format!("link-panel-name-{index}")
                                            })
                                            .min_w_0()
                                            .flex_1()
                                            .child(Label::new(link.display.clone()).truncate()),
                                    )
                                    .child(
                                        Button::new(("link-panel-copy", index))
                                            .debug_selector(move || format!("link-panel-copy-{index}"))
                                            .xsmall()
                                            .ghost()
                                            .flex_none()
                                            .label(if kind == DetectedLinkKind::Web { "复制链接" } else { "复制路径" })
                                            .accessibility_label(if kind == DetectedLinkKind::Web { "复制链接" } else { "复制路径" })
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                let value = explicit_copy_value.clone();
                                                let application = copy_application.clone();
                                                let correlation_id = uuid::Uuid::new_v4();
                                                let started_at = std::time::Instant::now();
                                                info!(event = "tools.link_panel.copy_started", %correlation_id,
                                                    target_kind = kind.label(), value_length = value.len(),
                                                    "explicit link panel copy accepted");
                                                window.remove_window();
                                                cx.defer(move |cx| {
                                                    let current = application.upgrade().is_none_or(|application| {
                                                        application.update(cx, |application, _| {
                                                            if application.forget_link_panel_if_current(panel_window) {
                                                                application.note_panel_copied(value.clone());
                                                                true
                                                            } else {
                                                                false
                                                            }
                                                        })
                                                    });
                                                    if current {
                                                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(value));
                                                        info!(event = "tools.link_panel.copy_completed", %correlation_id,
                                                            elapsed_ms = started_at.elapsed().as_millis() as u64,
                                                            "explicit link panel copy completed");
                                                    } else {
                                                        info!(event = "tools.link_panel.copy_cancelled", %correlation_id,
                                                            reason = "panel_replaced",
                                                            elapsed_ms = started_at.elapsed().as_millis() as u64,
                                                            "explicit link panel copy cancelled");
                                                    }
                                                });
                                            }),
                                    )
                                    .when(download_enabled, |row| row.child(
                                        Button::new(("link-panel-download", index))
                                            .debug_selector(move || format!("link-panel-download-{index}"))
                                            .xsmall()
                                            .ghost()
                                            .flex_none()
                                            .label("使用 NxTools 下载")
                                            .accessibility_label("使用 NxTools 下载")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                let value = explicit_download_value.clone();
                                                let application = download_application.clone();
                                                let correlation_id = uuid::Uuid::new_v4();
                                                let started_at = std::time::Instant::now();
                                                info!(event = "tools.link_panel.download_started", %correlation_id,
                                                    "explicit link download intake accepted");
                                                window.remove_window();
                                                cx.defer(move |cx| {
                                                    let downloads = application.upgrade().and_then(|application| {
                                                        application.update(cx, |application, _| {
                                                            application.take_link_panel_download_owner(panel_window)
                                                        })
                                                    }).and_then(|owner| owner.upgrade());
                                                    if let Some(downloads) = downloads {
                                                        downloads.update(cx, |downloads, cx| {
                                                            downloads.open_link_download(value, correlation_id, started_at, cx);
                                                        });
                                                    } else {
                                                        info!(event = "tools.link_panel.download_finished", %correlation_id,
                                                            outcome = "source_or_owner_retired",
                                                            elapsed_ms = started_at.elapsed().as_millis() as u64,
                                                            "explicit link download intake retired");
                                                    }
                                                });
                                            })
                                    )),
                            ),
                    )
                    .on_click(move |_event, window, cx| {
                        let copy_value = copy_value.clone();
                        let value_length = copy_value.len();
                        info!(
                            event = "tools.link_panel.row_clicked",
                            target_kind = kind.label(),
                            value_length,
                            "link panel row clicked"
                        );
                        window.remove_window();
                        let application = application.clone();
                        cx.defer(move |cx| {
                            if let Some(application) = application.upgrade() {
                                application.update(cx, |application, cx| {
                                    if application.forget_link_panel_if_current(panel_window) {
                                        application.dispatch_link_panel_route(
                                            route, &copy_value, kind, value_length, cx,
                                        );
                                    }
                                });
                            }
                        });
                    }),
            );
        }
        container = container.child(
            div()
                .debug_selector(|| "link-panel-list".into())
                .flex_1()
                .min_h_0()
                .child(rows.overflow_y_scrollbar().id("link-panel-scroll")),
        );
        if needs_expander {
            container = container.child(
                Button::new("link-panel-expander")
                    .ghost()
                    .debug_selector(|| "link-panel-expander".into())
                    .small()
                    .flex_none()
                    .mx(px(SPACING_4))
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        this.expanded = true;
                        let source = this.window_handle.unwrap_or_else(|| window.window_handle());
                        let total_rows = this.links.len();
                        let application = this.application.clone();
                        cx.defer(move |cx| {
                            if let Some(application) = application.upgrade() {
                                application.update(cx, |application, cx| {
                                    application
                                        .request_link_panel_expansion(source, total_rows, cx);
                                });
                            }
                        });
                        cx.notify();
                    }))
                    .label(format!(
                        "展开其余 {} 个链接",
                        self.links.len() - visible_count
                    )),
            );
        }
        let can_collapse = self.expanded && self.links.len() > 1;
        container = container.child(
            div()
                .debug_selector(|| "link-panel-footer".into())
                .h(px(LINK_PANEL_FOOTER_HEIGHT))
                .flex_none()
                .mt(px(LINK_PANEL_FOOTER_MARGIN_TOP))
                .mx(px(SPACING_4))
                .child(
                    StatusBar::new()
                        .h_full()
                        .flex_none()
                        .left(Label::new(format!("{} 个链接", self.links.len())))
                        .when(can_collapse, |bar| {
                            bar.right(
                                Button::new("link-panel-collapse")
                                    .debug_selector(|| "link-panel-collapse".into())
                                    .ghost()
                                    .xsmall()
                                    .label("收起")
                                    .accessibility_label("收起链接列表")
                                    .on_click(cx.listener(move |this, _event, window, cx| {
                                        this.expanded = false;
                                        let source = this
                                            .window_handle
                                            .unwrap_or_else(|| window.window_handle());
                                        let total_rows = this.links.len();
                                        let application = this.application.clone();
                                        cx.defer(move |cx| {
                                            if let Some(application) = application.upgrade() {
                                                application.update(cx, |application, cx| {
                                                    application.request_link_panel_collapse(
                                                        source, total_rows, cx,
                                                    );
                                                });
                                            }
                                        });
                                        cx.notify();
                                    })),
                            )
                        }),
                ),
        );
        let _ = application;
        container
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_height_matches_the_rendered_chrome_exactly() {
        // Two borders + py(4)+py(4) + one 28px row + footer(2px margin + 29px).
        assert_eq!(link_panel_height(1, false), 69.0);
        // Collapsed multi-link: one row plus the 24px expander.
        assert_eq!(link_panel_height(3, false), 93.0);
        // Expanded: every row, no expander slot.
        assert_eq!(link_panel_height(3, true), 125.0);
    }

    #[test]
    fn collapsed_height_never_depends_on_hidden_rows_and_expanding_grows() {
        for rows in 2..=12 {
            let collapsed = link_panel_height(rows, false);
            let expanded = link_panel_height(rows, true);
            assert_eq!(
                collapsed,
                link_panel_height(2, false),
                "a collapsed {rows}-link panel must reserve no space for its hidden rows"
            );
            assert!(
                expanded > collapsed,
                "expanding {rows} links must grow the window past the collapsed height"
            );
        }
    }
    #[test]
    fn local_files_and_directories_use_shell_routes() {
        assert_eq!(
            link_panel_route(DetectedLinkKind::LocalFile),
            LinkPanelRoute::OpenShell {
                action: nxtools_protocol::ShellOpenAction::SelectInExplorer,
            }
        );
        assert_eq!(
            link_panel_route(DetectedLinkKind::LocalDirectory),
            LinkPanelRoute::OpenShell {
                action: nxtools_protocol::ShellOpenAction::Open,
            }
        );

        let file_target = r"C:\Users\Administrator\Throne.exe";
        assert_eq!(
            link_panel_shell_command(
                link_panel_route(DetectedLinkKind::LocalFile),
                file_target,
                DetectedLinkKind::LocalFile,
            ),
            Some(nxtools_protocol::PlatformCommand::OpenShellTarget(
                nxtools_protocol::OpenShellTargetCommand {
                    target: file_target.to_owned(),
                    action: nxtools_protocol::ShellOpenAction::SelectInExplorer,
                }
            )),
            "an existing .exe path is passed unchanged to Explorer selection"
        );
        let directory_target = r"C:\Users\Administrator\Downloads";
        assert_eq!(
            link_panel_shell_command(
                link_panel_route(DetectedLinkKind::LocalDirectory),
                directory_target,
                DetectedLinkKind::LocalDirectory,
            ),
            Some(nxtools_protocol::PlatformCommand::OpenShellTarget(
                nxtools_protocol::OpenShellTargetCommand {
                    target: directory_target.to_owned(),
                    action: nxtools_protocol::ShellOpenAction::Open,
                }
            ))
        );
        assert!(
            link_panel_shell_command(
                link_panel_route(DetectedLinkKind::LocalFile),
                "https://example.test/app.exe",
                DetectedLinkKind::Web,
            )
            .is_none()
        );
        assert!(!file_target.starts_with("https://"));
    }

    #[test]
    fn web_targets_use_browser_route_without_a_runtime_gate() {
        assert_eq!(
            link_panel_route(DetectedLinkKind::Web),
            LinkPanelRoute::Browser
        );
        assert_eq!(
            link_panel_shell_command(
                LinkPanelRoute::Browser,
                "example.invalid",
                DetectedLinkKind::Web
            ),
            Some(nxtools_protocol::PlatformCommand::OpenShellTarget(
                nxtools_protocol::OpenShellTargetCommand {
                    target: "https://example.invalid".into(),
                    action: nxtools_protocol::ShellOpenAction::Open,
                }
            ))
        );
        assert!(
            link_panel_shell_command(
                LinkPanelRoute::Browser,
                r"C:\synthetic",
                DetectedLinkKind::LocalFile
            )
            .is_none()
        );
    }

    fn timed_panel(
        cx: &mut gpui_kit::TestAppContext,
    ) -> (
        gpui_kit::Entity<LinkPanelView>,
        &mut gpui_kit::VisualTestContext,
    ) {
        use gpui_kit::{AppContext as _, size};
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        cx.executor().allow_parking();

        let (root_view, window) = cx.add_window_view(|window, cx| {
            let handle = window.window_handle();
            let view = cx.new(|cx| {
                let mut view = LinkPanelView {
                    links: vec![
                        DetectedLinkRow {
                            display: "https://example.com/1".into(),
                            copy_value: "https://example.com/1".into(),
                            kind: DetectedLinkKind::Web,
                        },
                        DetectedLinkRow {
                            display: "https://example.com/2".into(),
                            copy_value: "https://example.com/2".into(),
                            kind: DetectedLinkKind::Web,
                        },
                    ],
                    application: gpui_kit::WeakEntity::new_invalid(),
                    expanded: false,
                    auto_hide_ms: 200,
                    window_handle: Some(handle),
                    auto_hide_task: None,
                };
                view.arm_auto_hide(handle, cx);
                view
            });
            gpui_kit::base::Root::new(view, window, cx)
        });
        let panel_view = window.read(|cx| {
            root_view
                .read(cx)
                .view()
                .clone()
                .downcast::<LinkPanelView>()
                .expect("link panel view")
        });
        window.simulate_resize(size(px(LINK_PANEL_WIDTH), px(link_panel_height(2, false))));
        window.refresh().expect("collapsed panel rendered");
        (panel_view, window)
    }

    #[gpui_kit::test]
    fn expanded_hover_pauses_and_leave_restarts_full_dwell_without_collapse(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{Modifiers, point, size};
        use std::time::Duration;
        let windows_before = cx.windows().len();
        let (panel, window) = timed_panel(cx);
        let executor = window.executor();
        let inside = window.debug_bounds("link-panel").expect("panel").center();
        window.simulate_mouse_move(inside, None, Modifiers::default());
        window.run_until_parked();
        executor.advance_clock(Duration::from_millis(500));
        window.run_until_parked();
        assert_eq!(window.windows().len(), windows_before + 1);

        let expander = window
            .debug_bounds("link-panel-expander")
            .expect("expander bounds");
        window.simulate_click(expander.center(), Modifiers::default());
        window.simulate_resize(size(px(LINK_PANEL_WIDTH), px(link_panel_height(2, true))));
        window.refresh().expect("expanded panel rendered");
        window.simulate_mouse_move(inside, None, Modifiers::default());
        window.run_until_parked();
        for _ in 0..3 {
            executor.advance_clock(Duration::from_secs(1));
            window.run_until_parked();
        }
        assert_eq!(window.windows().len(), windows_before + 1);
        assert!(window.read(|cx| panel.read(cx).expanded));
        window.simulate_mouse_move(
            point(px(LINK_PANEL_WIDTH + 40.0), px(400.0)),
            None,
            Modifiers::default(),
        );
        window.run_until_parked();
        executor.advance_clock(Duration::from_millis(120));
        window.run_until_parked();
        assert_eq!(
            window.read(|cx| cx.windows().len()),
            windows_before + 1,
            "restarted timer must not fire before full dwell elapses"
        );

        executor.advance_clock(Duration::from_millis(120));
        window.run_until_parked();
        assert_eq!(
            cx.windows().len(),
            windows_before,
            "leaving the expanded panel closes it without a collapse click"
        );
    }

    #[gpui_kit::test]
    fn collapse_keeps_hover_pause_until_leave(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Modifiers, point, size};
        use std::time::Duration;
        let windows_before = cx.windows().len();
        let (panel, window) = timed_panel(cx);
        let expand = window
            .debug_bounds("link-panel-expander")
            .expect("expand button")
            .center();
        window.simulate_click(expand, Modifiers::default());
        window.simulate_resize(size(px(LINK_PANEL_WIDTH), px(link_panel_height(2, true))));
        window.refresh().expect("expanded panel rendered");
        let collapse = window
            .debug_bounds("link-panel-collapse")
            .expect("collapse button")
            .center();
        window.simulate_click(collapse, Modifiers::default());
        window.simulate_mouse_move(expand, None, Modifiers::default());
        window.run_until_parked();
        assert!(window.read(|cx| !panel.read(cx).expanded));
        window.executor().advance_clock(Duration::from_millis(300));
        window.run_until_parked();
        assert_eq!(window.windows().len(), windows_before + 1);
        window.simulate_mouse_move(point(px(-50.0), px(10.0)), None, Modifiers::default());
        window.run_until_parked();
        window.executor().advance_clock(Duration::from_millis(250));
        window.run_until_parked();
        assert_eq!(cx.windows().len(), windows_before);
    }

    #[gpui_kit::test]
    fn missed_leave_does_not_pin_a_hidden_hovered_panel(cx: &mut gpui_kit::TestAppContext) {
        use std::time::Duration;
        let windows_before = cx.windows().len();
        let (_, window) = timed_panel(cx);
        let inside = window.debug_bounds("link-panel").expect("panel").center();
        window.simulate_mouse_move(inside, None, gpui_kit::Modifiers::default());
        window.executor().advance_clock(Duration::from_millis(300));
        window.run_until_parked();
        assert_eq!(window.windows().len(), windows_before + 1);
        window.simulate_visibility_change(gpui_kit::WindowVisibility::Hidden);
        window.run_until_parked();
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        window.executor().advance_clock(Duration::from_millis(250));
        window.run_until_parked();
        assert_eq!(cx.windows().len(), windows_before);
    }

    #[gpui_kit::test]
    fn restaging_after_hover_without_mouse_move_uses_new_dwell(cx: &mut gpui_kit::TestAppContext) {
        use std::time::Duration;
        let windows_before = cx.windows().len();
        let (panel, window) = timed_panel(cx);
        let inside = window.debug_bounds("link-panel").expect("panel").center();
        window.simulate_mouse_move(inside, None, gpui_kit::Modifiers::default());
        window.executor().advance_clock(Duration::from_millis(300));
        window.run_until_parked();
        assert_eq!(window.windows().len(), windows_before + 1);
        // A native restage samples new client coordinates without a MouseMove.
        window.simulate_resize(gpui_kit::size(
            px(LINK_PANEL_WIDTH),
            px(link_panel_height(1, false)),
        ));
        window.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                panel.auto_hide_ms = 400;
                let links = vec![panel.links[1].clone()];
                panel.swap_links(links, window.window_handle(), cx);
                cx.notify();
            });
        });
        window.refresh().expect("restaged without a mouse exit");
        window.run_until_parked();
        window.executor().advance_clock(Duration::from_millis(300));
        window.run_until_parked();
        assert_eq!(window.windows().len(), windows_before + 1);
        window.executor().advance_clock(Duration::from_millis(150));
        window.run_until_parked();
        assert_eq!(cx.windows().len(), windows_before);
    }
}
