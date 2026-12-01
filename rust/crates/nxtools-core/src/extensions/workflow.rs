//! Checked built-in workflow edits through the original configuration transaction.
use crate::AppConfig;
use anyhow::{Result, ensure};
use nxtools_extensions::{
    AcceptedInput, DeclarativeAction, Handler, ImportPreview, InputKind, Manifest,
    workflow::WorkflowDefinition,
};
use std::{path::Path, time::Instant};

enum WorkflowEdit {
    Legacy(Box<WorkflowDefinition>),
    Handler {
        expected_id: Option<String>,
        handler: Box<Handler>,
    },
}

impl AppConfig {
    /// Compatibility entry for the original single clipboard workflow authoring surface.
    pub fn save_extension_workflow_checked(
        path: &Path,
        package_id: &str,
        expected_hash: Option<&str>,
        name: String,
        description: String,
        definition: WorkflowDefinition,
    ) -> Result<Self> {
        Self::save_workflow_edit_checked(
            path,
            package_id,
            expected_hash,
            name,
            description,
            WorkflowEdit::Legacy(Box::new(definition)),
        )
    }

    /// Save the exact reviewed Handler, retaining unrelated handlers and installation state.
    #[allow(clippy::too_many_arguments)]
    pub fn save_extension_workflow_handler_checked(
        path: &Path,
        package_id: &str,
        expected_hash: Option<&str>,
        expected_handler_id: Option<&str>,
        name: String,
        description: String,
        handler: Handler,
    ) -> Result<Self> {
        ensure!(
            expected_hash.is_some() == expected_handler_id.is_some(),
            "workflow save requires a reviewed package and handler together"
        );
        ensure!(
            matches!(handler.action, DeclarativeAction::Workflow { .. }),
            "workflow save requires a workflow handler"
        );
        if let Some(expected) = expected_handler_id {
            ensure!(
                handler.id == expected,
                "workflow save handler identity changed"
            );
        }
        Self::save_workflow_edit_checked(
            path,
            package_id,
            expected_hash,
            name,
            description,
            WorkflowEdit::Handler {
                expected_id: expected_handler_id.map(str::to_owned),
                handler: Box::new(handler),
            },
        )
    }

    fn save_workflow_edit_checked(
        path: &Path,
        package_id: &str,
        expected_hash: Option<&str>,
        name: String,
        description: String,
        edit: WorkflowEdit,
    ) -> Result<Self> {
        let correlation_id = uuid::Uuid::new_v4();
        let started = Instant::now();
        let step_count = match &edit {
            WorkflowEdit::Legacy(definition) => definition.steps.len(),
            WorkflowEdit::Handler { handler, .. } => match &handler.action {
                DeclarativeAction::Workflow { definition } => definition.steps.len(),
                _ => 0,
            },
        };
        let editing = expected_hash.is_some();
        tracing::info!(event = "extension.workflow.save.accepted", %correlation_id, editing, step_count);
        let result = Self::try_update_section(path, move |config| {
            tracing::info!(event = "extension.workflow.save.started", %correlation_id, editing, step_count);
            if let Some(expected) = expected_hash {
                let package = config
                    .extensions
                    .packages
                    .iter_mut()
                    .find(|package| package.manifest.id == package_id)
                    .ok_or_else(|| anyhow::anyhow!("workflow save target is missing"))?;
                ensure!(
                    package.content_hash == expected,
                    "workflow save review is stale"
                );
                ensure!(
                    package.manifest.runtime.is_none(),
                    "workflow save requires a built-in package"
                );
                let (index, handler) = match edit {
                    WorkflowEdit::Legacy(definition) => {
                        let [handler] = package.manifest.handlers.as_slice() else {
                            anyhow::bail!("workflow save requires exactly one workflow handler");
                        };
                        ensure!(
                            handler.feature == "clipboard"
                                && handler.entry == "action"
                                && matches!(handler.action, DeclarativeAction::Workflow { .. }),
                            "workflow save requires a clipboard workflow action"
                        );
                        let mut handler = handler.clone();
                        handler.title = name.clone();
                        handler.action = DeclarativeAction::Workflow {
                            definition: *definition,
                        };
                        (0, handler)
                    }
                    WorkflowEdit::Handler {
                        expected_id,
                        handler,
                    } => {
                        let index = package
                            .manifest
                            .handlers
                            .iter()
                            .position(|current| Some(current.id.as_str()) == expected_id.as_deref())
                            .ok_or_else(|| anyhow::anyhow!("workflow save handler is missing"))?;
                        ensure!(
                            matches!(
                                package.manifest.handlers[index].action,
                                DeclarativeAction::Workflow { .. }
                            ),
                            "workflow save target is not a workflow"
                        );
                        (index, *handler)
                    }
                };
                let mut manifest = package.manifest.clone();
                manifest.name = name;
                manifest.description = description;
                manifest.handlers[index] = handler;
                // ImportPreview validates registration and compiles against its actual role.
                let mut preview = ImportPreview::from_json(&serde_json::to_vec(&manifest)?)?;
                if let Some(directory) = &package.code_directory {
                    let owner = directory
                        .parent()
                        .ok_or_else(|| anyhow::anyhow!("workflow snapshot owner unavailable"))?;
                    ensure!(
                        directory.file_name() == Some(std::ffi::OsStr::new(&package.content_hash))
                            && owner.file_name() == Some(std::ffi::OsStr::new(package_id)),
                        "workflow snapshot identity is invalid"
                    );
                    let packages_root = owner
                        .parent()
                        .ok_or_else(|| anyhow::anyhow!("workflow snapshot root unavailable"))?;
                    preview = preview.stage_into(packages_root)?;
                }
                package.code_directory = preview.code_directory;
                package.manifest = preview.manifest;
                package.content_hash = preview.content_hash;
            } else {
                let handler = match edit {
                    WorkflowEdit::Legacy(definition) => Handler {
                        id: "run".into(),
                        title: name.clone(),
                        feature: "clipboard".into(),
                        entry: "action".into(),
                        url_matches: Vec::new(),
                        keywords: Vec::new(),
                        action: DeclarativeAction::Workflow {
                            definition: *definition,
                        },
                        accepts: Some(AcceptedInput {
                            kinds: vec![InputKind::Text],
                            min_items: 1,
                            max_items: 1,
                            max_bytes: Some(131_072),
                        }),
                    },
                    WorkflowEdit::Handler { handler, .. } => *handler,
                };
                let manifest = Manifest {
                    schema_version: 1,
                    id: package_id.into(),
                    name,
                    version: "1.0.0".into(),
                    description,
                    author: String::new(),
                    permissions: Vec::new(),
                    handlers: vec![handler],
                    runtime: None,
                    files: Vec::new(),
                    settings: Vec::new(),
                    requires: Vec::new(),
                    network: Default::default(),
                };
                let preview = ImportPreview::from_json(&serde_json::to_vec(&manifest)?)?;
                config
                    .extensions
                    .install(preview, "built-in-workflow".into(), false)?;
            }
            config.extensions.validate()?;
            Ok(())
        });
        tracing::info!(event = "extension.workflow.save.terminal", %correlation_id, editing, step_count,
            success = result.is_ok(), reason = if result.is_ok() { "committed" } else { "save_failed" },
            elapsed_ms = started.elapsed().as_millis());
        result
    }
}

#[cfg(test)]
#[path = "workflow_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "workflow_example_tests.rs"]
mod example_tests;
