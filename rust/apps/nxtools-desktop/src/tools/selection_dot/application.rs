//! Application state owner for Selection Dot (`滑动小点`):
//! settings persistence, PlatformHost hook synchronization, background text intelligence,
//! single reused passive dot/toolbar window, 4-direction adaptive placement, correlated
//! diagnostics, deferred cross-entity action routing, and blacklist window picker.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ClipboardItem, Context, Entity, Subscription, Task,
    WeakEntity, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind,
    WindowOptions, point, px, size,
};
use nxtools_core::{
    AppConfig, ClipboardHotKeyModifier, SelectionDotBrowserMode, SelectionDotClickAction,
    SelectionDotSettings, normalize_excluded_process,
};
use nxtools_ipc::{PlatformBridge, PlatformNotification};
use nxtools_protocol::process_window_pick::{
    ProcessWindowPickChanged, ProcessWindowPickCommand, WindowPickState,
};
use nxtools_protocol::selection_dot::{
    SelectionCapturedEvent, SelectionDotCommand, SelectionDotConfigureCommand, SelectionDotEvent,
    SelectionDotHideCommand, SelectionDotOpenBrowserCommand, SelectionDotOpenRegistryCommand,
    SelectionDotSurfaceCommand,
};
use nxtools_protocol::{
    ForegroundContext, OpenShellTargetCommand, PlatformCommand, PlatformEvent,
    QuickLaunchPanelRequest, ShellOpenAction,
};
use tracing::{info, warn};
use uuid::Uuid;

use crate::clipboard::ClipboardApplication;
use crate::downloads::DownloadApplication;
use crate::network_settings::window_picker_overlay::WindowPickerOverlay;
use crate::notifications::NotificationCenter;
use crate::quick_launch::QuickLaunchApplication;
use crate::tools::selection_dot::placement::{
    DeviceBounds, ExpandDirection, LogicalRect, MonitorWorkArea, SUB_LIST_ENGINE_MIN_WIDTH_DIP,
    SUB_LIST_EXTRA_PADDING_DIP, SUB_LIST_MAX_ROWS, SUB_LIST_ROW_HEIGHT_DIP,
    SUB_LIST_TARGET_MIN_WIDTH_DIP, SUB_LIST_TRANSLATION_MIN_WIDTH_DIP, compute_dot_placement,
    compute_toolbar_placement, estimate_toolbar_sizes_with_panel,
    estimate_translation_panel_height,
};
use crate::tools::selection_dot::translate;
use crate::tools::selection_dot::view::{
    ExpandedSubList, MAX_OPEN_ALL_TARGETS, SelectionDotView, SurfaceStage, ToolbarSnapshot,
    TranslationPanelState,
};
use crate::tools::text_intelligence::{
    CurrencyContext, SmartTarget, SmartTargetKind, TextIntelligenceResult, analyze_text,
};

struct PassiveSurface {
    window: AnyWindowHandle,
    view: Entity<SelectionDotView>,
    hwnd: i64,
    visible: bool,
    last_bounds: Option<DeviceBounds>,
}

struct ActiveSelectionSession {
    generation: u64,
    correlation_id: Uuid,
    captured: SelectionCapturedEvent,
    monitor: MonitorWorkArea,
    dot_logical: LogicalRect,
    stage: SurfaceStage,
    direction: ExpandDirection,
    sub_list: ExpandedSubList,
    snapshot: ToolbarSnapshot,
}

struct PendingBlacklistPick {
    session_id: Uuid,
    overlay: WindowPickerOverlay,
    show_command: Option<Uuid>,
}

pub(crate) struct SelectionDotApplication {
    platform: Rc<PlatformBridge>,
    settings: SelectionDotSettings,
    config_path: PathBuf,
    network_policy: nxtools_network::NetworkPolicy,
    paused_until: Option<Instant>,
    pause_timer: Option<Task<()>>,
    error: Option<String>,
    hook_warning: Option<String>,
    last_picked_process: Option<String>,
    surface: Option<PassiveSurface>,
    surface_opening: bool,
    generation: u64,
    active: Option<ActiveSelectionSession>,
    pending_pick: Option<PendingBlacklistPick>,
    clipboard: WeakEntity<ClipboardApplication>,
    downloads: WeakEntity<DownloadApplication>,
    quick_launch: WeakEntity<QuickLaunchApplication>,
    notifications: Entity<NotificationCenter>,
    _quit_subscription: Option<Subscription>,
}

impl SelectionDotApplication {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        platform: Rc<PlatformBridge>,
        config: AppConfig,
        config_path: PathBuf,
        network_policy: nxtools_network::NetworkPolicy,
        clipboard: WeakEntity<ClipboardApplication>,
        downloads: WeakEntity<DownloadApplication>,
        quick_launch: WeakEntity<QuickLaunchApplication>,
        notifications: Entity<NotificationCenter>,
    ) -> Self {
        Self {
            platform,
            settings: config.selection_dot,
            config_path,
            network_policy,
            paused_until: None,
            pause_timer: None,
            error: None,
            hook_warning: None,
            last_picked_process: None,
            surface: None,
            surface_opening: false,
            generation: 0,
            active: None,
            pending_pick: None,
            clipboard,
            downloads,
            quick_launch,
            notifications,
            _quit_subscription: None,
        }
    }

    pub(crate) fn settings(&self) -> &SelectionDotSettings {
        &self.settings
    }

    pub(crate) fn is_temporarily_paused(&self) -> bool {
        self.paused_until
            .is_some_and(|deadline| deadline > Instant::now())
    }

    pub(crate) fn paused_remaining_minutes(&self) -> Option<u32> {
        let deadline = self.paused_until?;
        let now = Instant::now();
        if deadline <= now {
            return None;
        }
        let secs = deadline.saturating_duration_since(now).as_secs();
        Some(secs.div_ceil(60).max(1) as u32)
    }

    pub(crate) fn pause_for_minutes(&mut self, minutes: u64, cx: &mut Context<Self>) {
        if !self.settings.enabled || minutes == 0 {
            return;
        }
        let duration = Duration::from_secs(minutes.saturating_mul(60));
        let deadline = Instant::now() + duration;
        self.paused_until = Some(deadline);
        self.dismiss_current("paused", cx);
        self.sync_native_configuration(cx);
        info!(
            event = "tools.selection_dot.pause.started",
            duration_minutes = minutes,
            "temporarily paused selection dot"
        );
        self.pause_timer = Some(cx.spawn(async move |owner, cx| {
            cx.background_executor().timer(duration).await;
            let _ = owner.update(cx, |app, cx| {
                if app
                    .paused_until
                    .is_some_and(|current| current <= Instant::now())
                {
                    app.resume_from_pause(cx);
                }
            });
        }));
        cx.notify();
    }

    pub(crate) fn resume_from_pause(&mut self, cx: &mut Context<Self>) {
        let was_paused = self.paused_until.take().is_some();
        self.pause_timer = None;
        if was_paused {
            info!(
                event = "tools.selection_dot.pause.resumed",
                "resumed selection dot from temporary pause"
            );
            self.sync_native_configuration(cx);
            cx.notify();
        }
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn hook_warning(&self) -> Option<&str> {
        self.hook_warning.as_deref()
    }

    pub(crate) fn picking_window(&self) -> bool {
        self.pending_pick.is_some()
    }

    pub(crate) fn take_last_picked_process(&mut self) -> Option<String> {
        self.last_picked_process.take()
    }

    pub(crate) fn start(&mut self, cx: &mut Context<Self>) {
        if self._quit_subscription.is_none() {
            self._quit_subscription = Some(cx.on_app_quit(|owner, cx| {
                owner.destroy_surface(cx);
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
        self.update_settings(next, cx);
    }

    pub(crate) fn update_settings(
        &mut self,
        mut next: SelectionDotSettings,
        cx: &mut Context<Self>,
    ) -> bool {
        next.normalize();
        if let Err(message) = next.validate() {
            self.error = Some(message);
            cx.notify();
            return false;
        }
        match AppConfig::update_selection_dot_settings(&self.config_path, next.clone()) {
            Ok(updated) => {
                self.settings = updated.selection_dot;
                self.error = None;
                if !self.settings.enabled {
                    self.paused_until = None;
                    self.pause_timer = None;
                    self.dismiss_current("disabled", cx);
                }
                self.sync_native_configuration(cx);
                cx.notify();
                true
            }
            Err(err) => {
                self.error = Some(format!("保存滑动小点配置失败：{err}"));
                cx.notify();
                false
            }
        }
    }

    pub(crate) fn add_excluded_process(
        &mut self,
        raw: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let normalized = normalize_excluded_process(raw)?;
        let mut next = self.settings.clone();
        if !next.excluded_processes.contains(&normalized) {
            next.excluded_processes.push(normalized.clone());
            if !self.update_settings(next, cx) {
                return Err(self
                    .error
                    .clone()
                    .unwrap_or_else(|| "保存黑名单失败".into()));
            }
        }
        Ok(normalized)
    }

    pub(crate) fn remove_excluded_process(&mut self, process: &str, cx: &mut Context<Self>) {
        let mut next = self.settings.clone();
        next.excluded_processes.retain(|item| item != process);
        self.update_settings(next, cx);
    }

    pub(crate) fn start_blacklist_window_pick(&mut self, source_hwnd: i64, cx: &mut Context<Self>) {
        if self.pending_pick.is_some() {
            self.cancel_blacklist_window_pick(cx);
            return;
        }
        if !self.platform.is_connected() || source_hwnd == 0 {
            self.error = Some("Windows 平台未连接，请手动输入应用进程名。".into());
            cx.notify();
            return;
        }
        let owner = cx.entity().downgrade();
        cx.defer(move |cx| {
            let overlay = match WindowPickerOverlay::open(cx) {
                Ok(overlay) if overlay.native_window_handle != 0 => overlay,
                _ => {
                    let _ = owner.update(cx, |owner, cx| {
                        owner.error = Some("无法创建窗口拾取遮罩，请手动输入进程名。".into());
                        cx.notify();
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
                owner.pending_pick = Some(PendingBlacklistPick {
                    session_id,
                    overlay,
                    show_command: None,
                });
                let _ = owner.platform.send_command_with_id_correlated(
                    PlatformCommand::ProcessWindowPick(ProcessWindowPickCommand::Start {
                        session_id,
                        source_window_handle: source_hwnd,
                        overlay_window_handle: overlay_hwnd,
                    }),
                    session_id,
                    session_id,
                );
                cx.notify();
            });
        });
    }

    pub(crate) fn cancel_blacklist_window_pick(&mut self, cx: &mut Context<Self>) {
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
                self.dismiss_current("disconnected", cx);
                self.cancel_blacklist_window_pick(cx);
                cx.notify();
            }
            PlatformNotification::Event(PlatformEvent::SelectionDot(event)) => match event {
                SelectionDotEvent::SelectionCaptured(captured) => {
                    self.handle_selection_captured(captured, cx);
                }
                SelectionDotEvent::DismissRequested(dismiss) => {
                    let reason = match dismiss.reason {
                        nxtools_protocol::selection_dot::SelectionDismissReason::OutsidePointer => {
                            "outside_pointer"
                        }
                        nxtools_protocol::selection_dot::SelectionDismissReason::Wheel => "wheel",
                        nxtools_protocol::selection_dot::SelectionDismissReason::KeyPress => {
                            "key_press"
                        }
                        nxtools_protocol::selection_dot::SelectionDismissReason::ForegroundChanged => {
                            "foreground_changed"
                        }
                        nxtools_protocol::selection_dot::SelectionDismissReason::NewSelectionStarted => {
                            "new_selection"
                        }
                    };
                    self.dismiss_current(reason, cx);
                }
                SelectionDotEvent::HookHealthChanged(health) => {
                    self.hook_warning = if health.active {
                        None
                    } else {
                        Some(format!(
                            "滑动小点全局监听启动失败（{}）",
                            health.error.as_deref().unwrap_or("unknown")
                        ))
                    };
                    cx.notify();
                }
            },
            PlatformNotification::Event(PlatformEvent::ProcessWindowPickChanged(event)) => {
                self.handle_window_pick_event(event, cx);
            }
            PlatformNotification::Event(PlatformEvent::ForegroundChanged(foreground))
                if self.active.as_ref().is_some_and(|active| {
                    foreground.window_handle == 0
                        || active.captured.source_window_handle == 0
                        || foreground.window_handle != active.captured.source_window_handle
                }) =>
            {
                self.dismiss_current("foreground_changed", cx);
            }
            _ => {}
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
                if let Some(target) = event.candidate
                    && let Ok(normalized) = self.add_excluded_process(&target.process_name, cx)
                {
                    self.last_picked_process = Some(normalized);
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
                    self.error = Some("窗口拾取失败，请手动输入应用进程名。".into());
                }
                cx.notify();
            }
        }
    }

    fn handle_selection_captured(
        &mut self,
        captured: SelectionCapturedEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.enabled || self.is_temporarily_paused() || !captured.is_valid() {
            return;
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        let generation = self.generation;
        let correlation_id = captured.correlation_id;
        let toggles = self.settings.recognition.clone();
        let currency_ctx = self
            .clipboard
            .upgrade()
            .map(|clip| {
                let (rates, target_currency, yen_symbol_currency) =
                    clip.read(cx).currency_snapshot_for_tools();
                CurrencyContext {
                    rates,
                    target_currency,
                    yen_symbol_currency,
                }
            })
            .unwrap_or_default();
        let text = captured.text.clone();
        let started = Instant::now();

        info!(
            event = "tools.selection_dot.capture_accepted",
            %correlation_id,
            generation,
            capture_source = ?captured.capture_source,
            anchor_source = ?captured.anchor_source,
            text_len = text.len()
        );

        let bg = cx.background_executor().clone();
        cx.spawn(async move |owner, cx| {
            let intelligence = bg
                .spawn(async move { analyze_text(&text, &toggles, &currency_ctx) })
                .await;
            let _ = owner.update(cx, |app, cx| {
                app.finish_classification(generation, captured, intelligence, started, cx);
            });
        })
        .detach();
    }

    fn finish_classification(
        &mut self,
        generation: u64,
        captured: SelectionCapturedEvent,
        intelligence: TextIntelligenceResult,
        started: Instant,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation || !self.settings.enabled {
            return;
        }
        let correlation_id = captured.correlation_id;
        let monitor = MonitorWorkArea::from_snapshot(captured.cursor_monitor);
        let (dot_logical, dot_device) = compute_dot_placement(
            captured.anchor_x,
            captured.anchor_y,
            self.settings.dot_size_px as f32,
            monitor,
        );

        let persistent_actions = self
            .settings
            .persistent_actions
            .iter()
            .filter(|a| a.enabled)
            .map(|a| a.kind)
            .collect();
        let custom_actions = self
            .settings
            .enabled_custom_actions()
            .into_iter()
            .cloned()
            .collect();
        let snapshot = ToolbarSnapshot {
            generation,
            selected_text: captured.text.clone(),
            intelligence,
            button_style: self.settings.button_style,
            show_smart_actions: self.settings.show_smart_actions,
            show_download_action: self.settings.show_download_action,
            show_inline_results: self.settings.show_inline_results,
            persistent_actions,
            custom_actions,
            default_engine: self.settings.effective_default_engine().cloned(),
            enabled_engines: self
                .settings
                .enabled_search_engines()
                .into_iter()
                .cloned()
                .collect(),
            dot_auto_hide_seconds: self.settings.dot_auto_hide_seconds,
            dot_size_px: self.settings.dot_size_px,
            translation: TranslationPanelState::Idle,
        };

        info!(
            event = "tools.selection_dot.classified",
            %correlation_id,
            generation,
            targets = snapshot.intelligence.targets.len(),
            downloads = snapshot.intelligence.download_urls.len(),
            inlines = snapshot.intelligence.inline_results.len(),
            elapsed_ms = started.elapsed().as_millis() as u64
        );

        self.active = Some(ActiveSelectionSession {
            generation,
            correlation_id,
            captured,
            monitor,
            dot_logical,
            stage: SurfaceStage::Dot,
            direction: ExpandDirection::Right,
            sub_list: ExpandedSubList::None,
            snapshot,
        });
        self.present_active_surface(dot_device, cx);
    }

    pub(crate) fn handle_dot_click(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        if active.generation != generation || !self.settings.enabled {
            return;
        }
        match self.settings.dot_click_action {
            SelectionDotClickAction::Expand => self.request_expand(generation, cx),
            SelectionDotClickAction::SmartOpenOrExpand => {
                if let Some(md_path) = active.snapshot.primary_markdown_path().map(str::to_owned) {
                    self.execute_open_markdown(generation, md_path, cx);
                } else if let Some(target) = active.snapshot.primary_smart_target().cloned() {
                    self.execute_smart_target(generation, target, cx);
                } else {
                    self.request_expand(generation, cx);
                }
            }
            SelectionDotClickAction::Search => self.execute_search(generation, None, cx),
            SelectionDotClickAction::Translate => self.execute_translate(generation, cx),
            SelectionDotClickAction::Copy => self.execute_copy_selection(generation, cx),
        }
    }

    fn compute_active_toolbar_placement(
        active: &ActiveSelectionSession,
        direction_pref: nxtools_core::SelectionDotDirection,
    ) -> crate::tools::selection_dot::placement::ToolbarPlacement {
        let (buttons, pills, switcher, divider) = active.snapshot.measure_labels();
        let (sub_height, min_sub_width) = match active.sub_list {
            ExpandedSubList::None => (0.0, 0.0),
            ExpandedSubList::SearchEngines => {
                let rows = active.snapshot.enabled_engines.len().min(SUB_LIST_MAX_ROWS);
                let h = if rows > 0 {
                    rows as f32 * SUB_LIST_ROW_HEIGHT_DIP + SUB_LIST_EXTRA_PADDING_DIP
                } else {
                    0.0
                };
                (h, SUB_LIST_ENGINE_MIN_WIDTH_DIP)
            }
            ExpandedSubList::SmartTargets => {
                let total = active.snapshot.intelligence.targets.len();
                let rows = (total + usize::from(total > 1)).min(SUB_LIST_MAX_ROWS);
                let h = if rows > 0 {
                    rows as f32 * SUB_LIST_ROW_HEIGHT_DIP + SUB_LIST_EXTRA_PADDING_DIP
                } else {
                    0.0
                };
                (h, SUB_LIST_TARGET_MIN_WIDTH_DIP)
            }
            ExpandedSubList::Translation => {
                let h = match &active.snapshot.translation {
                    TranslationPanelState::Idle | TranslationPanelState::Loading => {
                        estimate_translation_panel_height(None, false)
                    }
                    TranslationPanelState::Ready {
                        translated_text, ..
                    } => estimate_translation_panel_height(Some(translated_text), false),
                    TranslationPanelState::Error(_) => {
                        estimate_translation_panel_height(None, true)
                    }
                };
                (h, SUB_LIST_TRANSLATION_MIN_WIDTH_DIP)
            }
        };
        let (h_size, v_size) = estimate_toolbar_sizes_with_panel(
            &buttons,
            &pills,
            switcher,
            divider,
            active.snapshot.button_style,
            sub_height,
            min_sub_width,
        );
        compute_toolbar_placement(
            active.dot_logical,
            direction_pref,
            h_size,
            v_size,
            active.monitor,
        )
    }

    pub(crate) fn request_expand(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if active.generation != generation || !self.settings.enabled {
            return;
        }
        active.stage = SurfaceStage::Expanded;
        active.sub_list = ExpandedSubList::None;
        let placed = Self::compute_active_toolbar_placement(active, self.settings.direction);
        active.direction = placed.direction;
        let correlation_id = active.correlation_id;
        info!(
            event = "tools.selection_dot.expanded",
            %correlation_id,
            generation,
            direction = placed.direction.label()
        );
        self.present_active_surface(placed.device, cx);
    }

    pub(crate) fn toggle_sub_list(
        &mut self,
        generation: u64,
        sub_list: ExpandedSubList,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if active.generation != generation || active.stage != SurfaceStage::Expanded {
            return;
        }
        active.sub_list = sub_list;
        let placed = Self::compute_active_toolbar_placement(active, self.settings.direction);
        active.direction = placed.direction;
        self.present_active_surface(placed.device, cx);
    }

    pub(crate) fn execute_translate(&mut self, generation: u64, cx: &mut Context<Self>) {
        let (text, correlation_id, device) = {
            let Some(active) = self.active.as_mut() else {
                return;
            };
            if active.generation != generation || !self.settings.enabled {
                return;
            }
            active.stage = SurfaceStage::Expanded;
            active.sub_list = ExpandedSubList::Translation;
            active.snapshot.translation = TranslationPanelState::Loading;
            let placed = Self::compute_active_toolbar_placement(active, self.settings.direction);
            active.direction = placed.direction;
            (
                active.snapshot.selected_text.clone(),
                active.correlation_id,
                placed.device,
            )
        };
        self.present_active_surface(device, cx);

        let engine = self.settings.translate_engine;
        let target = self.settings.translate_target;
        let route_result = self.network_policy.snapshot();
        let bg = cx.background_executor().clone();
        info!(
            event = "tools.selection_dot.translate.started",
            %correlation_id,
            generation,
            text_len = text.len()
        );
        cx.spawn(async move |owner, cx| {
            let outcome = bg
                .spawn(async move {
                    let route = route_result
                        .map_err(|_| "网络代理配置无效，无法发起翻译请求。".to_owned())?;
                    translate::translate_text_blocking(&text, engine, target, route, correlation_id)
                })
                .await;
            let _ = owner.update(cx, |app, cx| {
                let device = {
                    let Some(active) = app.active.as_mut() else {
                        return;
                    };
                    if active.generation != generation {
                        return;
                    }
                    active.snapshot.translation = match outcome {
                        Ok(ok) => TranslationPanelState::Ready {
                            translated_text: ok.translated_text,
                            provider_label: ok.provider_label,
                            direction_badge: ok.direction_badge,
                        },
                        Err(err) => TranslationPanelState::Error(err),
                    };
                    active.sub_list = ExpandedSubList::Translation;
                    let placed =
                        Self::compute_active_toolbar_placement(active, app.settings.direction);
                    active.direction = placed.direction;
                    placed.device
                };
                app.present_active_surface(device, cx);
            });
        })
        .detach();
    }

    pub(crate) fn execute_open_web_translate(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let url = translate::build_web_translate_url(
            &active.snapshot.selected_text,
            self.settings.translate_target,
        );
        let correlation_id = active.correlation_id;
        let custom_browser_path = match &self.settings.browser_mode {
            SelectionDotBrowserMode::SystemDefault => None,
            SelectionDotBrowserMode::CustomExecutable { path } => Some(path.clone()),
        };
        self.hide_surface_after_action(cx);
        self.dispatch_browser_open(url, custom_browser_path, correlation_id);
    }

    pub(crate) fn execute_custom_action(
        &mut self,
        generation: u64,
        action_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let action = self
            .settings
            .custom_actions
            .iter()
            .find(|a| a.enabled && a.id == action_id)
            .cloned();
        let Some(action) = action else {
            self.hide_surface_after_action(cx);
            return;
        };
        let url = action.build_url(active.snapshot.selected_text.trim());
        let correlation_id = active.correlation_id;
        let custom_browser_path = match &self.settings.browser_mode {
            SelectionDotBrowserMode::SystemDefault => None,
            SelectionDotBrowserMode::CustomExecutable { path } => Some(path.clone()),
        };
        self.hide_surface_after_action(cx);
        self.dispatch_browser_open(url, custom_browser_path, correlation_id);
        info!(
            event = "tools.selection_dot.action_completed",
            %correlation_id,
            action = "custom_action"
        );
    }

    pub(crate) fn execute_open_markdown(
        &mut self,
        generation: u64,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let correlation_id = active.correlation_id;
        let platform = Rc::clone(&self.platform);
        let notifications = self.notifications.clone();
        self.hide_surface_after_action(cx);
        cx.defer(move |cx| {
            let opened = crate::tools::markdown_reader::open_external(
                PathBuf::from(&path),
                correlation_id,
                Some(platform),
                cx,
            );
            if !opened {
                notifications.update(cx, |n, cx| {
                    n.show_error(
                        format!("selection-dot-md-{correlation_id}"),
                        "无法打开 Markdown 文件",
                        "请确认文件存在且为有效的 .md / .markdown 文档。",
                        cx,
                    );
                });
            }
            info!(
                event = "tools.selection_dot.action_completed",
                %correlation_id,
                action = "markdown_open",
                success = opened
            );
        });
    }

    pub(crate) fn execute_open_all_smart_targets(
        &mut self,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let correlation_id = active.correlation_id;
        let custom_browser_path = match &self.settings.browser_mode {
            SelectionDotBrowserMode::SystemDefault => None,
            SelectionDotBrowserMode::CustomExecutable { path } => Some(path.clone()),
        };
        let targets: Vec<SmartTarget> = active
            .snapshot
            .intelligence
            .targets
            .into_iter()
            .take(MAX_OPEN_ALL_TARGETS)
            .collect();
        self.hide_surface_after_action(cx);
        let opened_count = targets.len();
        for target in targets {
            self.dispatch_smart_target_inner(
                target,
                custom_browser_path.clone(),
                correlation_id,
                cx,
            );
        }
        info!(
            event = "tools.selection_dot.action_completed",
            %correlation_id,
            action = "smart_open_all",
            count = opened_count
        );
    }

    pub(crate) fn dismiss_current(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        let had_active = self.active.take();
        if let Some(session) = had_active {
            info!(
                event = "tools.selection_dot.dismissed",
                correlation_id = %session.correlation_id,
                generation = session.generation,
                reason
            );
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        let generation = self.generation;
        if let Some(surface) = self.surface.as_mut() {
            let was_visible = surface.visible;
            surface.visible = false;
            surface.last_bounds = None;
            let view = surface.view.clone();
            let hwnd = surface.hwnd;
            cx.defer(move |cx| {
                view.update(cx, |view, cx| view.set_hidden(cx));
            });
            if was_visible && hwnd != 0 {
                let _ = self.platform.send_command(PlatformCommand::SelectionDot(
                    SelectionDotCommand::HideSurface(SelectionDotHideCommand {
                        window_handle: hwnd,
                        generation,
                    }),
                ));
            }
        }
        self.sync_native_configuration(cx);
    }

    // -----------------------------------------------------------------------
    // Action execution (always hides surface first, then defers cross-owner work)
    // -----------------------------------------------------------------------

    pub(crate) fn execute_copy_selection(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let text = active.snapshot.selected_text;
        let correlation_id = active.correlation_id;
        self.hide_surface_after_action(cx);
        let clipboard = self.clipboard.clone();
        cx.defer(move |cx| {
            if let Some(clip) = clipboard.upgrade() {
                clip.update(cx, |clip, _| clip.note_panel_copied(text.clone()));
            }
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            info!(
                event = "tools.selection_dot.action_completed",
                %correlation_id,
                action = "copy"
            );
        });
    }

    pub(crate) fn execute_copy_inline_result(
        &mut self,
        generation: u64,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let correlation_id = active.correlation_id;
        self.hide_surface_after_action(cx);
        let clipboard = self.clipboard.clone();
        let notifications = self.notifications.clone();
        cx.defer(move |cx| {
            if let Some(clip) = clipboard.upgrade() {
                clip.update(cx, |clip, _| clip.note_panel_copied(value.clone()));
            }
            cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
            notifications.update(cx, |n, cx| {
                n.show_success(
                    format!("selection-dot-inline-{correlation_id}"),
                    "已复制结果",
                    value,
                    cx,
                );
            });
            info!(
                event = "tools.selection_dot.action_completed",
                %correlation_id,
                action = "copy_inline_result"
            );
        });
    }

    pub(crate) fn execute_search(
        &mut self,
        generation: u64,
        engine_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let engine = engine_id
            .as_deref()
            .and_then(|id| {
                self.settings
                    .search_engines
                    .iter()
                    .find(|e| e.enabled && e.id == id)
            })
            .or_else(|| self.settings.effective_default_engine())
            .cloned();
        let Some(engine) = engine else {
            self.hide_surface_after_action(cx);
            return;
        };
        let url = engine.build_search_url(active.snapshot.selected_text.trim());
        let correlation_id = active.correlation_id;
        let custom_browser_path = match &self.settings.browser_mode {
            SelectionDotBrowserMode::SystemDefault => None,
            SelectionDotBrowserMode::CustomExecutable { path } => Some(path.clone()),
        };
        self.hide_surface_after_action(cx);
        self.dispatch_browser_open(url, custom_browser_path, correlation_id);
    }

    pub(crate) fn execute_download(
        &mut self,
        generation: u64,
        url: String,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let correlation_id = active.correlation_id;
        self.hide_surface_after_action(cx);
        let downloads = self.downloads.clone();
        let notifications = self.notifications.clone();
        cx.defer(move |cx| {
            let result = downloads
                .upgrade()
                .map(|app| app.update(cx, |app, cx| app.open_floating_download(Some(url), cx)));
            if let Some(Err(msg)) = result {
                notifications.update(cx, |n, cx| {
                    n.show_error(
                        format!("selection-dot-download-{correlation_id}"),
                        "无法打开新建下载",
                        msg,
                        cx,
                    );
                });
            }
            info!(
                event = "tools.selection_dot.action_completed",
                %correlation_id,
                action = "download"
            );
        });
    }

    pub(crate) fn execute_quick_launch(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let text = active.snapshot.selected_text.trim().to_owned();
        let correlation_id = active.correlation_id;
        let captured = active.captured;
        self.hide_surface_after_action(cx);
        let quick_launch = self.quick_launch.clone();
        let request = QuickLaunchPanelRequest {
            target: ForegroundContext {
                window_handle: captured.source_window_handle,
                focus_window_handle: captured.source_focus_window_handle,
                process_id: captured.source_process_id,
                process_name: captured.source_process_name,
                window_title: String::new(),
            },
            directory_navigation_context: None,
            cursor_x: captured.anchor_x,
            cursor_y: captured.anchor_y,
            cursor_display_index: 0,
            cursor_monitor_dpi: captured.cursor_monitor.map_or(96, |m| m.dpi.max(96)),
            cursor_monitor: captured.cursor_monitor,
            requested_at_unix_ms: nxtools_ipc::unix_time_ms(),
            correlation_id: Some(correlation_id),
        };
        cx.defer(move |cx| {
            let _ = quick_launch.update(cx, |app, cx| {
                app.show_floating_search(text, request, cx);
            });
            info!(
                event = "tools.selection_dot.action_completed",
                %correlation_id,
                action = "quick_launch"
            );
        });
    }

    pub(crate) fn execute_smart_target(
        &mut self,
        generation: u64,
        target: SmartTarget,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.take_active_matching(generation) else {
            return;
        };
        let correlation_id = active.correlation_id;
        let custom_browser_path = match &self.settings.browser_mode {
            SelectionDotBrowserMode::SystemDefault => None,
            SelectionDotBrowserMode::CustomExecutable { path } => Some(path.clone()),
        };
        self.hide_surface_after_action(cx);
        self.dispatch_smart_target_inner(target, custom_browser_path, correlation_id, cx);
        info!(
            event = "tools.selection_dot.action_completed",
            %correlation_id,
            action = "smart_open"
        );
    }

    fn dispatch_smart_target_inner(
        &self,
        target: SmartTarget,
        custom_browser_path: Option<String>,
        correlation_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        match target.kind {
            SmartTargetKind::CloudDrive {
                provider,
                url,
                passcode,
                auto_append_pwd,
            } => {
                self.dispatch_browser_open(url, custom_browser_path, correlation_id);
                if let Some(code) = passcode
                    && !auto_append_pwd
                {
                    let clipboard = self.clipboard.clone();
                    let notifications = self.notifications.clone();
                    cx.defer(move |cx| {
                        if let Some(clip) = clipboard.upgrade() {
                            clip.update(cx, |clip, _| clip.note_panel_copied(code.clone()));
                        }
                        cx.write_to_clipboard(ClipboardItem::new_string(code));
                        notifications.update(cx, |n, cx| {
                            n.show_info(
                                format!("selection-dot-cloud-{correlation_id}"),
                                format!("已打开{provider}"),
                                "已自动复制提取码到剪贴板，进入页面后直接粘贴即可。",
                                cx,
                            );
                        });
                    });
                }
            }
            SmartTargetKind::WebUrl { url }
            | SmartTargetKind::BilibiliVideo { url, .. }
            | SmartTargetKind::Doi { url, .. }
            | SmartTargetKind::IpAddress { url }
            | SmartTargetKind::Courier { url, .. } => {
                self.dispatch_browser_open(url, custom_browser_path, correlation_id);
            }
            SmartTargetKind::LocalDirectory { path } => {
                self.dispatch_shell_open(path, ShellOpenAction::Open, correlation_id);
            }
            SmartTargetKind::LocalFile { path } => {
                self.dispatch_shell_open(path, ShellOpenAction::SelectInExplorer, correlation_id);
            }
            SmartTargetKind::DownloadUri { uri, .. } => {
                self.dispatch_shell_open(uri, ShellOpenAction::Open, correlation_id);
            }
            SmartTargetKind::Email { email } => {
                self.dispatch_shell_open(
                    format!("mailto:{email}"),
                    ShellOpenAction::Open,
                    correlation_id,
                );
            }
            SmartTargetKind::QqNumber { uri, .. } => {
                self.dispatch_shell_open(uri, ShellOpenAction::Open, correlation_id);
            }
            SmartTargetKind::SafeCommand { command } => {
                self.dispatch_shell_open(command, ShellOpenAction::Open, correlation_id);
            }
            SmartTargetKind::RegistryPath { path } => {
                let _ = self.platform.send_command_with_id_correlated(
                    PlatformCommand::SelectionDot(SelectionDotCommand::OpenRegistryPath(
                        SelectionDotOpenRegistryCommand { path },
                    )),
                    Uuid::new_v4(),
                    correlation_id,
                );
            }
        }
    }

    fn dispatch_browser_open(
        &self,
        url: String,
        custom_browser_path: Option<String>,
        correlation_id: Uuid,
    ) {
        let _ = self.platform.send_command_with_id_correlated(
            PlatformCommand::SelectionDot(SelectionDotCommand::OpenBrowserUrl(
                SelectionDotOpenBrowserCommand {
                    url,
                    custom_browser_path,
                },
            )),
            Uuid::new_v4(),
            correlation_id,
        );
    }

    fn dispatch_shell_open(&self, target: String, action: ShellOpenAction, correlation_id: Uuid) {
        let _ = self.platform.send_command_with_id_correlated(
            PlatformCommand::OpenShellTarget(OpenShellTargetCommand { target, action }),
            Uuid::new_v4(),
            correlation_id,
        );
    }

    fn take_active_matching(&mut self, generation: u64) -> Option<ActiveSelectionSession> {
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.generation == generation)
        {
            self.active.take()
        } else {
            None
        }
    }

    fn hide_surface_after_action(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1).max(1);
        let generation = self.generation;
        if let Some(surface) = self.surface.as_mut() {
            surface.visible = false;
            surface.last_bounds = None;
            let view = surface.view.clone();
            let hwnd = surface.hwnd;
            cx.defer(move |cx| {
                view.update(cx, |view, cx| view.set_hidden(cx));
            });
            if hwnd != 0 {
                let _ = self.platform.send_command(PlatformCommand::SelectionDot(
                    SelectionDotCommand::HideSurface(SelectionDotHideCommand {
                        window_handle: hwnd,
                        generation,
                    }),
                ));
            }
        }
        self.sync_native_configuration(cx);
    }

    // -----------------------------------------------------------------------
    // Single reused passive window presentation & hook sync
    // -----------------------------------------------------------------------

    fn present_active_surface(&mut self, bounds: DeviceBounds, cx: &mut Context<Self>) {
        if self.surface.is_some() {
            self.apply_surface_update(bounds, cx);
            return;
        }
        if self.surface_opening {
            return;
        }
        self.surface_opening = true;
        let owner = cx.entity().downgrade();
        let platform = Rc::clone(&self.platform);
        let initial_dot_size = self.settings.dot_size_px as f32;
        cx.defer(move |cx| {
            let opened = open_passive_surface(owner.clone(), platform, initial_dot_size, cx);
            let _ = owner.update(cx, |app, cx| {
                app.surface_opening = false;
                match opened {
                    Ok(surface) => {
                        app.surface = Some(surface);
                        if app.active.is_some() {
                            app.apply_surface_update(bounds, cx);
                        } else {
                            app.sync_native_configuration(cx);
                        }
                    }
                    Err(()) => {
                        warn!(
                            event = "tools.selection_dot.surface_open_failed",
                            "failed to open passive selection dot GPUI window"
                        );
                    }
                }
            });
        });
    }

    fn apply_surface_update(&mut self, bounds: DeviceBounds, cx: &mut Context<Self>) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        let Some(surface) = self.surface.as_mut() else {
            return;
        };

        let window = surface.window;
        let view = surface.view.clone();
        let stage = active.stage;
        let direction = active.direction;
        let sub_list = active.sub_list;
        let snapshot = active.snapshot.clone();
        let generation = active.generation;
        let hwnd = surface.hwnd;
        let bounds_changed = !surface.visible || surface.last_bounds != Some(bounds);
        surface.visible = true;
        surface.last_bounds = Some(bounds);

        cx.defer(move |cx| {
            view.update(cx, |view, cx| match stage {
                SurfaceStage::Dot => view.show_dot(snapshot, window, cx),
                SurfaceStage::Expanded => {
                    view.set_expanded(snapshot, direction, sub_list, window, cx)
                }
                SurfaceStage::Hidden => view.set_hidden(cx),
            });
            let _ = window.update(cx, |_, window, _| window.refresh());
        });

        if bounds_changed && hwnd != 0 {
            let _ = self.platform.send_command_with_id_correlated(
                PlatformCommand::SelectionDot(SelectionDotCommand::PrepareSurface(
                    SelectionDotSurfaceCommand {
                        window_handle: hwnd,
                        x: bounds.x,
                        y: bounds.y,
                        width: bounds.width,
                        height: bounds.height,
                        visible: true,
                        generation,
                    },
                )),
                Uuid::new_v4(),
                active.correlation_id,
            );
        }
        self.sync_native_configuration(cx);
    }

    fn sync_native_configuration(&self, _cx: &mut Context<Self>) {
        let dot_window_handle = self.surface.as_ref().map_or(0, |s| s.hwnd);
        let surface_active = self.active.is_some();
        let effective_enabled = self.settings.enabled && !self.is_temporarily_paused();
        let (summon_hotkey_modifiers, summon_hotkey_key, summon_hotkey_display) =
            if let Some(hk) = &self.settings.summon_hotkey {
                let mods = hk
                    .modifiers
                    .iter()
                    .map(|m| {
                        match m {
                            ClipboardHotKeyModifier::Control => "control",
                            ClipboardHotKeyModifier::Alt => "alt",
                            ClipboardHotKeyModifier::Shift => "shift",
                            ClipboardHotKeyModifier::Win => "win",
                        }
                        .to_owned()
                    })
                    .collect();
                (mods, hk.key.clone(), hk.display.clone())
            } else {
                (Vec::new(), String::new(), String::new())
            };
        let command = SelectionDotConfigureCommand {
            enabled: effective_enabled,
            trigger_on_drag: self.settings.trigger_on_drag,
            trigger_on_double_click: self.settings.trigger_on_double_click,
            trigger_modifier: self.settings.trigger_modifier.wire_value().into(),
            clipboard_fallback_enabled: self.settings.clipboard_fallback_enabled,
            suppress_in_fullscreen: self.settings.suppress_in_fullscreen,
            process_filter_mode: self.settings.process_filter_mode.wire_value().into(),
            excluded_processes: self.settings.excluded_processes.clone(),
            summon_hotkey_modifiers,
            summon_hotkey_key,
            summon_hotkey_display,
            dot_window_handle,
            surface_active,
        };
        let _ = self.platform.send_command(PlatformCommand::SelectionDot(
            SelectionDotCommand::Configure(command),
        ));
    }

    fn destroy_surface(&mut self, cx: &mut Context<Self>) {
        self.active = None;
        if let Some(surface) = self.surface.take() {
            let window = surface.window;
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn test_active_state(
        &self,
    ) -> Option<(u64, SurfaceStage, ExpandDirection, ExpandedSubList)> {
        self.active
            .as_ref()
            .map(|a| (a.generation, a.stage, a.direction, a.sub_list))
    }

    #[cfg(test)]
    pub(crate) fn test_surface_hwnd(&self) -> Option<i64> {
        self.surface.as_ref().map(|s| s.hwnd)
    }

    #[cfg(test)]
    pub(crate) fn test_active_snapshot(&self) -> Option<ToolbarSnapshot> {
        self.active.as_ref().map(|a| a.snapshot.clone())
    }
}

fn open_passive_surface(
    owner: WeakEntity<SelectionDotApplication>,
    platform: Rc<PlatformBridge>,
    initial_dot_size_dip: f32,
    cx: &mut gpui_kit::App,
) -> Result<PassiveSurface, ()> {
    let mut hwnd: i64 = 0;
    let mut view_slot: Option<Entity<SelectionDotView>> = None;
    let initial_size = initial_dot_size_dip.clamp(
        nxtools_core::SELECTION_DOT_MIN_SIZE_PX as f32,
        nxtools_core::SELECTION_DOT_MAX_SIZE_PX as f32,
    );
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(-32_000.0), px(-32_000.0)),
                size(px(initial_size), px(initial_size)),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            show: false,
            focus: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("NxTools.SelectionDot".into()),
            inactive_frame_interval: None,
            ..Default::default()
        },
        |window, cx| {
            window.set_window_title("NxTools.SelectionDot");
            hwnd = crate::ui::native_window_handle(window).unwrap_or_default();
            #[cfg(test)]
            if hwnd == 0 {
                static NEXT_DOT_HWND: std::sync::atomic::AtomicI64 =
                    std::sync::atomic::AtomicI64::new(7000);
                hwnd = NEXT_DOT_HWND.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let content = cx.new(|_| SelectionDotView::new(owner));
            view_slot = Some(content.clone());
            cx.new(|cx| crate::ui::popup_surface::root(content, window, cx))
        },
    );
    match (opened, view_slot) {
        (Ok(window), Some(view)) if hwnd != 0 => {
            let handle: AnyWindowHandle = window.into();
            #[cfg(test)]
            crate::ui::material::runtime::set_test_window_handle(handle, hwnd, cx);
            crate::ui::material::runtime::watch(
                handle,
                platform,
                hwnd,
                nxtools_protocol::window_material::MaterialSurface::Transient,
                cx,
            );
            Ok(PassiveSurface {
                window: handle,
                view,
                hwnd,
                visible: false,
                last_bounds: None,
            })
        }
        (Ok(window), _) => {
            let _ = window.update(cx, |_, window, _| window.remove_window());
            Err(())
        }
        _ => Err(()),
    }
}
