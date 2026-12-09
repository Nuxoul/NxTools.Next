//! Application state owner for mouse gestures: settings persistence, per-app profiles,
//! native hook configuration, single-fire release dispatch, full-screen live trail overlay
//! and exclusion/scene window picker.

use std::{path::PathBuf, rc::Rc, time::Instant};

use gpui_kit::{AnyWindowHandle, Context, Subscription, WeakEntity};
use nxtools_core::{
    AppConfig, AppGestureProfile, GestureAction, GestureBuiltinAction, GestureTriggerButton,
    GestureWindowOperation, MouseGesturesSettings, default_mouse_gesture_bindings,
    normalize_excluded_process,
};
use nxtools_ipc::{PlatformBridge, PlatformNotification};
use nxtools_protocol::mouse_gestures::{
    MouseGestureCommand, MouseGestureConfigureCommand, MouseGestureEvent,
    MouseGestureExecuteCommand, MouseGestureNativeAction, MouseGesturePhase,
    MouseGestureTriggerButton, MouseGestureWindowOp,
};
use nxtools_protocol::process_window_pick::{
    ProcessWindowPickChanged, ProcessWindowPickCommand, WindowPickState,
};
use nxtools_protocol::{
    ClipboardPanelRequest, ForegroundContext, OpenShellTargetCommand, PlatformCommand,
    PlatformEvent, QuickLaunchPanelRequest, ShellOpenAction,
};
use uuid::Uuid;

use crate::clipboard::ClipboardApplication;
use crate::network_settings::window_picker_overlay::WindowPickerOverlay;
use crate::quick_launch::QuickLaunchApplication;

use super::hud::{
    FALLBACK_OVERLAY_HEIGHT, FALLBACK_OVERLAY_WIDTH, HudContent, HudPlacement, HudSurface,
};

const MAX_ACTIVE_TRAIL_POINTS: usize = 512;

struct PendingScenePick {
    session_id: Uuid,
    overlay: WindowPickerOverlay,
    show_command: Option<Uuid>,
    default_disabled: bool,
}

pub(crate) struct MouseGesturesApplication {
    platform: Rc<PlatformBridge>,
    settings: MouseGesturesSettings,
    config_path: PathBuf,
    paused: bool,
    recording: bool,
    saving: Option<Uuid>,
    last_edit: Option<(Uuid, bool)>,
    last_picked_app: Option<String>,
    error: Option<String>,
    hook_warning: Option<String>,
    active_session: Option<Uuid>,
    active_trail: Vec<(i32, i32)>,
    last_committed_session: Option<Uuid>,
    hud: Option<HudSurface>,
    hud_opening: bool,
    hud_generation: u64,
    pending_hud: Option<(Uuid, HudContent, HudPlacement)>,
    _quit_subscription: Option<Subscription>,
    clipboard: WeakEntity<ClipboardApplication>,
    quick_launch: WeakEntity<QuickLaunchApplication>,
    pending_pick: Option<PendingScenePick>,
}

impl MouseGesturesApplication {
    pub(crate) fn new(
        platform: Rc<PlatformBridge>,
        config: AppConfig,
        config_path: PathBuf,
        clipboard: WeakEntity<ClipboardApplication>,
        quick_launch: WeakEntity<QuickLaunchApplication>,
    ) -> Self {
        Self {
            platform,
            settings: config.mouse_gestures,
            config_path,
            paused: false,
            recording: false,
            saving: None,
            last_edit: None,
            last_picked_app: None,
            error: None,
            hook_warning: None,
            active_session: None,
            active_trail: Vec::new(),
            last_committed_session: None,
            hud: None,
            hud_opening: false,
            hud_generation: 0,
            pending_hud: None,
            _quit_subscription: None,
            clipboard,
            quick_launch,
            pending_pick: None,
        }
    }

    pub(crate) fn settings(&self) -> &MouseGesturesSettings {
        &self.settings
    }

    pub(crate) fn paused(&self) -> bool {
        self.paused
    }

    pub(crate) fn busy(&self) -> bool {
        self.saving.is_some()
    }

    pub(crate) fn picking_window(&self) -> bool {
        self.pending_pick.is_some()
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn hook_warning(&self) -> Option<&str> {
        self.hook_warning.as_deref()
    }

    pub(crate) fn last_edit(&self) -> Option<(Uuid, bool)> {
        self.last_edit
    }

    pub(crate) fn last_picked_app(&self) -> Option<&str> {
        self.last_picked_app.as_deref()
    }

    pub(crate) fn take_last_picked_app(&mut self) -> Option<String> {
        self.last_picked_app.take()
    }

    pub(crate) fn start(&mut self, cx: &mut Context<Self>) {
        if self._quit_subscription.is_none() {
            self._quit_subscription = Some(cx.on_app_quit(|owner, cx| {
                owner.destroy_hud(cx);
                async {}
            }));
        }
        self.sync_native_configuration(cx);
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.enabled == enabled {
            return;
        }
        let mut next = self.settings.clone();
        next.enabled = enabled;
        if !enabled {
            self.paused = false;
            self.active_session = None;
            self.active_trail.clear();
            self.destroy_hud(cx);
        }
        self.save_settings(next, Uuid::new_v4(), cx);
    }

    pub(crate) fn toggle_paused(&mut self, cx: &mut Context<Self>) {
        if !self.settings.enabled {
            return;
        }
        self.paused = !self.paused;
        if self.paused {
            self.active_session = None;
            self.active_trail.clear();
            self.hide_hud(cx);
        }
        self.sync_native_configuration(cx);
        cx.notify();
    }

    pub(crate) fn set_recording(&mut self, recording: bool, cx: &mut Context<Self>) {
        if self.recording == recording {
            return;
        }
        self.recording = recording;
        self.sync_native_configuration(cx);
        cx.notify();
    }

    pub(crate) fn reset_default_bindings(&mut self, cx: &mut Context<Self>) {
        let mut next = self.settings.clone();
        next.bindings = default_mouse_gesture_bindings();
        self.save_settings(next, Uuid::new_v4(), cx);
    }

    pub(crate) fn add_app_profile(
        &mut self,
        raw: &str,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let normalized = normalize_excluded_process(raw)?;
        if self
            .settings
            .app_profiles
            .iter()
            .any(|item| item.process_name == normalized)
        {
            return Err(format!("应用 {normalized}.exe 已在场景列表中。"));
        }
        let mut next = self.settings.clone();
        next.app_profiles.push(AppGestureProfile {
            process_name: normalized.clone(),
            disabled,
            bindings: Vec::new(),
        });
        if disabled && !next.excluded_processes.contains(&normalized) {
            next.excluded_processes.push(normalized.clone());
        }
        self.save_settings(next, Uuid::new_v4(), cx);
        Ok(normalized)
    }

    pub(crate) fn remove_app_profile(&mut self, process: &str, cx: &mut Context<Self>) {
        let mut next = self.settings.clone();
        next.app_profiles
            .retain(|item| item.process_name != process);
        next.excluded_processes.retain(|item| item != process);
        self.save_settings(next, Uuid::new_v4(), cx);
    }

    pub(crate) fn save_settings(
        &mut self,
        mut desired: MouseGesturesSettings,
        correlation: Uuid,
        cx: &mut Context<Self>,
    ) {
        desired.normalize();
        if let Err(message) = desired.validate() {
            self.last_edit = Some((correlation, false));
            self.error = Some(message);
            cx.notify();
            return;
        }
        if self.saving.is_some() {
            self.last_edit = Some((correlation, false));
            self.fail("请等待当前鼠标手势配置保存完成。", cx);
            return;
        }
        let config_path = self.config_path.clone();
        self.saving = Some(correlation);
        self.error = None;
        self.last_edit = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(
                    async move { AppConfig::update_mouse_gestures_settings(&config_path, desired) },
                )
                .await;
            let _ = this.update(cx, |owner, cx| {
                if owner.saving != Some(correlation) {
                    return;
                }
                owner.saving = None;
                match result {
                    Ok(config) => {
                        owner.settings = config.mouse_gestures;
                        owner.error = None;
                        if !owner.settings.enabled {
                            owner.paused = false;
                            owner.active_session = None;
                            owner.active_trail.clear();
                            owner.destroy_hud(cx);
                        }
                        owner.sync_native_configuration(cx);
                        owner.last_edit = Some((correlation, true));
                    }
                    Err(_) => {
                        owner.last_edit = Some((correlation, false));
                        owner.fail("鼠标手势配置保存失败，请检查配置文件后重试。", cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn start_scene_window_pick(
        &mut self,
        source_window: AnyWindowHandle,
        source_hwnd: i64,
        default_disabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.pending_pick.is_some() {
            self.cancel_exclusion_window_pick("cancelled", cx);
            return;
        }
        if !self.platform.is_connected() || source_hwnd == 0 {
            self.fail("Windows 平台未连接，请先手动输入进程名。", cx);
            return;
        }
        let _ = source_window;
        let owner = cx.entity().downgrade();
        cx.defer(move |cx| {
            let overlay = match WindowPickerOverlay::open(cx) {
                Ok(overlay) if overlay.native_window_handle != 0 => overlay,
                _ => {
                    let _ = owner.update(cx, |owner, cx| {
                        owner.fail("无法创建窗口拾取遮罩，请手动输入进程名。", cx);
                    });
                    return;
                }
            };
            let _ = owner.update(cx, |owner, cx| {
                if owner.pending_pick.is_some() {
                    let _ = overlay
                        .window
                        .update(cx, |_, window, _| window.remove_window());
                    return;
                }
                let session_id = Uuid::new_v4();
                let overlay_hwnd = overlay.native_window_handle;
                let command = PlatformCommand::ProcessWindowPick(ProcessWindowPickCommand::Start {
                    session_id,
                    source_window_handle: source_hwnd,
                    overlay_window_handle: overlay_hwnd,
                });
                if owner
                    .platform
                    .send_command_with_id_correlated(command, session_id, session_id)
                    .is_ok()
                {
                    owner.pending_pick = Some(PendingScenePick {
                        session_id,
                        overlay,
                        show_command: None,
                        default_disabled,
                    });
                    owner.error = None;
                    cx.notify();
                } else {
                    let _ = overlay
                        .window
                        .update(cx, |_, window, _| window.remove_window());
                    owner.fail("无法启动窗口拾取，请稍后重试。", cx);
                }
            });
        });
    }

    pub(crate) fn cancel_exclusion_window_pick(&mut self, _reason: &str, cx: &mut Context<Self>) {
        let Some(pick) = self.pending_pick.take() else {
            return;
        };
        let _ = self
            .platform
            .send_command(PlatformCommand::ProcessWindowPick(
                ProcessWindowPickCommand::Cancel {
                    session_id: pick.session_id,
                },
            ));
        let window = pick.overlay.window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        });
        cx.notify();
    }

    pub(crate) fn handle(&mut self, notification: PlatformNotification, cx: &mut Context<Self>) {
        match notification {
            PlatformNotification::Connected => {
                self.hook_warning = None;
                self.sync_native_configuration(cx);
                cx.notify();
            }
            PlatformNotification::Disconnected { .. } => {
                self.active_session = None;
                self.active_trail.clear();
                self.destroy_hud(cx);
                if let Some(pick) = self.pending_pick.take() {
                    let window = pick.overlay.window;
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, window, _| window.remove_window());
                    });
                }
                cx.notify();
            }
            PlatformNotification::Event(PlatformEvent::MouseGesture(event)) => {
                self.handle_gesture_event(event, cx);
            }
            PlatformNotification::Event(PlatformEvent::ProcessWindowPickChanged(event)) => {
                self.handle_window_pick_event(event, cx);
            }
            _ => {}
        }
    }

    fn sync_native_configuration(&self, _cx: &mut Context<Self>) {
        if !self.platform.is_connected() {
            return;
        }
        let trigger_button = match self.settings.trigger_button {
            GestureTriggerButton::Right => MouseGestureTriggerButton::Right,
            GestureTriggerButton::Middle => MouseGestureTriggerButton::Middle,
            GestureTriggerButton::X1 => MouseGestureTriggerButton::X1,
            GestureTriggerButton::X2 => MouseGestureTriggerButton::X2,
        };
        let command = MouseGestureConfigureCommand {
            enabled: self.settings.enabled,
            paused: self.paused,
            trigger_button,
            track_trail: self.settings.show_track || self.settings.has_any_custom_stroke_binding(),
            threshold_dip: self.settings.threshold_dip,
            segment_dip: self.settings.segment_dip,
            suppress_in_fullscreen: self.settings.suppress_in_fullscreen,
            excluded_processes: self.settings.effective_excluded_processes(),
            recording: self.recording,
        };
        let correlation = Uuid::new_v4();
        let _ = self.platform.send_command_with_id_correlated(
            PlatformCommand::MouseGestures(MouseGestureCommand::Configure(command)),
            correlation,
            correlation,
        );
    }

    fn handle_gesture_event(&mut self, event: MouseGestureEvent, cx: &mut Context<Self>) {
        match event.phase {
            MouseGesturePhase::Started | MouseGesturePhase::Trail | MouseGesturePhase::Updated => {
                if !self.settings.enabled {
                    self.active_trail.clear();
                    self.destroy_hud(cx);
                    return;
                }
                if self.paused {
                    self.active_trail.clear();
                    self.hide_hud(cx);
                    return;
                }
                if event.phase == MouseGesturePhase::Started
                    || self.active_session != Some(event.session_id)
                {
                    self.active_session = Some(event.session_id);
                    self.active_trail.clear();
                }
                if !event.points.is_empty() {
                    for pt in &event.points {
                        if self.active_trail.len() < MAX_ACTIVE_TRAIL_POINTS {
                            self.active_trail.push((pt.x, pt.y));
                        }
                    }
                } else if self.active_trail.len() < MAX_ACTIVE_TRAIL_POINTS {
                    self.active_trail.push((event.cursor_x, event.cursor_y));
                }

                if self.settings.show_track || self.settings.show_hint {
                    let matched_binding = self.settings.resolve_binding_for_stroke(
                        &event.pattern,
                        &self.active_trail,
                        &event.target_process_name,
                    );
                    let action_label = matched_binding.map(|binding| binding.name.clone());
                    let display_pattern = if matched_binding.is_some_and(|b| b.is_custom_stroke()) {
                        String::new()
                    } else {
                        event.pattern.clone()
                    };
                    let candidates = self.settings.prefix_candidates_for_process(
                        &event.pattern,
                        &event.target_process_name,
                        4,
                    );
                    let (origin_x, origin_y, width_px, height_px) = event
                        .cursor_monitor
                        .filter(|m| m.work_width > 0 && m.work_height > 0)
                        .map(|m| {
                            (
                                m.work_left,
                                m.work_top,
                                m.work_width as i32,
                                m.work_height as i32,
                            )
                        })
                        .unwrap_or((0, 0, FALLBACK_OVERLAY_WIDTH, FALLBACK_OVERLAY_HEIGHT));
                    let content = HudContent {
                        pattern: display_pattern,
                        action_label,
                        candidates,
                        show_track: self.settings.show_track,
                        stroke_width: f32::from(self.settings.stroke_width),
                        valid_stroke_color: self.settings.valid_stroke_color.clone(),
                        invalid_stroke_color: self.settings.invalid_stroke_color.clone(),
                        show_hint: self.settings.show_hint,
                        fixed_hint_position: self.settings.fixed_hint_position,
                        monitor_origin_x: origin_x,
                        monitor_origin_y: origin_y,
                        monitor_width_px: width_px,
                        monitor_height_px: height_px,
                        dpi: event.cursor_monitor_dpi.max(96),
                        cursor_x: event.cursor_x,
                        cursor_y: event.cursor_y,
                        trail: self.active_trail.clone(),
                    };
                    self.present_hud(
                        content,
                        HudPlacement {
                            monitor: event.cursor_monitor,
                        },
                        cx,
                    );
                }
            }
            MouseGesturePhase::Cancelled => {
                if self.active_session == Some(event.session_id) || event.session_id.is_nil() {
                    self.active_session = None;
                    self.active_trail.clear();
                }
                self.hide_hud(cx);
            }
            MouseGesturePhase::Committed => {
                // Always hide the overlay surface BEFORE dispatching the target action.
                self.active_session = None;
                let mut trail = std::mem::take(&mut self.active_trail);
                if !trail.is_empty()
                    && trail.last() != Some(&(event.cursor_x, event.cursor_y))
                    && trail.len() < MAX_ACTIVE_TRAIL_POINTS
                {
                    trail.push((event.cursor_x, event.cursor_y));
                }
                self.hide_hud(cx);
                if !self.settings.enabled || self.paused {
                    return;
                }
                if self.last_committed_session == Some(event.session_id) {
                    return;
                }
                self.last_committed_session = Some(event.session_id);
                let Some(binding) = self
                    .settings
                    .resolve_binding_for_stroke(&event.pattern, &trail, &event.target_process_name)
                    .cloned()
                else {
                    return;
                };
                self.dispatch_binding(&binding.action, &event, cx);
            }
            MouseGesturePhase::HookHealth => {
                let message = match event.reason.as_deref() {
                    Some("hook_install_failed") => {
                        "鼠标手势钩子安装失败，请重新开启或检查系统权限。"
                    }
                    Some("hook_thread_exited") => "鼠标手势监听意外停止，请关闭后重新开启。",
                    _ => "鼠标手势状态异常，请重新开启。",
                };
                self.hook_warning = Some(message.into());
                self.notify_toast(
                    "mouse-gestures-hook-health",
                    crate::notifications::NotificationLevel::Error,
                    message,
                    cx,
                );
                cx.notify();
            }
        }
    }

    fn dispatch_binding(
        &mut self,
        action: &GestureAction,
        event: &MouseGestureEvent,
        cx: &mut Context<Self>,
    ) {
        let correlation = event.session_id;
        tracing::info!(
            event = "mouse_gestures.action.dispatched",
            correlation_id = %correlation,
            pattern = %event.pattern,
            "dispatching bound mouse gesture action"
        );
        match action {
            GestureAction::Shortcut { modifiers, key, .. } => {
                let command = MouseGestureExecuteCommand {
                    session_id: correlation,
                    target_window_handle: event.target_window_handle,
                    target_focus_window_handle: event.target_focus_window_handle,
                    activate_start_window: self.settings.activate_start_window,
                    native_action: MouseGestureNativeAction::Shortcut {
                        modifiers: modifiers.clone(),
                        key: key.clone(),
                    },
                };
                let _ = self.platform.send_command_with_id_correlated(
                    PlatformCommand::MouseGestures(MouseGestureCommand::ExecuteAction(command)),
                    correlation,
                    correlation,
                );
            }
            GestureAction::WindowOperation { operation } => {
                if event.target_window_handle == 0 {
                    return;
                }
                let native_op = match operation {
                    GestureWindowOperation::ToggleMaximize => MouseGestureWindowOp::ToggleMaximize,
                    GestureWindowOperation::Minimize => MouseGestureWindowOp::Minimize,
                    GestureWindowOperation::Close => MouseGestureWindowOp::Close,
                    GestureWindowOperation::ToggleTopmost => MouseGestureWindowOp::ToggleTopmost,
                };
                let command = MouseGestureExecuteCommand {
                    session_id: correlation,
                    target_window_handle: event.target_window_handle,
                    target_focus_window_handle: event.target_focus_window_handle,
                    activate_start_window: false,
                    native_action: MouseGestureNativeAction::WindowOperation {
                        operation: native_op,
                    },
                };
                let _ = self.platform.send_command_with_id_correlated(
                    PlatformCommand::MouseGestures(MouseGestureCommand::ExecuteAction(command)),
                    correlation,
                    correlation,
                );
            }
            GestureAction::Builtin { action } => match action {
                GestureBuiltinAction::OpenClipboard => {
                    let clipboard = self.clipboard.clone();
                    let request = ClipboardPanelRequest {
                        target: foreground_from_event(event),
                        cursor_x: event.cursor_x,
                        cursor_y: event.cursor_y,
                        cursor_display_index: 0,
                        cursor_monitor_dpi: event.cursor_monitor_dpi.max(96),
                        cursor_monitor: event.cursor_monitor,
                        requested_at_unix_ms: nxtools_ipc::unix_time_ms(),
                        event_sequence: 0,
                    };
                    cx.defer(move |cx| {
                        let _ = clipboard.update(cx, |app, cx| {
                            app.handle_platform_notification(
                                PlatformNotification::Event(
                                    PlatformEvent::ClipboardPanelRequested(request),
                                ),
                                cx,
                            );
                        });
                    });
                }
                GestureBuiltinAction::OpenQuickLaunch => {
                    let quick_launch = self.quick_launch.clone();
                    let request = QuickLaunchPanelRequest {
                        target: foreground_from_event(event),
                        directory_navigation_context: None,
                        cursor_x: event.cursor_x,
                        cursor_y: event.cursor_y,
                        cursor_display_index: 0,
                        cursor_monitor_dpi: event.cursor_monitor_dpi.max(96),
                        cursor_monitor: event.cursor_monitor,
                        requested_at_unix_ms: nxtools_ipc::unix_time_ms(),
                        correlation_id: Some(correlation),
                    };
                    cx.defer(move |cx| {
                        let _ = quick_launch.update(cx, |app, cx| {
                            app.handle_platform_notification(
                                PlatformNotification::Event(
                                    PlatformEvent::QuickLaunchPanelRequested(request),
                                ),
                                cx,
                            );
                        });
                    });
                }
                GestureBuiltinAction::OpenMainWindow => {
                    let started = Instant::now();
                    cx.defer(move |cx| {
                        crate::platform_events::restore_main_window(correlation, started, cx);
                    });
                }
            },
            GestureAction::OpenTarget { target } => {
                let target = target.trim().to_owned();
                if target.is_empty() {
                    return;
                }
                let _ = self.platform.send_command_with_id_correlated(
                    PlatformCommand::OpenShellTarget(OpenShellTargetCommand {
                        target,
                        action: ShellOpenAction::Open,
                    }),
                    correlation,
                    correlation,
                );
            }
        }
    }

    fn handle_window_pick_event(
        &mut self,
        event: ProcessWindowPickChanged,
        cx: &mut Context<Self>,
    ) {
        let Some(pick) = self.pending_pick.as_mut() else {
            return;
        };
        if pick.session_id != event.session_id {
            return;
        }
        match event.state {
            WindowPickState::Hover => {
                let view = pick.overlay.view.clone();
                let viewport = event.viewport;
                let candidate = event.candidate.clone();
                let need_show = pick.show_command.is_none();
                let overlay_window = pick.overlay.window;
                if need_show {
                    let show_id = Uuid::new_v4();
                    pick.show_command = Some(show_id);
                    let _ = self.platform.send_command_with_id_correlated(
                        PlatformCommand::ProcessWindowPick(ProcessWindowPickCommand::ShowOverlay {
                            session_id: event.session_id,
                        }),
                        show_id,
                        event.session_id,
                    );
                }
                cx.defer(move |cx| {
                    view.update(cx, |view, cx| {
                        if viewport.is_some() {
                            view.viewport = viewport;
                        }
                        view.candidate = candidate;
                        cx.notify();
                    });
                    let _ = overlay_window.update(cx, |_, window, _| window.refresh());
                });
            }
            WindowPickState::Selected => {
                let pick = self.pending_pick.take().expect("active pick");
                let window = pick.overlay.window;
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                });
                if let Some(target) = event.candidate {
                    let process = target.process_name;
                    match self.add_app_profile(&process, pick.default_disabled, cx) {
                        Ok(normalized) => {
                            self.last_picked_app = Some(normalized);
                        }
                        Err(_) => {
                            if let Ok(normalized) = normalize_excluded_process(&process) {
                                if pick.default_disabled {
                                    let mut next = self.settings.clone();
                                    if let Some(profile) = next
                                        .app_profiles
                                        .iter_mut()
                                        .find(|p| p.process_name == normalized)
                                        && !profile.disabled
                                    {
                                        profile.disabled = true;
                                        self.save_settings(next, Uuid::new_v4(), cx);
                                    }
                                }
                                self.last_picked_app = Some(normalized);
                            }
                        }
                    }
                }
                cx.notify();
            }
            WindowPickState::Cancelled | WindowPickState::Failed => {
                let pick = self.pending_pick.take().expect("active pick");
                let window = pick.overlay.window;
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                });
                if event.state == WindowPickState::Failed {
                    self.fail("窗口拾取失败，请手动输入应用进程名。", cx);
                }
                cx.notify();
            }
        }
    }

    fn present_hud(
        &mut self,
        content: HudContent,
        placement: HudPlacement,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.active_session else {
            return;
        };
        if !self.settings.enabled || self.paused {
            return;
        }
        if let Some(hud) = self.hud.as_mut() {
            self.pending_hud = None;
            let platform = Rc::clone(&self.platform);
            hud.show_or_update(Some(session_id), content, placement, &platform, cx);
            return;
        }
        // Always retain the freshest trail & pattern bound to its owning session while opening.
        self.pending_hud = Some((session_id, content, placement));
        if self.hud_opening {
            return;
        }
        self.hud_opening = true;
        let generation = self.hud_generation;
        let owner = cx.entity().downgrade();
        cx.defer(move |cx| {
            let opened = HudSurface::open(cx);
            let _ = owner.update(cx, |owner, cx| {
                if owner.hud_generation != generation {
                    if let Ok(surface) = opened {
                        surface.destroy(&owner.platform, cx);
                    }
                    return;
                }
                owner.hud_opening = false;
                let Ok(mut surface) = opened else {
                    owner.pending_hud = None;
                    return;
                };
                if owner.settings.enabled
                    && !owner.paused
                    && let Some((pending_session, latest_content, latest_placement)) =
                        owner.pending_hud.take()
                    && owner.active_session == Some(pending_session)
                {
                    let platform = Rc::clone(&owner.platform);
                    surface.show_or_update(
                        Some(pending_session),
                        latest_content,
                        latest_placement,
                        &platform,
                        cx,
                    );
                    owner.hud = Some(surface);
                } else {
                    owner.pending_hud = None;
                    if owner.settings.enabled {
                        owner.hud = Some(surface);
                    } else {
                        surface.destroy(&owner.platform, cx);
                    }
                }
            });
        });
    }

    fn hide_hud(&mut self, cx: &mut Context<Self>) {
        self.pending_hud = None;
        if let Some(hud) = self.hud.as_mut() {
            let platform = Rc::clone(&self.platform);
            hud.hide(&platform, cx);
        }
    }

    fn destroy_hud(&mut self, cx: &mut Context<Self>) {
        self.hud_generation = self.hud_generation.wrapping_add(1);
        self.hud_opening = false;
        self.pending_hud = None;
        if let Some(hud) = self.hud.take() {
            let platform = Rc::clone(&self.platform);
            hud.destroy(&platform, cx);
        }
    }

    fn notify_toast(
        &self,
        id: &'static str,
        level: crate::notifications::NotificationLevel,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        cx.defer(move |cx| {
            if let Some(center) = crate::notifications::current(cx) {
                center.update(cx, |center, cx| {
                    center.push(
                        crate::notifications::AppNotification::new(id, level, "鼠标手势", message),
                        cx,
                    );
                });
            }
        });
    }

    fn fail(&mut self, message: &str, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        self.notify_toast(
            "mouse-gestures-error",
            crate::notifications::NotificationLevel::Error,
            message,
            cx,
        );
        cx.notify();
    }
}

fn foreground_from_event(event: &MouseGestureEvent) -> ForegroundContext {
    ForegroundContext {
        window_handle: event.target_window_handle,
        focus_window_handle: if event.target_focus_window_handle != 0 {
            event.target_focus_window_handle
        } else {
            event.target_window_handle
        },
        process_id: event.target_process_id,
        process_name: event.target_process_name.clone(),
        window_title: String::new(),
    }
}

#[cfg(test)]
mod tests;
