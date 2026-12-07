//! Application state owner for the standalone blue-light filter:
//! locked config persistence, wall-clock schedule evaluation, live slider coalescing,
//! non-persistent 1-hour pause countdown, and PlatformHost command/event synchronization.

use std::{
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{App, Context};
use nxtools_core::{
    AppConfig, BLUE_LIGHT_MAX_KELVIN, BLUE_LIGHT_MIN_KELVIN, BlueLightFilterMode,
    BlueLightFilterSettings,
};
use nxtools_ipc::{PlatformBridge, PlatformNotification};
use nxtools_protocol::blue_light_filter::{
    BlueLightFilterApplyCommand, BlueLightFilterBackendKind, BlueLightFilterCommand,
    BlueLightFilterEvent, BlueLightFilterNativeState,
};
use nxtools_protocol::{PlatformCommand, PlatformEvent};
use uuid::Uuid;

use super::schedule::{SchedulePhase, evaluate_schedule, local_minutes_of_day};

pub(crate) const TEMP_PAUSE_DURATION: Duration = Duration::from_secs(60 * 60);
const LIVE_PREVIEW_MIN_INTERVAL: Duration = Duration::from_millis(33);
const SMOOTH_TRANSITION_MS: u32 = 400;
const FAST_TICK_INTERVAL: Duration = Duration::from_secs(15);
const STEADY_SCHEDULE_TICK_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BlueLightFilterStatus {
    pub(crate) enabled: bool,
    pub(crate) mode: BlueLightFilterMode,
    pub(crate) effective_kelvin: u16,
    pub(crate) schedule_phase: SchedulePhase,
    pub(crate) paused_remaining_minutes: Option<u32>,
    pub(crate) native_state: BlueLightFilterNativeState,
    pub(crate) backend: BlueLightFilterBackendKind,
    pub(crate) fullscreen_suppressed: bool,
    pub(crate) fallback_notice: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) busy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewTarget {
    Manual,
    Day,
    Night,
}

pub(crate) struct BlueLightFilterApplication {
    platform: Rc<PlatformBridge>,
    settings: BlueLightFilterSettings,
    config_path: PathBuf,
    paused_until: Option<Instant>,
    live_preview: Option<(PreviewTarget, u16)>,
    last_sent_apply: Option<(bool, u16, bool)>,
    last_live_send_at: Option<Instant>,
    pending_apply_command: Option<Uuid>,
    native_state: BlueLightFilterNativeState,
    backend: BlueLightFilterBackendKind,
    fullscreen_suppressed: bool,
    fallback_notice: Option<String>,
    saving: Option<Uuid>,
    pending_save: Option<BlueLightFilterSettings>,
    error: Option<String>,
    tick_generation: u64,
    #[cfg(test)]
    now_minutes_override: Option<f32>,
}

impl BlueLightFilterApplication {
    pub(crate) fn new(
        platform: Rc<PlatformBridge>,
        config: AppConfig,
        config_path: PathBuf,
    ) -> Self {
        Self {
            platform,
            settings: config.blue_light_filter,
            config_path,
            paused_until: None,
            live_preview: None,
            last_sent_apply: None,
            last_live_send_at: None,
            pending_apply_command: None,
            native_state: BlueLightFilterNativeState::Inactive,
            backend: BlueLightFilterBackendKind::None,
            fullscreen_suppressed: false,
            fallback_notice: None,
            saving: None,
            pending_save: None,
            error: None,
            tick_generation: 0,
            #[cfg(test)]
            now_minutes_override: None,
        }
    }

    pub(crate) fn settings(&self) -> &BlueLightFilterSettings {
        &self.settings
    }

    pub(crate) fn status(&self) -> BlueLightFilterStatus {
        let now_instant = Instant::now();
        let paused_remaining_minutes = self.paused_until.and_then(|deadline| {
            let rem = deadline.checked_duration_since(now_instant)?;
            if rem.is_zero() {
                None
            } else {
                Some(rem.as_secs().div_ceil(60).max(1) as u32)
            }
        });
        let snapshot = evaluate_schedule(&self.settings, self.current_minutes_of_day());
        let effective_kelvin = if !self.settings.enabled
            || paused_remaining_minutes.is_some()
            || self.fullscreen_suppressed
        {
            BLUE_LIGHT_MAX_KELVIN
        } else if let Some(preview_k) = self.active_preview_kelvin(snapshot.phase) {
            preview_k
        } else {
            snapshot.target_kelvin
        };

        BlueLightFilterStatus {
            enabled: self.settings.enabled,
            mode: self.settings.mode,
            effective_kelvin,
            schedule_phase: snapshot.phase,
            paused_remaining_minutes,
            native_state: self.native_state,
            backend: self.backend,
            fullscreen_suppressed: self.fullscreen_suppressed,
            fallback_notice: self.fallback_notice.clone(),
            error: self.error.clone(),
            busy: self.saving.is_some(),
        }
    }

    pub(crate) fn start(&mut self, cx: &mut Context<Self>) {
        if self.settings.enabled {
            self.sync_native_state(self.default_transition_ms(cx), false, cx);
            self.refresh_tick_loop(cx);
        }
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.enabled == enabled {
            return;
        }
        let mut next = self.settings.clone();
        next.enabled = enabled;
        if !enabled {
            self.paused_until = None;
            self.live_preview = None;
            self.fullscreen_suppressed = false;
            self.fallback_notice = None;
        }
        self.commit_settings(next, cx);
    }

    pub(crate) fn pause_one_hour(&mut self, cx: &mut Context<Self>) {
        if !self.settings.enabled {
            return;
        }
        let correlation = Uuid::new_v4();
        self.paused_until = Some(Instant::now() + TEMP_PAUSE_DURATION);
        self.live_preview = None;
        self.fullscreen_suppressed = false;
        tracing::info!(
            event = "blue_light.pause.started",
            correlation_id = %correlation,
            duration_secs = TEMP_PAUSE_DURATION.as_secs(),
            "temporarily paused blue-light filter"
        );
        self.sync_native_state(0, true, cx);
        self.refresh_tick_loop(cx);
        cx.notify();
    }

    pub(crate) fn resume_from_pause(&mut self, cx: &mut Context<Self>) {
        if self.paused_until.take().is_none() {
            return;
        }
        let correlation = Uuid::new_v4();
        tracing::info!(
            event = "blue_light.pause.resumed",
            correlation_id = %correlation,
            "resumed blue-light filter from temporary pause"
        );
        self.sync_native_state(self.default_transition_ms(cx), true, cx);
        self.refresh_tick_loop(cx);
        cx.notify();
    }

    /// Coalesced live slider drag preview: updates screen immediately with `transition_ms = 0`
    /// without persisting to disk until `SliderEvent::Release` calls `commit_settings`.
    pub(crate) fn preview_kelvin(
        &mut self,
        target: PreviewTarget,
        kelvin: u16,
        cx: &mut Context<Self>,
    ) {
        let clamped = kelvin.clamp(BLUE_LIGHT_MIN_KELVIN, BLUE_LIGHT_MAX_KELVIN);
        self.live_preview = Some((target, clamped));

        if !self.settings.enabled || self.is_temporarily_paused(Instant::now()) {
            cx.notify();
            return;
        }

        let now = Instant::now();
        if let Some(last) = self.last_live_send_at
            && now.duration_since(last) < LIVE_PREVIEW_MIN_INTERVAL
        {
            cx.notify();
            return;
        }
        self.last_live_send_at = Some(now);
        self.sync_native_state(0, false, cx);
        cx.notify();
    }

    pub(crate) fn commit_settings(
        &mut self,
        mut desired: BlueLightFilterSettings,
        cx: &mut Context<Self>,
    ) {
        self.live_preview = None;
        desired.normalize();
        if let Err(message) = desired.validate() {
            self.error = Some(message);
            cx.notify();
            return;
        }

        if !desired.enabled {
            self.paused_until = None;
            self.fullscreen_suppressed = false;
            self.fallback_notice = None;
        }

        let correlation = Uuid::new_v4();
        // Optimistically update in-memory settings & apply immediately so the UI and screen feel instant.
        self.settings = desired.clone();
        self.error = None;
        self.sync_native_state(self.default_transition_ms(cx), false, cx);
        self.refresh_tick_loop(cx);

        if self.saving.is_some() {
            // Coalesce rapid edits into one trailing save rather than rejecting user clicks.
            self.pending_save = Some(desired);
            cx.notify();
            return;
        }

        self.spawn_save(desired, correlation, cx);
    }

    fn spawn_save(
        &mut self,
        desired: BlueLightFilterSettings,
        correlation: Uuid,
        cx: &mut Context<Self>,
    ) {
        let config_path = self.config_path.clone();
        let started = Instant::now();
        self.saving = Some(correlation);
        cx.notify();

        tracing::info!(
            event = "blue_light.configure.started",
            correlation_id = %correlation,
            enabled = desired.enabled,
            mode = ?desired.mode,
            manual_kelvin = desired.manual_kelvin,
            day_kelvin = desired.day_kelvin,
            night_kelvin = desired.night_kelvin,
            suppress_in_fullscreen = desired.suppress_in_fullscreen,
            "persisting blue-light filter settings"
        );

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    AppConfig::update_blue_light_filter_settings(&config_path, desired)
                })
                .await;

            let _ = this.update(cx, |owner, cx| {
                if owner.saving != Some(correlation) {
                    return;
                }
                owner.saving = None;
                let elapsed_ms = started.elapsed().as_millis() as u64;
                match result {
                    Ok(config) => {
                        tracing::info!(
                            event = "blue_light.configure.completed",
                            correlation_id = %correlation,
                            elapsed_ms,
                            success = true,
                            "saved blue-light filter settings"
                        );
                        if owner.pending_save.is_none() {
                            owner.settings = config.blue_light_filter;
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            event = "blue_light.configure.completed",
                            correlation_id = %correlation,
                            elapsed_ms,
                            success = false,
                            error = %err,
                            "failed to persist blue-light filter settings"
                        );
                        owner.error = Some("防蓝光配置保存失败，请检查配置文件后重试。".into());
                    }
                }

                if let Some(next_pending) = owner.pending_save.take() {
                    owner.spawn_save(next_pending, Uuid::new_v4(), cx);
                } else {
                    owner.sync_native_state(owner.default_transition_ms(cx), false, cx);
                    owner.refresh_tick_loop(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn handle(&mut self, notification: PlatformNotification, cx: &mut Context<Self>) {
        match notification {
            PlatformNotification::Connected => {
                self.last_sent_apply = None;
                if self.settings.enabled {
                    self.sync_native_state(0, true, cx);
                    self.refresh_tick_loop(cx);
                }
                cx.notify();
            }
            PlatformNotification::Disconnected { .. } => {
                self.last_sent_apply = None;
                self.pending_apply_command = None;
                self.native_state = BlueLightFilterNativeState::Inactive;
                self.fullscreen_suppressed = false;
                cx.notify();
            }
            PlatformNotification::CommandResult {
                correlation_id,
                result,
            } => {
                if self.pending_apply_command == Some(correlation_id) {
                    self.pending_apply_command = None;
                    if !result.success {
                        self.error = Some(match result.native_error_code {
                            Some(code) if code != 0 => {
                                format!("屏幕色温应用失败（Windows 错误码 {code}），请重试。")
                            }
                            _ => "屏幕色温应用失败，当前环境可能不支持显示色彩接口。".into(),
                        });
                        cx.notify();
                    }
                }
            }
            PlatformNotification::Event(PlatformEvent::BlueLightFilter(event)) => {
                self.handle_native_event(event, cx);
            }
            _ => {}
        }
    }

    fn handle_native_event(&mut self, event: BlueLightFilterEvent, cx: &mut Context<Self>) {
        self.native_state = event.state;
        self.backend = event.backend;
        self.fullscreen_suppressed = event.fullscreen_suppressed;
        if event.backend == BlueLightFilterBackendKind::GdiGamma
            && event.reason.as_deref() == Some("magnification_fallback_gdi")
        {
            self.fallback_notice = Some(
                "当前环境已自动切换为 GDI Gamma 色温兼容模式；若开启了系统 HDR 或过暖色温，部分显卡驱动可能自动限制幅度。"
                    .into(),
            );
        } else if event.state == BlueLightFilterNativeState::Inactive
            || event.backend == BlueLightFilterBackendKind::Magnification
        {
            self.fallback_notice = None;
        }

        if event.state == BlueLightFilterNativeState::Failed {
            self.error = Some(match event.native_error_code {
                Some(code) if code != 0 => {
                    format!("Windows 显示色温引擎返回错误（错误码 {code}）。")
                }
                _ => "Windows 显示色温引擎未能应用色温，请检查显示器状态后重试。".into(),
            });
        } else if event.state == BlueLightFilterNativeState::Applied {
            // Clear stale native apply error once display confirms success.
            if self.saving.is_none() {
                self.error = None;
            }
        }
        if event.reason.as_deref() == Some("power_resume") {
            tracing::info!(
                event = "blue_light.power_resume.reevaluate",
                enabled = self.settings.enabled,
                "re-evaluating blue-light schedule after system power resume"
            );
            if self.settings.enabled {
                let expired = self.check_pause_expired(Instant::now());
                let transition_ms = if expired {
                    self.default_transition_ms(cx)
                } else {
                    0
                };
                self.sync_native_state(transition_ms, true, cx);
                self.refresh_tick_loop(cx);
            }
        }
        cx.notify();
    }

    fn sync_native_state(&mut self, transition_ms: u32, force: bool, _cx: &mut Context<Self>) {
        let now = Instant::now();
        if self.check_pause_expired(now) {
            tracing::info!(
                event = "blue_light.pause.expired",
                "temporary 1-hour blue-light pause expired"
            );
        }

        let paused = self.is_temporarily_paused(now);
        let active = self.settings.enabled && !paused;
        let snapshot = evaluate_schedule(&self.settings, self.current_minutes_of_day());
        let target_kelvin = if !active {
            BLUE_LIGHT_MAX_KELVIN
        } else if let Some(preview_k) = self.active_preview_kelvin(snapshot.phase) {
            preview_k
        } else {
            snapshot.target_kelvin
        };
        let suppress = self.settings.suppress_in_fullscreen;

        let desired_tuple = (active, target_kelvin, suppress);
        if !force && self.last_sent_apply == Some(desired_tuple) {
            return;
        }

        if !self.platform.is_connected() {
            return;
        }

        let correlation = Uuid::new_v4();
        let command = BlueLightFilterApplyCommand {
            active,
            kelvin: target_kelvin,
            transition_ms: if active { transition_ms } else { 0 },
            suppress_in_fullscreen: suppress,
        };
        if self
            .platform
            .send_command_with_id_correlated(
                PlatformCommand::BlueLightFilter(BlueLightFilterCommand::Apply(command)),
                correlation,
                correlation,
            )
            .is_ok()
        {
            self.last_sent_apply = Some(desired_tuple);
            self.pending_apply_command = Some(correlation);
        }
    }

    fn refresh_tick_loop(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let paused = self.is_temporarily_paused(now);
        let needs_tick = self.settings.enabled
            && (paused || self.settings.mode == BlueLightFilterMode::Scheduled);

        self.tick_generation = self.tick_generation.wrapping_add(1);
        if !needs_tick {
            return;
        }

        let generation = self.tick_generation;
        let interval = if paused
            || evaluate_schedule(&self.settings, self.current_minutes_of_day())
                .phase
                .is_transitioning()
        {
            FAST_TICK_INTERVAL
        } else {
            STEADY_SCHEDULE_TICK_INTERVAL
        };

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(interval).await;
            let _ = this.update(cx, |owner, cx| {
                if owner.tick_generation != generation {
                    return;
                }
                owner.on_periodic_tick(cx);
            });
        })
        .detach();
    }

    fn on_periodic_tick(&mut self, cx: &mut Context<Self>) {
        if !self.settings.enabled {
            return;
        }
        let expired = self.check_pause_expired(Instant::now());
        let transition_ms = if expired {
            self.default_transition_ms(cx)
        } else {
            0
        };
        self.sync_native_state(transition_ms, expired, cx);
        self.refresh_tick_loop(cx);
        cx.notify();
    }

    fn check_pause_expired(&mut self, now: Instant) -> bool {
        if let Some(deadline) = self.paused_until
            && now >= deadline
        {
            self.paused_until = None;
            return true;
        }
        false
    }

    fn is_temporarily_paused(&self, now: Instant) -> bool {
        self.paused_until.is_some_and(|deadline| now < deadline)
    }

    fn active_preview_kelvin(&self, phase: SchedulePhase) -> Option<u16> {
        let (target, kelvin) = self.live_preview?;
        match (self.settings.mode, target, phase) {
            (BlueLightFilterMode::Manual, PreviewTarget::Manual, _) => Some(kelvin),
            (
                BlueLightFilterMode::Scheduled,
                PreviewTarget::Day,
                SchedulePhase::Day | SchedulePhase::TransitioningToDay,
            ) => Some(kelvin),
            (
                BlueLightFilterMode::Scheduled,
                PreviewTarget::Night,
                SchedulePhase::Night | SchedulePhase::TransitioningToNight,
            ) => Some(kelvin),
            _ => None,
        }
    }

    fn current_minutes_of_day(&self) -> f32 {
        #[cfg(test)]
        if let Some(override_minutes) = self.now_minutes_override {
            return override_minutes;
        }
        local_minutes_of_day()
    }

    fn default_transition_ms(&self, cx: &App) -> u32 {
        if crate::ui::motion::reduced_motion(cx) {
            0
        } else {
            SMOOTH_TRANSITION_MS
        }
    }

    #[cfg(test)]
    pub(crate) fn set_clock_for_test(&mut self, minutes_of_day: f32) {
        self.now_minutes_override = Some(minutes_of_day);
    }

    #[cfg(test)]
    pub(crate) fn expire_pause_for_test(&mut self, cx: &mut Context<Self>) {
        self.paused_until = Some(Instant::now() - Duration::from_secs(1));
        self.on_periodic_tick(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext as _, TestAppContext};
    use nxtools_protocol::{Message, PlatformCommandResult};

    fn harness(
        cx: &mut TestAppContext,
        initial: BlueLightFilterSettings,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        nxtools_ipc::PlatformServerEndpoint,
        gpui_kit::Entity<BlueLightFilterApplication>,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().expect("temp dir");
        let config_path = dir.path().join("config.json");
        let mut config = AppConfig {
            blue_light_filter: initial,
            ..Default::default()
        };
        config.markdown_reader.enabled = true;
        config.save_to(&config_path).expect("seed config");

        let (bridge, endpoint) = nxtools_ipc::platform_bridge(64);
        endpoint.set_connected_for_contract_test(true);
        let owner = cx
            .new(|_| BlueLightFilterApplication::new(Rc::new(bridge), config, config_path.clone()));
        (dir, config_path, endpoint, owner)
    }

    fn drain_apply_commands(
        endpoint: &nxtools_ipc::PlatformServerEndpoint,
    ) -> Vec<(Uuid, BlueLightFilterApplyCommand)> {
        let mut commands = Vec::new();
        while let Ok(env) = endpoint.try_receive_command_for_contract_test() {
            if let Message::PlatformCommand(PlatformCommand::BlueLightFilter(
                BlueLightFilterCommand::Apply(cmd),
            )) = env.message
            {
                commands.push((env.id, cmd));
            }
        }
        commands
    }

    #[gpui::test]
    fn enable_preview_commit_and_non_persistent_pause_lifecycle(cx: &mut TestAppContext) {
        let (_dir, config_path, endpoint, owner) = harness(cx, BlueLightFilterSettings::default());

        // Disabled by default -> start sends nothing.
        owner.update(cx, |app, cx| app.start(cx));
        assert!(drain_apply_commands(&endpoint).is_empty());

        // Enable -> sends active=true 3600K and persists without clobbering markdown_reader.
        owner.update(cx, |app, cx| app.set_enabled(true, cx));
        cx.run_until_parked();
        let cmds = drain_apply_commands(&endpoint);
        assert_eq!(cmds.len(), 1);
        assert!(cmds[0].1.active);
        assert_eq!(cmds[0].1.kelvin, 3600);
        assert!(cmds[0].1.suppress_in_fullscreen);

        let saved = AppConfig::load_from(&config_path).expect("reload");
        assert!(saved.blue_light_filter.enabled);
        assert!(saved.markdown_reader.enabled);

        // Live drag preview -> immediate transition_ms=0 apply, does NOT touch disk yet.
        owner.update(cx, |app, cx| {
            app.preview_kelvin(PreviewTarget::Manual, 2800, cx)
        });
        let preview_cmds = drain_apply_commands(&endpoint);
        assert_eq!(preview_cmds.len(), 1);
        assert_eq!(preview_cmds[0].1.kelvin, 2800);
        assert_eq!(preview_cmds[0].1.transition_ms, 0);
        assert_eq!(
            AppConfig::load_from(&config_path)
                .expect("reload")
                .blue_light_filter
                .manual_kelvin,
            3600
        );

        // Commit on release persists 2800K.
        owner.update(cx, |app, cx| {
            let mut next = app.settings().clone();
            next.manual_kelvin = 2800;
            app.commit_settings(next, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            AppConfig::load_from(&config_path)
                .expect("reload")
                .blue_light_filter
                .manual_kelvin,
            2800
        );

        // 1-hour runtime pause sends active=false 6500K and does NOT persist disabled.
        owner.update(cx, |app, cx| app.pause_one_hour(cx));
        let pause_cmds = drain_apply_commands(&endpoint);
        assert_eq!(pause_cmds.len(), 1);
        assert!(!pause_cmds[0].1.active);
        assert_eq!(pause_cmds[0].1.kelvin, 6500);
        let status = owner.read_with(cx, |app, _| app.status());
        assert!(status.paused_remaining_minutes.is_some());
        assert_eq!(status.effective_kelvin, 6500);
        assert!(
            AppConfig::load_from(&config_path)
                .expect("reload")
                .blue_light_filter
                .enabled
        );

        // Pause expiration resumes 2800K automatically.
        owner.update(cx, |app, cx| app.expire_pause_for_test(cx));
        let resume_cmds = drain_apply_commands(&endpoint);
        assert_eq!(resume_cmds.len(), 1);
        assert!(resume_cmds[0].1.active);
        assert_eq!(resume_cmds[0].1.kelvin, 2800);
    }

    #[gpui::test]
    fn scheduled_mode_reconnect_and_native_events_update_status(cx: &mut TestAppContext) {
        let initial = BlueLightFilterSettings {
            enabled: true,
            mode: BlueLightFilterMode::Scheduled,
            day_kelvin: 6500,
            night_kelvin: 3500,
            night_start_minutes: 22 * 60,
            night_end_minutes: 7 * 60,
            transition_minutes: 30,
            suppress_in_fullscreen: true,
            ..Default::default()
        };
        let (_dir, _path, endpoint, owner) = harness(cx, initial);

        // At 22:15 -> halfway through 30-min transition -> 5000K.
        owner.update(cx, |app, cx| {
            app.set_clock_for_test(22.0 * 60.0 + 15.0);
            app.start(cx);
        });
        let cmds = drain_apply_commands(&endpoint);
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].1.kelvin, 5000);

        // Reconnect resyncs current desired state.
        owner.update(cx, |app, cx| {
            app.handle(
                PlatformNotification::Disconnected {
                    generation: 1,
                    pending_command_ids: Vec::new(),
                },
                cx,
            );
            app.handle(PlatformNotification::Connected, cx);
        });
        let resync = drain_apply_commands(&endpoint);
        assert_eq!(resync.len(), 1);
        assert_eq!(resync[0].1.kelvin, 5000);

        // Native fullscreen suppression & GDI fallback notice propagate cleanly.
        owner.update(cx, |app, cx| {
            app.handle(
                PlatformNotification::Event(PlatformEvent::BlueLightFilter(BlueLightFilterEvent {
                    state: BlueLightFilterNativeState::PausedFullscreen,
                    backend: BlueLightFilterBackendKind::GdiGamma,
                    applied_kelvin: 6500,
                    fullscreen_suppressed: true,
                    reason: Some("magnification_fallback_gdi".into()),
                    native_error_code: None,
                })),
                cx,
            );
        });
        let st = owner.read_with(cx, |app, _| app.status());
        assert!(st.fullscreen_suppressed);
        assert_eq!(st.effective_kelvin, 6500);
        assert!(st.fallback_notice.is_some());

        // Failed command result surfaces typed native error without wiping saved config.
        let (last_id, _) = resync[0];
        owner.update(cx, |app, cx| {
            app.handle(
                PlatformNotification::CommandResult {
                    correlation_id: last_id,
                    result: PlatformCommandResult {
                        success: false,
                        error: Some("failed".into()),
                        native_error_code: Some(5),
                        data: None,
                    },
                },
                cx,
            );
        });
        let st_err = owner.read_with(cx, |app, _| app.status());
        assert!(st_err.error.as_deref().is_some_and(|e| e.contains('5')));
    }

    #[gpui::test]
    fn power_resume_event_immediately_reevaluates_schedule_without_waiting_for_poll(
        cx: &mut TestAppContext,
    ) {
        let initial = BlueLightFilterSettings {
            enabled: true,
            mode: BlueLightFilterMode::Scheduled,
            day_kelvin: 6500,
            night_kelvin: 3200,
            night_start_minutes: 22 * 60,
            night_end_minutes: 7 * 60,
            transition_minutes: 30,
            suppress_in_fullscreen: true,
            ..Default::default()
        };
        let (_dir, _path, endpoint, owner) = harness(cx, initial);

        // Sleep starts at 23:00 -> night temperature 3200 K.
        owner.update(cx, |app, cx| {
            app.set_clock_for_test(23.0 * 60.0);
            app.start(cx);
        });
        let night_cmds = drain_apply_commands(&endpoint);
        assert_eq!(night_cmds.len(), 1);
        assert_eq!(night_cmds[0].1.kelvin, 3200);

        // Machine wakes next morning at 09:00 and PlatformHost emits power_resume.
        owner.update(cx, |app, cx| {
            app.set_clock_for_test(9.0 * 60.0);
            app.handle(
                PlatformNotification::Event(PlatformEvent::BlueLightFilter(BlueLightFilterEvent {
                    state: BlueLightFilterNativeState::Applied,
                    backend: BlueLightFilterBackendKind::GdiGamma,
                    applied_kelvin: 3200,
                    fullscreen_suppressed: false,
                    reason: Some("power_resume".into()),
                    native_error_code: None,
                })),
                cx,
            );
        });
        let resume_cmds = drain_apply_commands(&endpoint);
        assert_eq!(resume_cmds.len(), 1);
        assert!(resume_cmds[0].1.active);
        assert_eq!(resume_cmds[0].1.kelvin, 6500);
        assert_eq!(resume_cmds[0].1.transition_ms, 0);
    }
}
