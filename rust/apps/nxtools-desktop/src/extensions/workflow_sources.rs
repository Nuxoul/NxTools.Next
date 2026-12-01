//! Private native text reads for admitted built-in workflows.
use super::{ExtensionApplication, feature_adapters::UiHostCall, ui_host::respond};
use gpui_kit::{Context, Task};
use nxtools_extensions::{HostReply, InvocationIdentity, workflow::WorkflowTextSource};
use nxtools_ipc::{PlatformBridgeError, PlatformNotification, unix_time_ms};
use nxtools_protocol::{ForegroundContext, PlatformCommand, PlatformCommandResult, PlatformEvent};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::watch;
use tracing::info;
use uuid::Uuid;

const READ_CAPACITY: usize = 4;
// The native readers time out after two seconds. Allow delivery of that terminal before
// expiring the Desktop receipt if the host or transport fails to answer.
const READ_DEADLINE: Duration = Duration::from_secs(5);
const SUMMON_MAX_AGE_MS: i64 = 2_000;

#[derive(Default)]
pub(super) struct WorkflowSources {
    latest_external: Option<SelectionTarget>,
    targets: HashMap<Uuid, Option<SelectionTarget>>,
    pending: HashMap<Uuid, PendingRead>,
}

impl WorkflowSources {
    pub(super) fn freeze_target(&mut self, run: Uuid) {
        self.targets.insert(run, self.latest_external);
    }

    pub(super) fn retire_target(&mut self, run: Uuid) {
        self.targets.remove(&run);
    }
}

#[derive(Clone, Copy)]
struct SelectionTarget {
    root: isize,
    focus: isize,
    process: u32,
}

impl SelectionTarget {
    fn capture(context: &ForegroundContext) -> Option<Self> {
        let name = context
            .process_name
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default();
        let name = name.strip_suffix(".exe").unwrap_or(name);
        // IME foreground windows are transient, not the user's external selection owner.
        if context.window_handle == 0
            || context.focus_window_handle == 0
            || context.process_id == 0
            || context.process_id == std::process::id()
            || ["textinputhost", "ctfmon"]
                .iter()
                .any(|host| name.eq_ignore_ascii_case(host))
        {
            return None;
        }
        Some(Self {
            root: isize::try_from(context.window_handle).ok()?,
            focus: isize::try_from(context.focus_window_handle).ok()?,
            process: context.process_id,
        })
    }
}

struct PendingRead {
    identity: InvocationIdentity,
    root_id: Uuid,
    source: WorkflowTextSource,
    cancellation: watch::Receiver<bool>,
    reply: async_channel::Sender<HostReply>,
    started: Instant,
    _deadline: Task<()>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadText {
    source: WorkflowTextSource,
}

#[derive(Deserialize)]
struct SelectionText {
    text: String,
    source_url: Option<String>,
}

impl ExtensionApplication {
    pub(super) fn handle_workflow_source_notification(
        &mut self,
        notification: &PlatformNotification,
        cx: &mut Context<Self>,
    ) -> bool {
        // Summon events carry the target sampled before NxTools takes focus. Prefer that
        // exact snapshot to an earlier foreground observation; later eligible observations
        // update only the next run, never a target already frozen at admission.
        let external = match notification {
            PlatformNotification::Event(PlatformEvent::ForegroundChanged(context)) => Some(context),
            PlatformNotification::Event(PlatformEvent::ClipboardPanelRequested(request))
                if unix_time_ms().saturating_sub(request.requested_at_unix_ms)
                    <= SUMMON_MAX_AGE_MS =>
            {
                Some(&request.target)
            }
            PlatformNotification::Event(PlatformEvent::QuickLaunchPanelRequested(request))
                if unix_time_ms().saturating_sub(request.requested_at_unix_ms)
                    <= SUMMON_MAX_AGE_MS =>
            {
                Some(&request.target)
            }
            PlatformNotification::CommandResult {
                correlation_id,
                result,
            } => {
                return self.finish_workflow_source(*correlation_id, Ok(result), cx);
            }
            PlatformNotification::Disconnected { .. } => {
                self.workflow_sources.latest_external = None;
                for target in self.workflow_sources.targets.values_mut() {
                    *target = None;
                }
                let ids: Vec<_> = self.workflow_sources.pending.keys().copied().collect();
                for id in ids {
                    self.finish_workflow_source(id, Err("disconnected"), cx);
                }
                None
            }
            _ => None,
        };
        if let Some(target) = external.and_then(SelectionTarget::capture) {
            self.workflow_sources.latest_external = Some(target);
        }
        false
    }

    pub(super) fn begin_workflow_source(&mut self, call: UiHostCall, cx: &mut Context<Self>) {
        if !self.workflow_source_builtin(&call.identity) {
            respond(call.reply, HostReply::error("unsupported"), cx);
            return;
        }
        let Ok(ReadText { source }) = serde_json::from_value(call.params) else {
            respond(call.reply, HostReply::error("invalid_params"), cx);
            return;
        };
        if *call.cancellation.borrow() || !self.workflow_source_current(&call.identity, source) {
            respond(call.reply, HostReply::error("stale_or_cancelled"), cx);
            return;
        }
        let command = match source {
            WorkflowTextSource::CurrentClipboard => PlatformCommand::ReadClipboardText,
            WorkflowTextSource::ForegroundSelection => {
                let Some(target) = self
                    .workflow_sources
                    .targets
                    .get(&call.identity.correlation_id)
                    .copied()
                    .flatten()
                else {
                    respond(call.reply, HostReply::error("target_unavailable"), cx);
                    return;
                };
                PlatformCommand::ReadSelectedText {
                    target_window: target.root,
                    focus_window: target.focus,
                    target_process_id: target.process,
                }
            }
            WorkflowTextSource::InputHistory => {
                respond(call.reply, HostReply::error("unsupported"), cx);
                return;
            }
        };
        let Some(platform) = self.platform.clone() else {
            respond(call.reply, HostReply::error("ui_unavailable"), cx);
            return;
        };
        if self.workflow_sources.pending.len() >= READ_CAPACITY {
            respond(call.reply, HostReply::error("busy"), cx);
            return;
        }
        let command_id = Uuid::new_v4();
        let root_id = call.causality.root_id;
        let run_id = call.identity.run_id;
        let started = Instant::now();
        let deadline = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READ_DEADLINE).await;
            let _ = this.update(cx, |app, cx| {
                app.finish_workflow_source(command_id, Err("native_timeout"), cx);
            });
        });
        self.workflow_sources.pending.insert(
            command_id,
            PendingRead {
                identity: call.identity,
                root_id,
                source,
                cancellation: call.cancellation,
                reply: call.reply,
                started,
                _deadline: deadline,
            },
        );
        info!(event = "extension.workflow.source.accepted", %command_id, %root_id, %run_id, ?source);
        match platform.send_command_with_id_correlated(command, command_id, root_id) {
            Ok(_) => {
                info!(event = "extension.workflow.source.started", %command_id, %root_id, %run_id, ?source, elapsed_ms = started.elapsed().as_millis())
            }
            Err(error) => {
                let code = match error {
                    PlatformBridgeError::Busy | PlatformBridgeError::DuplicateCommandId => "busy",
                    PlatformBridgeError::Disconnected => "disconnected",
                };
                self.finish_workflow_source(command_id, Err(code), cx);
            }
        }
    }

    fn workflow_source_builtin(&self, identity: &InvocationIdentity) -> bool {
        self.workflow_trials
            .get(&identity.correlation_id)
            .is_some_and(|lease| lease.identity == *identity && !lease.role.calculates())
            || self
                .saved_workflow_source_role(identity)
                .is_some_and(|role| !role.calculates())
    }

    fn saved_workflow_source_role(
        &self,
        identity: &InvocationIdentity,
    ) -> Option<nxtools_extensions::workflow::WorkflowRole> {
        let package = self.packages.packages.iter().find(|package| {
            package.enabled
                && package.manifest.id == identity.package_id
                && package.content_hash == identity.content_hash
        })?;
        let handler = package
            .manifest
            .handlers
            .iter()
            .find(|handler| handler.id == identity.handler_id)?;
        super::service::builtin_workflow_role(package, handler)
    }

    fn workflow_source_current(
        &self,
        identity: &InvocationIdentity,
        source: WorkflowTextSource,
    ) -> bool {
        // Automatic events may actively read the current clipboard, but never inherit the
        // external selection target frozen by an explicit manual/trial owner.
        if source == WorkflowTextSource::CurrentClipboard
            && self
                .saved_workflow_source_role(identity)
                .is_some_and(|role| {
                    role.is_download_event()
                        || role == nxtools_extensions::workflow::WorkflowRole::ClipboardCommitted
                })
        {
            return true;
        }
        let id = &identity.correlation_id;
        self.workflow_sources.targets.contains_key(id)
            && self
                .pending_manual
                .get(id)
                .is_some_and(|(package, cancel)| {
                    package == &identity.package_id && !*cancel.borrow()
                })
            && if self.workflow_trials.contains_key(id) {
                self.trial_accepts(identity)
            } else {
                self.saved_workflow_source_is_current(identity)
            }
    }

    fn finish_workflow_source(
        &mut self,
        command_id: Uuid,
        result: Result<&PlatformCommandResult, &'static str>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pending) = self.workflow_sources.pending.remove(&command_id) else {
            return false;
        };
        let native_error_code = result.ok().and_then(|result| result.native_error_code);
        let elapsed = pending.started.elapsed();
        let outcome = if *pending.cancellation.borrow()
            || !self.workflow_source_builtin(&pending.identity)
            || !self.workflow_source_current(&pending.identity, pending.source)
        {
            HostReply::error("cancelled")
        } else if result.is_ok() && elapsed >= READ_DEADLINE {
            HostReply::error("native_timeout")
        } else {
            match result {
                Ok(result) => parse_result(pending.source, result),
                Err(code) => HostReply::error(code),
            }
        };
        info!(event = "extension.workflow.source.terminal", %command_id, root_id = %pending.root_id,
            run_id = %pending.identity.run_id, source = ?pending.source, success = outcome.success,
            reason = outcome.value["code"].as_str(), text_bytes = outcome.value["text"].as_str().map_or(0, str::len),
            ?native_error_code, elapsed_ms = elapsed.as_millis());
        respond(pending.reply, outcome, cx);
        true
    }
}

fn parse_result(source: WorkflowTextSource, result: &PlatformCommandResult) -> HostReply {
    if !result.success {
        let code = match (source, result.error.as_deref()) {
            (WorkflowTextSource::CurrentClipboard, Some("clipboard_unavailable")) => {
                "clipboard_unavailable"
            }
            (WorkflowTextSource::CurrentClipboard, Some("clipboard_text_too_large")) => {
                "clipboard_text_too_large"
            }
            (WorkflowTextSource::ForegroundSelection, Some("target_unavailable")) => {
                "target_unavailable"
            }
            (WorkflowTextSource::ForegroundSelection, Some("selection_empty")) => "selection_empty",
            (WorkflowTextSource::ForegroundSelection, Some("selection_unsupported")) => {
                "selection_unsupported"
            }
            (WorkflowTextSource::ForegroundSelection, Some("selection_busy")) => "selection_busy",
            (WorkflowTextSource::ForegroundSelection, Some("selection_timed_out")) => {
                "selection_timed_out"
            }
            (WorkflowTextSource::ForegroundSelection, Some("selection_failed")) => {
                "selection_failed"
            }
            (WorkflowTextSource::CurrentClipboard, Some("clipboard_failed")) => "clipboard_failed",
            (_, Some("cancelled")) => "cancelled",
            _ => "native_failed",
        };
        let mut reply = HostReply::error(code);
        reply.value["native_error_code"] = json!(result.native_error_code);
        return reply;
    }
    let Some(data) = &result.data else {
        return HostReply::error("native_failed");
    };
    let value = match source {
        WorkflowTextSource::CurrentClipboard => json!({"text": data, "source_url": null}),
        WorkflowTextSource::ForegroundSelection => {
            let Ok(SelectionText { text, source_url }) = serde_json::from_str(data) else {
                return HostReply::error("native_failed");
            };
            json!({"text": text, "source_url": source_url})
        }
        WorkflowTextSource::InputHistory => return HostReply::error("unsupported"),
    };
    HostReply {
        success: true,
        value,
    }
}

#[cfg(test)]
#[path = "workflow_sources_tests.rs"]
mod tests;
