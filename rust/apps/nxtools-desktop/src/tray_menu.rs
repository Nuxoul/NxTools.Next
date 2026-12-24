//! Custom GPUI notification-area tray context menu covering all core NxTools features.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::Root;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    AnyWindowHandle, App, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    KeyDownEvent, MouseButton, Render, Subscription, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, div,
    prelude::*, px, size,
};
use nxtools_ipc::{PlatformBridge, PlatformNotification};
use nxtools_protocol::{
    ActivateWindowCommand, ClipboardPanelRequest, CursorMonitorSnapshot, ForegroundContext,
    PlatformCommand, PlatformEvent, QuickLaunchPanelRequest, SetWindowBoundsCommand,
    SetWindowShadowCommand, SetWindowTopmostCommand, SetWindowVisibilityCommand,
    TrayContextMenuRequest,
};
use tracing::{info, warn};
use uuid::Uuid;

use crate::clipboard::ClipboardApplication;
use crate::downloads::DownloadApplication;
use crate::icons::MaterialIcon;
use crate::network_settings::NetworkSettingsApplication;
use crate::quick_launch::QuickLaunchApplication;
use crate::theme::Theme;
use crate::ui::metrics::{RADIUS_CONTROL, RADIUS_FLOATING};
use crate::ui::typography::TEXT_WORKBENCH_BODY as TEXT_BODY;

const TRAY_MENU_LOGICAL_WIDTH: f32 = 256.0;
const TRAY_MENU_HEADER_HEIGHT: f32 = 34.0;
const TRAY_MENU_ROW_HEIGHT: f32 = 30.0;
const TRAY_MENU_SECTION_LABEL_HEIGHT: f32 = 20.0;
const TRAY_MENU_SEPARATOR_HEIGHT: f32 = 9.0;
const TRAY_MENU_OUTER_PADDING: f32 = 14.0;
// Windows taskbar / overflow flyout completion frequently emits a transient
// WA_INACTIVE right after WM_RBUTTONUP; guard against closing during that window.
const TRAY_MENU_ACTIVATION_GRACE: Duration = Duration::from_millis(300);
const TRAY_MENU_REACTIVATE_DELAY: Duration = Duration::from_millis(45);
const TRAY_MENU_PRESENT_TIMEOUT: Duration = Duration::from_secs(3);
const TRAY_MENU_OUTSIDE_POINTER_GRACE_MS: i64 = 150;

pub(crate) struct TrayMenuSession {
    correlation_id: Uuid,
    window: AnyWindowHandle,
    view: WeakEntity<TrayMenuWindow>,
    hwnd: i64,
    show_command_id: Option<Uuid>,
    activate_command_id: Option<Uuid>,
    opened_at: Instant,
    opened_at_unix_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrayMenuActionId {
    OpenMainWindow,
    SummonQuickLaunch,
    SummonClipboard,
    OpenNewDownload,
    PauseAllDownloads,
    ResumeAllDownloads,
    ToggleDownloadSpeedLimit,
    ToggleBlueLightFilter,
    ToggleMouseGestures,
    ToggleFloatingAssistant,
    OpenGlobalSettings,
    ExitApp,
}

#[derive(Debug, Clone)]
struct TrayMenuEntry {
    action: TrayMenuActionId,
    icon: MaterialIcon,
    label: &'static str,
    badge: Option<String>,
    badge_active: bool,
    enabled: bool,
    danger: bool,
}

#[derive(Debug, Clone)]
enum TrayMenuRow {
    Section(&'static str),
    Separator,
    Item(TrayMenuEntry),
}

#[derive(Clone)]
pub(crate) struct TrayMenuTargets {
    pub(crate) platform: Rc<PlatformBridge>,
    pub(crate) main_window_handle: i64,
    pub(crate) downloads: Entity<DownloadApplication>,
    pub(crate) global_settings: Entity<NetworkSettingsApplication>,
    pub(crate) quick_launch: Entity<QuickLaunchApplication>,
    pub(crate) clipboard: WeakEntity<ClipboardApplication>,
    pub(crate) request: TrayContextMenuRequest,
}

#[derive(Debug, Clone)]
pub(crate) struct TrayMenuSnapshot {
    pub(crate) active_downloads: usize,
    pub(crate) paused_downloads: usize,
    pub(crate) speed_limit_enabled: bool,
    pub(crate) speed_limit_label: Option<String>,
    pub(crate) quick_launch_enabled: bool,
    pub(crate) clipboard_enabled: bool,
    pub(crate) blue_light_available: bool,
    pub(crate) blue_light_enabled: bool,
    pub(crate) blue_light_kelvin: u16,
    pub(crate) mouse_gestures_available: bool,
    pub(crate) mouse_gestures_enabled: bool,
    pub(crate) floating_assistant_available: bool,
    pub(crate) floating_assistant_enabled: bool,
}

impl TrayMenuSnapshot {
    pub(crate) fn collect(targets: &TrayMenuTargets, cx: &App) -> Self {
        let dl_state = targets.downloads.read(cx).tray_download_menu_state();
        let quick_launch_enabled = targets.quick_launch.read(cx).feature_enabled();
        let clipboard_enabled = targets
            .clipboard
            .read_with(cx, |app, _| app.clipboard_settings().enabled)
            .unwrap_or(false);
        let (blue_light_available, blue_light_enabled, blue_light_kelvin) =
            crate::tools::blue_light_filter::current(cx)
                .map(|app| {
                    let s = app.read(cx).settings();
                    (true, s.enabled, s.night_kelvin)
                })
                .unwrap_or((false, false, 4200));
        let (mouse_gestures_available, mouse_gestures_enabled) =
            crate::tools::mouse_gestures::current(cx)
                .map(|app| (true, app.read(cx).settings().enabled))
                .unwrap_or((false, false));
        let (floating_assistant_available, floating_assistant_enabled) =
            crate::tools::floating_assistant::current(cx)
                .map(|app| (true, app.read(cx).settings().enabled))
                .unwrap_or((false, false));

        Self {
            active_downloads: dl_state.active_count as usize,
            paused_downloads: dl_state.paused_count as usize,
            speed_limit_enabled: dl_state.speed_limit_enabled,
            speed_limit_label: (!dl_state.speed_limit_label.trim().is_empty())
                .then_some(dl_state.speed_limit_label),
            quick_launch_enabled,
            clipboard_enabled,
            blue_light_available,
            blue_light_enabled,
            blue_light_kelvin,
            mouse_gestures_available,
            mouse_gestures_enabled,
            floating_assistant_available,
            floating_assistant_enabled,
        }
    }

    fn build_rows(&self) -> Vec<TrayMenuRow> {
        let mut rows = Vec::with_capacity(18);
        rows.push(TrayMenuRow::Item(TrayMenuEntry {
            action: TrayMenuActionId::OpenMainWindow,
            icon: MaterialIcon::Dashboard,
            label: "打开 NxTools 主窗口",
            badge: None,
            badge_active: false,
            enabled: true,
            danger: false,
        }));
        rows.push(TrayMenuRow::Item(TrayMenuEntry {
            action: TrayMenuActionId::SummonQuickLaunch,
            icon: MaterialIcon::Search,
            label: "快速启动搜索",
            badge: (!self.quick_launch_enabled).then(|| "未开启".into()),
            badge_active: false,
            enabled: self.quick_launch_enabled,
            danger: false,
        }));
        rows.push(TrayMenuRow::Item(TrayMenuEntry {
            action: TrayMenuActionId::SummonClipboard,
            icon: MaterialIcon::ContentPaste,
            label: "剪贴板历史",
            badge: (!self.clipboard_enabled).then(|| "未开启".into()),
            badge_active: false,
            enabled: self.clipboard_enabled,
            danger: false,
        }));
        rows.push(TrayMenuRow::Item(TrayMenuEntry {
            action: TrayMenuActionId::OpenNewDownload,
            icon: MaterialIcon::Download,
            label: "新建下载…",
            badge: None,
            badge_active: false,
            enabled: true,
            danger: false,
        }));

        rows.push(TrayMenuRow::Separator);
        rows.push(TrayMenuRow::Section("下载控制"));
        rows.push(TrayMenuRow::Item(TrayMenuEntry {
            action: TrayMenuActionId::PauseAllDownloads,
            icon: MaterialIcon::Cancel,
            label: "暂停全部下载",
            badge: (self.active_downloads > 0).then(|| self.active_downloads.to_string()),
            badge_active: self.active_downloads > 0,
            enabled: self.active_downloads > 0,
            danger: false,
        }));
        rows.push(TrayMenuRow::Item(TrayMenuEntry {
            action: TrayMenuActionId::ResumeAllDownloads,
            icon: MaterialIcon::ArrowUpward,
            label: "继续全部下载",
            badge: (self.paused_downloads > 0).then(|| self.paused_downloads.to_string()),
            badge_active: false,
            enabled: self.paused_downloads > 0,
            danger: false,
        }));
        let speed_badge = if self.speed_limit_enabled {
            Some(
                self.speed_limit_label
                    .clone()
                    .unwrap_or_else(|| "已开启".into()),
            )
        } else {
            Some("关闭".into())
        };
        rows.push(TrayMenuRow::Item(TrayMenuEntry {
            action: TrayMenuActionId::ToggleDownloadSpeedLimit,
            icon: MaterialIcon::ProgressActivity,
            label: "下载限速",
            badge: speed_badge,
            badge_active: self.speed_limit_enabled,
            enabled: true,
            danger: false,
        }));

        if self.blue_light_available
            || self.mouse_gestures_available
            || self.floating_assistant_available
        {
            rows.push(TrayMenuRow::Separator);
            rows.push(TrayMenuRow::Section("快捷工具"));
            if self.blue_light_available {
                rows.push(TrayMenuRow::Item(TrayMenuEntry {
                    action: TrayMenuActionId::ToggleBlueLightFilter,
                    icon: MaterialIcon::Star,
                    label: "护眼滤镜",
                    badge: Some(if self.blue_light_enabled {
                        format!("{}K", self.blue_light_kelvin)
                    } else {
                        "关闭".into()
                    }),
                    badge_active: self.blue_light_enabled,
                    enabled: true,
                    danger: false,
                }));
            }
            if self.mouse_gestures_available {
                rows.push(TrayMenuRow::Item(TrayMenuEntry {
                    action: TrayMenuActionId::ToggleMouseGestures,
                    icon: MaterialIcon::OpenInFull,
                    label: "鼠标手势",
                    badge: Some(if self.mouse_gestures_enabled {
                        "已开启".into()
                    } else {
                        "关闭".into()
                    }),
                    badge_active: self.mouse_gestures_enabled,
                    enabled: true,
                    danger: false,
                }));
            }
            if self.floating_assistant_available {
                rows.push(TrayMenuRow::Item(TrayMenuEntry {
                    action: TrayMenuActionId::ToggleFloatingAssistant,
                    icon: MaterialIcon::Keep,
                    label: "悬浮助手",
                    badge: Some(if self.floating_assistant_enabled {
                        "已开启".into()
                    } else {
                        "关闭".into()
                    }),
                    badge_active: self.floating_assistant_enabled,
                    enabled: true,
                    danger: false,
                }));
            }
        }

        rows.push(TrayMenuRow::Separator);
        rows.push(TrayMenuRow::Item(TrayMenuEntry {
            action: TrayMenuActionId::OpenGlobalSettings,
            icon: MaterialIcon::Settings,
            label: "全局设置…",
            badge: None,
            badge_active: false,
            enabled: true,
            danger: false,
        }));
        rows.push(TrayMenuRow::Item(TrayMenuEntry {
            action: TrayMenuActionId::ExitApp,
            icon: MaterialIcon::Close,
            label: "退出 NxTools",
            badge: None,
            badge_active: false,
            enabled: true,
            danger: true,
        }));
        rows
    }
}

fn logical_height_for_rows(rows: &[TrayMenuRow]) -> f32 {
    let body: f32 = rows
        .iter()
        .map(|row| match row {
            TrayMenuRow::Section(_) => TRAY_MENU_SECTION_LABEL_HEIGHT,
            TrayMenuRow::Separator => TRAY_MENU_SEPARATOR_HEIGHT,
            TrayMenuRow::Item(_) => TRAY_MENU_ROW_HEIGHT,
        })
        .sum();
    TRAY_MENU_OUTER_PADDING + TRAY_MENU_HEADER_HEIGHT + 6.0 + body
}

/// Computes physical screen bounds `(x, y, width, height)` for the GPUI tray popup,
/// preferring placement above the cursor and strictly clamping inside the monitor work area.
pub(crate) fn compute_tray_menu_physical_bounds(
    request: &TrayContextMenuRequest,
    logical_width: f32,
    logical_height: f32,
) -> (i32, i32, i32, i32) {
    let scale = (request.dpi.max(96) as f32) / 96.0;
    let width = (logical_width * scale).round() as i32;
    let height = (logical_height * scale).round() as i32;
    let margin = (8.0 * scale).round() as i32;
    let gap = (4.0 * scale).round() as i32;

    let min_x = request.work_area_left + margin;
    let max_x = (request.work_area_right - width - margin).max(min_x);
    let min_y = request.work_area_top + margin;
    let max_y = (request.work_area_bottom - height - margin).max(min_y);

    let preferred_x = if request.cursor_x + width <= request.work_area_right - margin {
        request.cursor_x
    } else {
        request.cursor_x - width
    };
    let preferred_y = if request.cursor_y - height - gap >= min_y {
        request.cursor_y - height - gap
    } else {
        request.cursor_y + gap
    };
    (
        preferred_x.clamp(min_x, max_x),
        preferred_y.clamp(min_y, max_y),
        width,
        height,
    )
}

type TrayMenuActionDispatcher = Rc<dyn Fn(TrayMenuActionId, Uuid, &mut App)>;

pub(crate) struct TrayMenuWindow {
    correlation_id: Uuid,
    hwnd: i64,
    opened_at: Instant,
    theme: Theme,
    platform: Rc<PlatformBridge>,
    on_action: TrayMenuActionDispatcher,
    snapshot: TrayMenuSnapshot,
    rows: Vec<TrayMenuRow>,
    highlighted_item_index: Option<usize>,
    focus_handle: FocusHandle,
    presented: bool,
    presented_at: Option<Instant>,
    seen_active: bool,
    reactivation_attempts: u8,
    closing: bool,
    _activation_subscription: Subscription,
}

impl TrayMenuWindow {
    #[allow(clippy::too_many_arguments)]
    fn new(
        correlation_id: Uuid,
        hwnd: i64,
        opened_at: Instant,
        platform: Rc<PlatformBridge>,
        on_action: TrayMenuActionDispatcher,
        snapshot: TrayMenuSnapshot,
        rows: Vec<TrayMenuRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let activation_subscription = cx.observe_window_activation(window, |this, window, cx| {
            this.handle_activation_change(window, cx);
        });
        let first_enabled = rows.iter().enumerate().find_map(|(idx, row)| match row {
            TrayMenuRow::Item(item) if item.enabled => Some(idx),
            _ => None,
        });
        focus_handle.focus(window, cx);
        Self {
            correlation_id,
            hwnd,
            opened_at,
            theme: Theme::active(cx),
            platform,
            on_action,
            snapshot,
            rows,
            highlighted_item_index: first_enabled,
            focus_handle,
            presented: false,
            presented_at: None,
            seen_active: false,
            reactivation_attempts: 0,
            closing: false,
            _activation_subscription: activation_subscription,
        }
    }

    fn handle_activation_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if window.is_window_active() {
            self.seen_active = true;
            self.focus_handle.focus(window, cx);
            return;
        }
        // Never dismiss before native bounds/visibility/activation finish staging.
        if !self.presented {
            return;
        }
        let within_grace = self
            .presented_at
            .is_some_and(|at| at.elapsed() < TRAY_MENU_ACTIVATION_GRACE);
        if within_grace {
            if self.reactivation_attempts == 0 {
                self.schedule_reactivation(cx);
            }
            return;
        }
        if self.seen_active {
            self.close_deferred("deactivated", window, cx);
        }
    }

    fn mark_presented(
        &mut self,
        native_activated: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing || self.presented {
            return;
        }
        self.presented = true;
        self.presented_at = Some(Instant::now());
        if window.is_window_active() {
            self.seen_active = true;
            self.focus_handle.focus(window, cx);
        } else if !native_activated && self.reactivation_attempts == 0 {
            self.schedule_reactivation(cx);
        }
        info!(
            event = "product.shell.tray_menu.ready",
            correlation_id = %self.correlation_id,
            native_activated,
            window_active = window.is_window_active(),
            elapsed_ms = self.opened_at.elapsed().as_millis(),
            "GPUI tray context menu presented"
        );
    }

    fn schedule_reactivation(&mut self, cx: &mut Context<Self>) {
        if self.closing || self.hwnd == 0 || self.reactivation_attempts >= 1 {
            return;
        }
        self.reactivation_attempts += 1;
        let platform = self.platform.clone();
        let hwnd = self.hwnd;
        let correlation_id = self.correlation_id;
        let elapsed_ms = self.opened_at.elapsed().as_millis();
        info!(
            event = "product.shell.tray_menu.reactivating",
            %correlation_id,
            window_handle = hwnd,
            elapsed_ms,
            "re-activating GPUI tray context menu after initial shell focus bounce"
        );
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(TRAY_MENU_REACTIVATE_DELAY)
                .await;
            let _ = this.update(cx, |this, _| {
                if this.closing {
                    return;
                }
                let _ = platform.send_command_correlated(
                    PlatformCommand::ActivateWindow(ActivateWindowCommand {
                        window_handle: hwnd,
                    }),
                    correlation_id,
                );
            });
        })
        .detach();
    }

    fn close_deferred(
        &mut self,
        reason: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing {
            return;
        }
        self.closing = true;
        info!(
            event = "product.shell.tray_menu.closed",
            correlation_id = %self.correlation_id,
            reason,
            elapsed_ms = self.opened_at.elapsed().as_millis(),
            "GPUI tray context menu closed"
        );
        window.defer(cx, |window, _| window.remove_window());
    }

    fn move_highlight(&mut self, forward: bool, cx: &mut Context<Self>) {
        let enabled_indices: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(idx, row)| match row {
                TrayMenuRow::Item(item) if item.enabled => Some(idx),
                _ => None,
            })
            .collect();
        if enabled_indices.is_empty() {
            return;
        }
        let next = match self
            .highlighted_item_index
            .and_then(|cur| enabled_indices.iter().position(|&idx| idx == cur))
        {
            Some(pos) if forward => enabled_indices[(pos + 1) % enabled_indices.len()],
            Some(pos) => enabled_indices[(pos + enabled_indices.len() - 1) % enabled_indices.len()],
            None => enabled_indices[0],
        };
        self.highlighted_item_index = Some(next);
        cx.notify();
    }

    fn invoke_action(
        &mut self,
        action: TrayMenuActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing {
            return;
        }
        let on_action = self.on_action.clone();
        let correlation_id = Uuid::new_v4();
        info!(
            event = "product.shell.tray_gpui_action",
            %correlation_id,
            ?action,
            "GPUI tray context menu item invoked"
        );
        self.close_deferred("action_invoked", window, cx);
        cx.defer(move |cx| {
            on_action(action, correlation_id, cx);
        });
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key.eq_ignore_ascii_case("escape") {
            self.close_deferred("escape", window, cx);
            cx.stop_propagation();
        } else if key.eq_ignore_ascii_case("down") {
            self.move_highlight(true, cx);
            cx.stop_propagation();
        } else if key.eq_ignore_ascii_case("up") {
            self.move_highlight(false, cx);
            cx.stop_propagation();
        } else if (key.eq_ignore_ascii_case("enter") || key.eq_ignore_ascii_case("space"))
            && let Some(idx) = self.highlighted_item_index
            && let Some(TrayMenuRow::Item(item)) = self.rows.get(idx)
            && item.enabled
        {
            let action = item.action;
            self.invoke_action(action, window, cx);
            cx.stop_propagation();
        }
    }
}

impl Focusable for TrayMenuWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TrayMenuWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme::observe_theme(window, cx);
        self.theme = Theme::active(cx);
        let theme = self.theme;
        let highlighted = self.highlighted_item_index;

        let header_badge = if self.snapshot.active_downloads > 0 {
            Tag::secondary()
                .xsmall()
                .child(format!("下载中 {}", self.snapshot.active_downloads))
        } else {
            Tag::secondary().xsmall().child("运行中")
        };

        let mut list_elements: Vec<gpui_kit::AnyElement> = Vec::with_capacity(self.rows.len());
        for (idx, row) in self.rows.iter().enumerate() {
            match row {
                TrayMenuRow::Separator => {
                    list_elements.push(
                        div()
                            .w_full()
                            .h(px(TRAY_MENU_SEPARATOR_HEIGHT))
                            .flex()
                            .items_center()
                            .px_2()
                            .child(div().w_full().h(px(1.0)).bg(theme.border_subtle))
                            .into_any_element(),
                    );
                }
                TrayMenuRow::Section(title) => {
                    list_elements.push(
                        div()
                            .w_full()
                            .h(px(TRAY_MENU_SECTION_LABEL_HEIGHT))
                            .px_2p5()
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(*title)
                            .into_any_element(),
                    );
                }
                TrayMenuRow::Item(item) => {
                    let action = item.action;
                    let enabled = item.enabled;
                    let danger = item.danger;
                    let is_highlighted = highlighted == Some(idx) && enabled;
                    let icon_color = if !enabled {
                        theme.text_muted
                    } else if danger {
                        theme.danger
                    } else if item.badge_active {
                        theme.success
                    } else {
                        theme.icon_muted
                    };
                    let text_color = if !enabled {
                        theme.text_muted
                    } else if danger {
                        theme.danger
                    } else {
                        theme.text
                    };
                    let badge = item.badge.clone();
                    let badge_active = item.badge_active;
                    list_elements.push(
                        div()
                            .id(("tray-menu-item", idx))
                            .debug_selector(move || format!("tray-menu-item-{action:?}"))
                            .w_full()
                            .h(px(TRAY_MENU_ROW_HEIGHT))
                            .px_2p5()
                            .rounded(px(RADIUS_CONTROL))
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(is_highlighted, |row| row.bg(theme.surface_hover))
                            .when(enabled, |row| {
                                row.cursor_pointer()
                                    .hover(|style| style.bg(theme.surface_hover))
                                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                                        if this.highlighted_item_index != Some(idx) {
                                            this.highlighted_item_index = Some(idx);
                                            cx.notify();
                                        }
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            this.invoke_action(action, window, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                            })
                            .child(Icon::new(item.icon).size(px(15.0)).text_color(icon_color))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(TEXT_BODY))
                                    .text_color(text_color)
                                    .child(item.label),
                            )
                            .when_some(badge, |row, badge_text| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(if badge_active {
                                            theme.accent_soft
                                        } else {
                                            theme.surface
                                        })
                                        .text_size(px(11.0))
                                        .font_weight(if badge_active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if badge_active {
                                            theme.success
                                        } else {
                                            theme.text_muted
                                        })
                                        .child(badge_text),
                                )
                            })
                            .into_any_element(),
                    );
                }
            }
        }

        div()
            .id("nxtools-tray-menu-root")
            .debug_selector(|| "nxtools-tray-menu-root".into())
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .p(px(6.0))
            .rounded(px(RADIUS_FLOATING + 2.0))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "nxtools-tray-menu-header".into())
                    .w_full()
                    .h(px(TRAY_MENU_HEADER_HEIGHT))
                    .px_2p5()
                    .mb(px(4.0))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div().flex().items_center().gap_2().child(
                            div()
                                .text_size(px(TEXT_BODY))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child("NxTools"),
                        ),
                    )
                    .child(header_badge),
            )
            .children(list_elements)
    }
}

fn dispatch_tray_menu_action(
    action: TrayMenuActionId,
    targets: &TrayMenuTargets,
    correlation_id: Uuid,
    cx: &mut App,
) {
    match action {
        TrayMenuActionId::OpenMainWindow => {
            if targets.main_window_handle != 0 {
                if targets
                    .platform
                    .send_command_correlated(
                        PlatformCommand::SetWindowVisibility(SetWindowVisibilityCommand {
                            window_handle: targets.main_window_handle,
                            visible: true,
                        }),
                        correlation_id,
                    )
                    .is_ok()
                {
                    crate::main_window::notify_main_window_visibility(true, cx);
                }
                let _ = targets.platform.send_command_correlated(
                    PlatformCommand::ActivateWindow(ActivateWindowCommand {
                        window_handle: targets.main_window_handle,
                    }),
                    correlation_id,
                );
            }
        }
        TrayMenuActionId::SummonQuickLaunch => {
            let req = targets.request;
            let monitor = CursorMonitorSnapshot {
                display_id: 0,
                work_left: req.work_area_left,
                work_top: req.work_area_top,
                work_width: (req.work_area_right - req.work_area_left).max(1) as u32,
                work_height: (req.work_area_bottom - req.work_area_top).max(1) as u32,
                dpi: req.dpi.max(96),
            };
            let panel_request = QuickLaunchPanelRequest {
                target: ForegroundContext {
                    window_handle: 0,
                    focus_window_handle: 0,
                    process_id: 0,
                    process_name: String::new(),
                    window_title: String::new(),
                },
                directory_navigation_context: None,
                cursor_x: req.cursor_x,
                cursor_y: req.cursor_y,
                cursor_display_index: 0,
                cursor_monitor_dpi: req.dpi.max(96),
                cursor_monitor: Some(monitor),
                requested_at_unix_ms: chrono::Utc::now().timestamp_millis(),
                correlation_id: Some(correlation_id),
            };
            targets.quick_launch.update(cx, |app, cx| {
                app.summon_panel_from_tray(panel_request, cx);
            });
        }
        TrayMenuActionId::SummonClipboard => {
            let req = targets.request;
            let monitor = CursorMonitorSnapshot {
                display_id: 0,
                work_left: req.work_area_left,
                work_top: req.work_area_top,
                work_width: (req.work_area_right - req.work_area_left).max(1) as u32,
                work_height: (req.work_area_bottom - req.work_area_top).max(1) as u32,
                dpi: req.dpi.max(96),
            };
            let panel_request = ClipboardPanelRequest {
                target: ForegroundContext {
                    window_handle: 0,
                    focus_window_handle: 0,
                    process_id: 0,
                    process_name: String::new(),
                    window_title: String::new(),
                },
                cursor_x: req.cursor_x,
                cursor_y: req.cursor_y,
                cursor_display_index: 0,
                cursor_monitor_dpi: req.dpi.max(96),
                cursor_monitor: Some(monitor),
                requested_at_unix_ms: chrono::Utc::now().timestamp_millis(),
                event_sequence: 0,
            };
            let _ = targets.clipboard.update(cx, |app, cx| {
                app.summon_panel_from_tray(panel_request, cx);
            });
        }
        TrayMenuActionId::OpenNewDownload => {
            targets.downloads.update(cx, |app, cx| {
                app.open_new_download_window(cx);
            });
        }
        TrayMenuActionId::PauseAllDownloads => {
            targets.downloads.update(cx, |app, cx| {
                app.pause_all_downloads_from_tray(correlation_id, cx);
            });
        }
        TrayMenuActionId::ResumeAllDownloads => {
            targets.downloads.update(cx, |app, cx| {
                app.resume_all_downloads_from_tray(correlation_id, cx);
            });
        }
        TrayMenuActionId::ToggleDownloadSpeedLimit => {
            targets.downloads.update(cx, |app, cx| {
                app.toggle_speed_limit_from_tray(correlation_id, cx);
            });
        }
        TrayMenuActionId::ToggleBlueLightFilter => {
            if let Some(app) = crate::tools::blue_light_filter::current(cx) {
                let next_enabled = !app.read(cx).settings().enabled;
                app.update(cx, |app, cx| app.set_enabled(next_enabled, cx));
            }
        }
        TrayMenuActionId::ToggleMouseGestures => {
            if let Some(app) = crate::tools::mouse_gestures::current(cx) {
                let next_enabled = !app.read(cx).settings().enabled;
                app.update(cx, |app, cx| app.set_enabled(next_enabled, cx));
            }
        }
        TrayMenuActionId::ToggleFloatingAssistant => {
            if let Some(app) = crate::tools::floating_assistant::current(cx) {
                let mut next = app.read(cx).settings().clone();
                next.enabled = !next.enabled;
                app.update(cx, |app, cx| app.change_settings(next, cx));
            }
        }
        TrayMenuActionId::OpenGlobalSettings => {
            targets.global_settings.update(cx, |app, cx| {
                app.open_window(cx);
            });
        }
        TrayMenuActionId::ExitApp => {
            cx.quit();
        }
    }
}

fn close_session(session_slot: &mut Option<TrayMenuSession>, reason: &'static str, cx: &mut App) {
    let Some(session) = session_slot.take() else {
        return;
    };
    let window = session.window;
    let view = session.view;
    let correlation_id = session.correlation_id;
    let opened_at = session.opened_at;
    cx.defer(move |cx| {
        let mut closed_via_view = false;
        let _ = window.update(cx, |_, window, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| {
                    view.close_deferred(reason, window, cx);
                });
                closed_via_view = true;
            } else {
                window.remove_window();
            }
        });
        if !closed_via_view {
            info!(
                event = "product.shell.tray_menu.closed",
                %correlation_id,
                reason,
                elapsed_ms = opened_at.elapsed().as_millis(),
                "GPUI tray context menu window closed"
            );
        }
    });
}

pub(crate) fn handle_platform_notification(
    session_slot: &mut Option<TrayMenuSession>,
    notification: &PlatformNotification,
    cx: &mut App,
) -> bool {
    let Some(session) = session_slot.as_mut() else {
        return false;
    };
    match notification {
        PlatformNotification::Disconnected { .. } => {
            close_session(session_slot, "platform_disconnected", cx);
            false
        }
        PlatformNotification::Event(PlatformEvent::GlobalPointerPressed(press)) => {
            // The window owns this state: activation results and the present timeout both set it.
            let presented = session
                .view
                .upgrade()
                .is_some_and(|view| view.read(cx).presented);
            if presented
                && session.hwnd != 0
                && press.window_handle != session.hwnd
                && press.root_window_handle != session.hwnd
                && (press.sampled_at_unix_ms == 0
                    || press.sampled_at_unix_ms
                        > session.opened_at_unix_ms + TRAY_MENU_OUTSIDE_POINTER_GRACE_MS)
            {
                close_session(session_slot, "outside_pointer", cx);
            }
            false
        }
        PlatformNotification::CommandResult {
            correlation_id,
            result,
        } => {
            if session.show_command_id == Some(*correlation_id) {
                session.show_command_id = None;
                if !result.success {
                    warn!(
                        event = "product.shell.tray_menu.failed",
                        correlation_id = %session.correlation_id,
                        stage = "show",
                        native_error_code = result.native_error_code,
                        elapsed_ms = session.opened_at.elapsed().as_millis(),
                        "Windows did not show the GPUI tray context menu window"
                    );
                    close_session(session_slot, "show_failed", cx);
                }
                return true;
            }
            if session.activate_command_id == Some(*correlation_id) {
                session.activate_command_id = None;
                let window = session.window;
                let view = session.view.clone();
                let activated = result.success;
                if !activated {
                    warn!(
                        event = "product.shell.tray_menu.activate_unconfirmed",
                        correlation_id = %session.correlation_id,
                        native_error_code = result.native_error_code,
                        elapsed_ms = session.opened_at.elapsed().as_millis(),
                        "Windows did not confirm initial activation for GPUI tray menu; keeping visible with retry"
                    );
                }
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| {
                        if let Some(view) = view.upgrade() {
                            view.update(cx, |view, cx| view.mark_presented(activated, window, cx));
                        }
                    });
                });
                return true;
            }
            false
        }
        _ => false,
    }
}

pub(crate) fn open_tray_context_menu(
    previous_session: &mut Option<TrayMenuSession>,
    targets: TrayMenuTargets,
    cx: &mut App,
) {
    if let Some(existing) = previous_session.take() {
        let _ = existing.window.update(cx, |_, window, cx| {
            if let Some(view) = existing.view.upgrade() {
                view.update(cx, |view, _| view.closing = true);
            }
            window.remove_window();
        });
    }
    let snapshot = TrayMenuSnapshot::collect(&targets, cx);
    let rows = snapshot.build_rows();
    let logical_height = logical_height_for_rows(&rows);
    let (x, y, width, height) = compute_tray_menu_physical_bounds(
        &targets.request,
        TRAY_MENU_LOGICAL_WIDTH,
        logical_height,
    );
    let platform = targets.platform.clone();
    let correlation_id = targets.request.correlation_id;
    let opened_at = Instant::now();
    let opened_at_unix_ms = chrono::Utc::now().timestamp_millis();
    info!(
        event = "product.shell.tray_menu.opened",
        %correlation_id,
        cursor_x = targets.request.cursor_x,
        cursor_y = targets.request.cursor_y,
        x,
        y,
        width,
        height,
        dpi = targets.request.dpi,
        "opening GPUI tray context menu hidden for native placement"
    );
    let logical_size = size(px(TRAY_MENU_LOGICAL_WIDTH), px(logical_height));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(
            gpui_kit::point(px(0.0), px(0.0)),
            logical_size,
        ))),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_decorations: Some(WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let mut created_view: Option<WeakEntity<TrayMenuWindow>> = None;
    let mut resolved_hwnd: i64 = 0;
    let mut show_command_id: Option<Uuid> = None;
    let mut activate_command_id: Option<Uuid> = None;
    let mut failed_enqueue = false;
    match cx.open_window(options, |window, cx| {
        window.set_window_title("NxTools 托盘菜单");
        let hwnd = crate::ui::native_window_handle(window).or({
            #[cfg(test)]
            {
                Some(-3)
            }
            #[cfg(not(test))]
            {
                None
            }
        });
        if let Some(hwnd) = hwnd {
            resolved_hwnd = hwnd;
            let _ = platform.send_command_correlated(
                PlatformCommand::SetWindowShadow(SetWindowShadowCommand {
                    window_handle: hwnd,
                    enabled: false,
                }),
                correlation_id,
            );
            let _ = platform.send_command_correlated(
                PlatformCommand::SetWindowBounds(SetWindowBoundsCommand {
                    window_handle: hwnd,
                    x,
                    y,
                    width,
                    height,
                }),
                correlation_id,
            );
            let _ = platform.send_command_correlated(
                PlatformCommand::SetWindowTopmost(SetWindowTopmostCommand {
                    window_handle: hwnd,
                    enabled: true,
                }),
                correlation_id,
            );
            match platform.send_command_correlated(
                PlatformCommand::SetWindowVisibility(SetWindowVisibilityCommand {
                    window_handle: hwnd,
                    visible: true,
                }),
                correlation_id,
            ) {
                Ok(id) => show_command_id = Some(id),
                Err(_) => failed_enqueue = true,
            }
            if !failed_enqueue {
                match platform.send_command_correlated(
                    PlatformCommand::ActivateWindow(ActivateWindowCommand {
                        window_handle: hwnd,
                    }),
                    correlation_id,
                ) {
                    Ok(id) => activate_command_id = Some(id),
                    Err(_) => failed_enqueue = true,
                }
            }
        }
        let view = cx.new(|cx| {
            let platform_for_view = platform.clone();
            let on_action: TrayMenuActionDispatcher = Rc::new(move |action, correlation_id, cx| {
                dispatch_tray_menu_action(action, &targets, correlation_id, cx);
            });
            TrayMenuWindow::new(
                correlation_id,
                resolved_hwnd,
                opened_at,
                platform_for_view,
                on_action,
                snapshot,
                rows,
                window,
                cx,
            )
        });
        created_view = Some(view.downgrade());
        cx.new(|cx| Root::new(view, window, cx).bg(gpui_kit::transparent_black()))
    }) {
        Ok(handle) => {
            let window_handle: AnyWindowHandle = handle.into();
            if failed_enqueue {
                warn!(
                    event = "product.shell.tray_menu.failed",
                    %correlation_id,
                    stage = "enqueue",
                    elapsed_ms = opened_at.elapsed().as_millis(),
                    "failed to enqueue show/activate commands for GPUI tray menu"
                );
                let _ = window_handle.update(cx, |_, window, _| window.remove_window());
                return;
            }
            let Some(view) = created_view else {
                let _ = window_handle.update(cx, |_, window, _| window.remove_window());
                return;
            };
            if activate_command_id.is_none() {
                let view_for_present = view.clone();
                cx.defer(move |cx| {
                    let _ = window_handle.update(cx, |_, window, cx| {
                        if let Some(view) = view_for_present.upgrade() {
                            view.update(cx, |view, cx| view.mark_presented(true, window, cx));
                        }
                    });
                });
            } else {
                let view_for_timeout = view.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(TRAY_MENU_PRESENT_TIMEOUT)
                        .await;
                    cx.update(|cx| {
                        let _ = window_handle.update(cx, |_, window, cx| {
                            if let Some(view) = view_for_timeout.upgrade() {
                                view.update(cx, |view, cx| {
                                    if !view.presented && !view.closing {
                                        view.mark_presented(false, window, cx);
                                    }
                                });
                            }
                        });
                    });
                })
                .detach();
            }
            *previous_session = Some(TrayMenuSession {
                correlation_id,
                window: window_handle,
                view,
                hwnd: resolved_hwnd,
                show_command_id,
                activate_command_id,
                opened_at,
                opened_at_unix_ms,
            });
        }
        Err(error) => {
            warn!(
                event = "product.shell.tray_menu_open_failed",
                %correlation_id,
                error = %error,
                "failed to open GPUI tray context menu window"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p1_tray_menu_bounds_and_full_app_rows_clamp_inside_work_area() {
        let req = TrayContextMenuRequest {
            correlation_id: Uuid::new_v4(),
            cursor_x: 1900,
            cursor_y: 1060,
            work_area_left: 0,
            work_area_top: 0,
            work_area_right: 1920,
            work_area_bottom: 1040,
            dpi: 144, // 150% DPI
        };
        let (x, y, w, h) = compute_tray_menu_physical_bounds(&req, 256.0, 380.0);
        assert!(x >= req.work_area_left && x + w <= req.work_area_right);
        assert!(y >= req.work_area_top && y + h <= req.work_area_bottom);

        let snapshot = TrayMenuSnapshot {
            active_downloads: 2,
            paused_downloads: 1,
            speed_limit_enabled: true,
            speed_limit_label: Some("2.0 MB/s".into()),
            quick_launch_enabled: true,
            clipboard_enabled: true,
            blue_light_available: true,
            blue_light_enabled: true,
            blue_light_kelvin: 4200,
            mouse_gestures_available: true,
            mouse_gestures_enabled: false,
            floating_assistant_available: true,
            floating_assistant_enabled: true,
        };
        let rows = snapshot.build_rows();
        let actions: Vec<TrayMenuActionId> = rows
            .iter()
            .filter_map(|row| match row {
                TrayMenuRow::Item(item) => Some(item.action),
                _ => None,
            })
            .collect();
        assert!(actions.contains(&TrayMenuActionId::OpenMainWindow));
        assert!(actions.contains(&TrayMenuActionId::SummonQuickLaunch));
        assert!(actions.contains(&TrayMenuActionId::SummonClipboard));
        assert!(actions.contains(&TrayMenuActionId::OpenNewDownload));
        assert!(actions.contains(&TrayMenuActionId::PauseAllDownloads));
        assert!(actions.contains(&TrayMenuActionId::ToggleBlueLightFilter));
        assert!(actions.contains(&TrayMenuActionId::ToggleMouseGestures));
        assert!(actions.contains(&TrayMenuActionId::ToggleFloatingAssistant));
        assert!(actions.contains(&TrayMenuActionId::OpenGlobalSettings));
        assert!(actions.contains(&TrayMenuActionId::ExitApp));
    }

    #[gpui_kit::test]
    fn tray_menu_ignores_pre_present_deactivation_recovers_initial_bounce_and_closes_after_grace(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        cx.executor().allow_parking();
        let (bridge, endpoint) = nxtools_ipc::platform_bridge(16);
        endpoint.set_connected_for_contract_test(true);
        let platform = Rc::new(bridge);
        let snapshot = TrayMenuSnapshot {
            active_downloads: 1,
            paused_downloads: 0,
            speed_limit_enabled: false,
            speed_limit_label: None,
            quick_launch_enabled: true,
            clipboard_enabled: true,
            blue_light_available: false,
            blue_light_enabled: false,
            blue_light_kelvin: 4200,
            mouse_gestures_available: false,
            mouse_gestures_enabled: false,
            floating_assistant_available: false,
            floating_assistant_enabled: false,
        };
        let rows = snapshot.build_rows();
        let platform_for_view = platform.clone();
        let (view, surface) = cx.add_window_view(move |window, cx| {
            TrayMenuWindow::new(
                Uuid::new_v4(),
                777,
                Instant::now(),
                platform_for_view,
                Rc::new(|_, _, _| {}),
                snapshot,
                rows,
                window,
                cx,
            )
        });

        // 1. Deactivation before native show/activate confirmation must NOT dismiss the menu.
        surface.update(|window, _| window.activate_window());
        surface.run_until_parked();
        surface.deactivate_window();
        surface.run_until_parked();
        assert!(
            !view.read_with(surface, |v, _| v.closing),
            "pre-presentation activation bounce must not close the tray menu"
        );
        assert!(endpoint.try_receive_command_for_contract_test().is_err());

        // 2. After presentation completes, an immediate shell focus bounce within grace
        //    schedules a single ActivateWindow retry instead of dismissing.
        surface.update(|window, cx| {
            view.update(cx, |view, cx| view.mark_presented(true, window, cx));
        });
        surface.update(|window, _| window.activate_window());
        surface.run_until_parked();
        surface.deactivate_window();
        surface.run_until_parked();
        assert!(
            !view.read_with(surface, |v, _| v.closing),
            "bounce within post-presentation grace must keep the menu open"
        );
        assert_eq!(view.read_with(surface, |v, _| v.reactivation_attempts), 1);
        surface
            .executor()
            .advance_clock(TRAY_MENU_REACTIVATE_DELAY + Duration::from_millis(10));
        surface.run_until_parked();
        let retry = endpoint
            .try_receive_command_for_contract_test()
            .expect("one ActivateWindow reactivation command");
        assert!(matches!(
            retry.message,
            nxtools_protocol::Message::PlatformCommand(PlatformCommand::ActivateWindow(cmd))
                if cmd.window_handle == 777
        ));

        // 3. After grace elapses and the window has been active, genuine deactivation closes it.
        surface.update(|_, cx| {
            view.update(cx, |view, _| {
                view.presented_at =
                    Some(Instant::now() - TRAY_MENU_ACTIVATION_GRACE - Duration::from_millis(10));
            });
        });
        surface.update(|window, _| window.activate_window());
        surface.run_until_parked();
        surface.deactivate_window();
        surface.run_until_parked();
        assert!(
            view.read_with(surface, |v, _| v.closing),
            "genuine deactivation after grace must close the tray menu"
        );
    }

    #[gpui_kit::test]
    fn tray_menu_session_handles_show_failure_activation_and_outside_pointer(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        let (bridge, endpoint) = nxtools_ipc::platform_bridge(16);
        endpoint.set_connected_for_contract_test(true);
        let platform = Rc::new(bridge);
        let snapshot = TrayMenuSnapshot {
            active_downloads: 0,
            paused_downloads: 0,
            speed_limit_enabled: false,
            speed_limit_label: None,
            quick_launch_enabled: true,
            clipboard_enabled: true,
            blue_light_available: false,
            blue_light_enabled: false,
            blue_light_kelvin: 4200,
            mouse_gestures_available: false,
            mouse_gestures_enabled: false,
            floating_assistant_available: false,
            floating_assistant_enabled: false,
        };
        let rows = snapshot.build_rows();
        let show_id = Uuid::new_v4();
        let activate_id = Uuid::new_v4();
        let (view, surface) = cx.add_window_view(move |window, cx| {
            TrayMenuWindow::new(
                Uuid::new_v4(),
                888,
                Instant::now(),
                platform,
                Rc::new(|_, _, _| {}),
                snapshot,
                rows,
                window,
                cx,
            )
        });
        let window_handle = surface.window_handle();
        let mut session = Some(TrayMenuSession {
            correlation_id: Uuid::new_v4(),
            window: window_handle,
            view: view.downgrade(),
            hwnd: 888,
            show_command_id: Some(show_id),
            activate_command_id: Some(activate_id),
            opened_at: Instant::now(),
            opened_at_unix_ms: 1_000,
        });

        // Show confirmation leaves session open until activation confirms presentation.
        assert!(surface.update(|_, cx| {
            handle_platform_notification(
                &mut session,
                &PlatformNotification::CommandResult {
                    correlation_id: show_id,
                    result: nxtools_protocol::PlatformCommandResult {
                        success: true,
                        error: None,
                        native_error_code: None,
                        data: None,
                    },
                },
                cx,
            )
        }));
        assert!(session.is_some());
        assert!(!view.read_with(surface, |v, _| v.presented));

        // Activation confirmation marks the tray menu presented.
        assert!(surface.update(|_, cx| {
            handle_platform_notification(
                &mut session,
                &PlatformNotification::CommandResult {
                    correlation_id: activate_id,
                    result: nxtools_protocol::PlatformCommandResult {
                        success: true,
                        error: None,
                        native_error_code: None,
                        data: None,
                    },
                },
                cx,
            )
        }));
        surface.run_until_parked();
        assert!(session.is_some());
        assert!(view.read_with(surface, |v, _| v.presented && !v.closing));

        // Pointer inside the tray menu HWND does NOT close it.
        surface.update(|_, cx| {
            handle_platform_notification(
                &mut session,
                &PlatformNotification::Event(PlatformEvent::GlobalPointerPressed(
                    nxtools_protocol::PointerPressContext {
                        window_handle: 888,
                        root_window_handle: 888,
                        process_id: std::process::id(),
                        sampled_at_unix_ms: 2_000,
                        event_sequence: 1,
                    },
                )),
                cx,
            );
        });
        surface.run_until_parked();
        assert!(session.is_some());
        assert!(!view.read_with(surface, |v, _| v.closing));

        // Pointer outside the tray menu HWND after grace closes it cleanly.
        surface.update(|_, cx| {
            handle_platform_notification(
                &mut session,
                &PlatformNotification::Event(PlatformEvent::GlobalPointerPressed(
                    nxtools_protocol::PointerPressContext {
                        window_handle: 999,
                        root_window_handle: 999,
                        process_id: 42,
                        sampled_at_unix_ms: 2_000,
                        event_sequence: 2,
                    },
                )),
                cx,
            );
        });
        surface.run_until_parked();
        assert!(session.is_none());
        assert!(view.read_with(surface, |v, _| v.closing));
    }
}
