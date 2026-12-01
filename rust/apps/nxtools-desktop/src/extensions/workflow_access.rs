//! Finite Workflow host capabilities; receipt history is never an execution grant.
use nxtools_extensions::workflow::WorkflowRole;
use nxtools_extensions::{
    HostContext, HostReply, InstalledPackage, InvocationIdentity, PackageRegistry,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;
use uuid::Uuid;

#[derive(Clone, Default)]
pub(crate) struct WorkflowAccess(Arc<Mutex<AccessState>>);
#[derive(Default)]
struct AccessState {
    registry: Option<PackageRegistry>,
    drafts: HashMap<Uuid, DraftAccess>,
}
struct DraftAccess {
    identity: InvocationIdentity,
    role: WorkflowRole,
    base: Option<InstalledPackage>,
    cancellation: watch::Receiver<bool>,
}
impl WorkflowAccess {
    pub(crate) fn publish(&self, registry: PackageRegistry) {
        if let Ok(mut state) = self.0.lock() {
            state.registry = Some(registry);
        }
    }
    pub(crate) fn begin_trial(
        &self,
        identity: InvocationIdentity,
        role: WorkflowRole,
        base: Option<InstalledPackage>,
        cancellation: watch::Receiver<bool>,
    ) {
        if let Ok(mut state) = self.0.lock() {
            state.drafts.insert(
                identity.correlation_id,
                DraftAccess {
                    identity,
                    role,
                    base,
                    cancellation,
                },
            );
        }
    }
    pub(crate) fn finish_trial(&self, id: Uuid) {
        if let Ok(mut state) = self.0.lock() {
            state.drafts.remove(&id);
        }
    }
    pub(crate) fn authorize(
        &self,
        context: &HostContext,
        method: &str,
    ) -> Result<Option<WorkflowRole>, HostReply> {
        if *context.cancellation.borrow() {
            return Err(HostReply::error("cancelled"));
        }
        let stale = || HostReply::error("stale_or_cancelled");
        let state = self.0.lock().map_err(|_| stale())?;
        // Uncomposed adapters are used only by their isolated data-owner fixtures.
        let Some(registry) = state.registry.as_ref() else {
            return Ok(None);
        };
        let role = if let Some(draft) = state.drafts.get(&context.identity.correlation_id) {
            if draft.identity != context.identity
                || *draft.cancellation.borrow()
                || draft
                    .base
                    .as_ref()
                    .is_some_and(|base| !registry.packages.contains(base))
            {
                return Err(stale());
            }
            Some(draft.role)
        } else {
            let package = registry
                .packages
                .iter()
                .find(|package| {
                    package.enabled
                        && package.manifest.id == context.identity.package_id
                        && package.content_hash == context.identity.content_hash
                })
                .ok_or_else(stale)?;
            let handler = package
                .manifest
                .handlers
                .iter()
                .find(|handler| {
                    handler.id == context.identity.handler_id
                        && handler.feature == context.feature
                        && handler.entry == context.entry
                })
                .ok_or_else(stale)?;
            let role = super::super::service::builtin_workflow_role(package, handler);
            if role.is_none() && package.trust.is_none() {
                return Err(stale());
            }
            role
        };
        if let Some(role) = role
            && (role.entry() != (context.feature.as_str(), context.entry.as_str())
                || !allows(role, method))
        {
            return Err(HostReply::error("unsupported"));
        }
        Ok(role)
    }
}

pub(crate) fn allows(role: WorkflowRole, method: &str) -> bool {
    match method {
        "clipboard.get" | "downloads.get" => true,
        "common.open" | "common.program" | "common.copy" | "clipboard.copy" | "workflow.notify" => {
            !role.calculates()
        }
        "clipboard.create_derived" => matches!(
            role,
            WorkflowRole::ClipboardAction | WorkflowRole::ClipboardCommitted
        ),
        "downloads.pause" | "downloads.resume" | "downloads.cancel" => matches!(
            role,
            WorkflowRole::DownloadAction
                | WorkflowRole::DownloadCreated
                | WorkflowRole::DownloadCompleted
                | WorkflowRole::DownloadFailed
                | WorkflowRole::ToolsAction
        ),
        "workflow.read_text" => !role.calculates(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calculation_roles_allow_explicit_reads_but_never_click_effects_or_submission() {
        for role in WorkflowRole::ALL {
            assert!(allows(role, "clipboard.get"));
            assert!(allows(role, "downloads.get"));
            for method in [
                "downloads.submit",
                "downloads.probe",
                "downloads.enqueue",
                "quick_launch.query",
            ] {
                assert!(!allows(role, method));
            }
            if role.calculates() {
                for method in [
                    "common.copy",
                    "common.open",
                    "common.program",
                    "workflow.notify",
                    "workflow.read_text",
                    "downloads.cancel",
                    "clipboard.create_derived",
                ] {
                    assert!(!allows(role, method));
                }
            }
        }
    }
}
