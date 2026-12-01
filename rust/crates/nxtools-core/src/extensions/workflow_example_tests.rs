use crate::AppConfig;
use nxtools_extensions::{DeclarativeAction, ImportPreview, workflow::WorkflowRole};
use std::{collections::BTreeSet, path::Path};

#[test]
fn workflow_starters_import_edit_and_reopen_all_roles_without_enabling() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/extensions/examples/workflow-starters");
    let root = tempfile::tempdir().expect("owned authoring fixture");
    let staged = ImportPreview::from_directory(&source)
        .expect("real workflow example")
        .stage_into(&root.path().join("packages"))
        .expect("immutable owned snapshot");
    let manifest = staged.manifest.clone();
    let mut config = AppConfig::default();
    config
        .extensions
        .install(staged, "fixture".into(), false)
        .expect("disabled install");
    let path = root.path().join("config.json");
    config.save_to(&path).expect("owned config");
    let mut roles = BTreeSet::new();
    for handler in &manifest.handlers {
        let role =
            WorkflowRole::from_entry(&handler.feature, &handler.entry).expect("existing role");
        let DeclarativeAction::Workflow { definition } = &handler.action else {
            panic!("no script");
        };
        definition
            .compile_for(role)
            .expect("example compiled against registration");
        roles.insert((handler.feature.clone(), handler.entry.clone()));
        let before = AppConfig::load_from(&path).expect("current config");
        let package = &before.extensions.packages[0];
        let mut edited = handler.clone();
        edited.title.push_str(" · 编辑");
        let saved = AppConfig::save_extension_workflow_handler_checked(
            &path,
            &manifest.id,
            Some(&package.content_hash),
            Some(&handler.id),
            manifest.name.clone(),
            manifest.description.clone(),
            edited.clone(),
        )
        .expect("exact handler edit");
        let current = &saved.extensions.packages[0];
        assert!(!current.enabled);
        assert!(current.trust.is_none());
        assert_eq!(
            current
                .manifest
                .handlers
                .iter()
                .find(|item| item.id == handler.id),
            Some(&edited)
        );
        for sibling in package
            .manifest
            .handlers
            .iter()
            .filter(|item| item.id != handler.id)
        {
            assert_eq!(
                current
                    .manifest
                    .handlers
                    .iter()
                    .find(|item| item.id == sibling.id),
                Some(sibling)
            );
        }
        assert_eq!(
            AppConfig::load_from(&path).expect("reopened").extensions,
            saved.extensions
        );
    }
    assert_eq!(roles.len(), WorkflowRole::ALL.len());
}
