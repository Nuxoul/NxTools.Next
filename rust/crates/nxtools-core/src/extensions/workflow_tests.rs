use crate::AppConfig;
use nxtools_extensions::{
    DeclarativeAction, ImportPreview, InputKind,
    workflow::{TextBinding, WorkflowAction, WorkflowDefinition, WorkflowStep},
};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path};

const ID: &str = "example.workflow";

fn definition() -> WorkflowDefinition {
    WorkflowDefinition {
        version: 1,
        variables: Vec::new(),
        result: Default::default(),
        steps: vec![WorkflowStep {
            id: uuid::Uuid::from_u128(1),
            name: "Trim".into(),
            comment: String::new(),
            enabled: true,
            post_delay_ms: 0,
            outputs: Vec::new(),
            failure_policy: Default::default(),
            action: WorkflowAction::Trim {
                text: TextBinding::Input,
            },
        }],
    }
}

fn edited_definition() -> WorkflowDefinition {
    let mut definition = definition();
    definition.steps[0].action = WorkflowAction::Uppercase {
        text: TextBinding::Input,
    };
    definition
}

fn create(path: &Path) -> AppConfig {
    AppConfig::save_extension_workflow_checked(
        path,
        ID,
        None,
        "Text workflow".into(),
        "Description".into(),
        definition(),
    )
    .expect("create workflow through public transaction")
}

fn edit(path: &Path, hash: &str, name: &str) -> anyhow::Result<AppConfig> {
    AppConfig::save_extension_workflow_checked(
        path,
        ID,
        Some(hash),
        name.into(),
        "Updated description".into(),
        edited_definition(),
    )
}

#[test]
fn workflow_create_is_disabled_and_reopens_with_original_manifest_identity() {
    let root = tempfile::tempdir().expect("owned fixture");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed config");
    let saved = create(&path);
    let package = &saved.extensions.packages[0];
    assert!(!package.enabled);
    assert_eq!(package.source, "built-in-workflow");
    assert_eq!(package.manifest.id, ID);
    assert_eq!(package.manifest.schema_version, 1);
    assert_eq!(package.manifest.version, "1.0.0");
    assert_eq!(package.manifest.name, "Text workflow");
    assert_eq!(package.manifest.description, "Description");
    assert!(package.manifest.runtime.is_none());
    assert!(package.manifest.files.is_empty());
    assert!(package.file_hashes.is_empty());
    assert!(package.code_directory.is_none());
    assert!(package.trust.is_none());
    let [handler] = package.manifest.handlers.as_slice() else {
        panic!("one workflow handler");
    };
    assert_eq!(handler.id, "run");
    assert_eq!(handler.title, "Text workflow");
    assert_eq!(handler.feature, "clipboard");
    assert_eq!(handler.entry, "action");
    assert_eq!(
        handler.action,
        DeclarativeAction::Workflow {
            definition: definition()
        }
    );
    let accepts = handler.accepts.as_ref().expect("text admission");
    assert_eq!(accepts.kinds, [InputKind::Text]);
    assert_eq!(accepts.min_items, 1);
    assert_eq!(accepts.max_items, 1);
    assert_eq!(accepts.max_bytes, Some(131_072));
    let preview = ImportPreview::from_json(
        &serde_json::to_vec(&package.manifest).expect("serialize saved manifest"),
    )
    .expect("normal no-runtime preview");
    assert_eq!(package.content_hash, preview.content_hash);
    let reopened = AppConfig::load_from(&path).expect("reopen durable config");
    assert_eq!(reopened.extensions, saved.extensions);
}

#[test]
fn workflow_edit_preserves_enabled_settings_data_and_unowned_manifest_metadata() {
    let root = tempfile::tempdir().expect("owned fixture");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed config");
    let created = create(&path);
    let mut manifest =
        serde_json::to_value(&created.extensions.packages[0].manifest).expect("manifest value");
    manifest["author"] = json!("Original author");
    manifest["version"] = json!("2.3.4");
    manifest["handlers"][0]["id"] = json!("original-handler");
    manifest["handlers"][0]["keywords"] = json!(["retained-metadata"]);
    manifest["permissions"] = json!([{"id":"clipboard.read","reason":"Original reason"}]);
    manifest["settings"] = json!([
        {"key":"message","title":"Message","type":"text","default":"initial"}
    ]);
    AppConfig::import_extension_json(
        &path,
        &serde_json::to_vec(&manifest).expect("metadata manifest"),
        "original-source".into(),
        true,
    )
    .expect("install workflow with valid metadata");
    AppConfig::save_extension_settings(
        &path,
        ID,
        BTreeMap::from([("message".into(), json!("user preference"))]),
    )
    .expect("save valid user setting");
    AppConfig::set_extension_enabled(&path, ID, true).expect("explicit enable");
    let data_uuid = nxtools_extensions::InstallationDataId::new_v4();
    let reviewed = AppConfig::update_section(&path, |config| {
        config.extensions.packages[0].data_uuid = Some(data_uuid);
    })
    .expect("persist host-owned installation identity");
    let original = reviewed.extensions.packages[0].clone();
    let saved = edit(&path, &original.content_hash, "Renamed workflow").expect("checked edit");
    let mut expected = original.clone();
    expected.manifest.name = "Renamed workflow".into();
    expected.manifest.description = "Updated description".into();
    expected.manifest.handlers[0].title = "Renamed workflow".into();
    expected.manifest.handlers[0].action = DeclarativeAction::Workflow {
        definition: edited_definition(),
    };
    expected.content_hash = ImportPreview::from_json(
        &serde_json::to_vec(&expected.manifest).expect("expected manifest"),
    )
    .expect("original hash computation")
    .content_hash;
    assert_ne!(expected.content_hash, original.content_hash);
    assert_eq!(saved.extensions.packages[0], expected);
    assert_eq!(
        AppConfig::load_from(&path)
            .expect("reopen edited config")
            .extensions
            .packages[0],
        expected
    );
}

#[test]
fn workflow_stale_duplicate_and_removed_targets_leave_identical_config_bytes() {
    let root = tempfile::tempdir().expect("owned fixture");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed config");
    let original = create(&path);
    let hash = &original.extensions.packages[0].content_hash;
    edit(&path, hash, "Concurrent edit").expect("first checked edit");
    let committed = fs::read(&path).expect("committed bytes");
    assert!(edit(&path, hash, "Stale edit").is_err());
    assert_eq!(fs::read(&path).expect("after stale edit"), committed);
    assert!(
        AppConfig::save_extension_workflow_checked(
            &path,
            ID,
            None,
            "Duplicate".into(),
            String::new(),
            definition(),
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).expect("after duplicate create"), committed);
    AppConfig::remove_extension(&path, ID).expect("remove reviewed target");
    let removed = fs::read(&path).expect("removed bytes");
    assert!(edit(&path, hash, "Missing target").is_err());
    assert_eq!(fs::read(&path).expect("after missing target"), removed);
}

#[test]
fn workflow_edit_merges_latest_other_sections_and_preserves_valid_aliases() {
    let root = tempfile::tempdir().expect("owned fixture");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed config");
    let reviewed = create(&path);
    let hash = &reviewed.extensions.packages[0].content_hash;
    let website = json!({
        "schema_version":1,"id":"example.website","name":"Website","version":"1",
        "handlers":[{"id":"web","title":"Web","feature":"quick_launch","entry":"command",
            "keywords":["web"],"action":{"type":"website","url_template":"https://example.com/{query}"}}]
    });
    AppConfig::import_extension_json(
        &path,
        &serde_json::to_vec(&website).expect("website manifest"),
        "fixture".into(),
        false,
    )
    .expect("other package");
    AppConfig::set_extension_aliases(&path, "example.website", "web", vec!["lookup".into()])
        .expect("valid quick-launch aliases");
    AppConfig::set_extension_enabled(&path, "example.website", true).expect("enable other package");
    let latest = AppConfig::update_section(&path, |config| {
        config.download.default_connection_limit = 23;
        config.clipboard_panel.width = 777;
        config.extensions.bundled_defaults_initialized = true;
    })
    .expect("concurrent section owners commit");
    let other_package = latest.extensions.packages[1].clone();
    let mut expected_sections = serde_json::to_value(&latest).expect("latest sections");
    expected_sections
        .as_object_mut()
        .expect("config object")
        .remove("extensions");
    let saved = edit(&path, hash, "Merged workflow").expect("checked merge");
    let mut actual_sections = serde_json::to_value(&saved).expect("saved sections");
    actual_sections
        .as_object_mut()
        .expect("config object")
        .remove("extensions");
    assert_eq!(actual_sections, expected_sections);
    assert_eq!(saved.extensions.packages[1], other_package);
    assert_eq!(saved.extensions.packages[1].aliases["web"], ["lookup"]);
    assert!(saved.extensions.bundled_defaults_initialized);
    assert_eq!(
        AppConfig::load_from(&path)
            .expect("merged reopen")
            .extensions,
        saved.extensions
    );
}

#[test]
fn workflow_save_rejects_script_package_without_mutation() {
    let root = tempfile::tempdir().expect("owned fixture");
    let source = root.path().join("source");
    fs::create_dir(&source).expect("source directory");
    fs::write(
        source.join("extension.json"),
        serde_json::to_vec(&json!({
            "schema_version":1,"id":ID,"name":"Script","version":"1",
            "runtime":{"program":"python"},"files":["entry.py"],
            "handlers":[{"id":"run","title":"Run","feature":"clipboard","entry":"action",
                "action":{"type":"script","entry_file":"entry.py"}}]
        }))
        .expect("script manifest"),
    )
    .expect("write manifest");
    fs::write(source.join("entry.py"), b"fixture code; never executed").expect("code fixture");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed config");
    let imported =
        AppConfig::import_extension_directory(&path, &source, &root.path().join("packages"), false)
            .expect("staged script import");
    let before = fs::read(&path).expect("before rejected script edit");
    assert!(
        edit(
            &path,
            &imported.extensions.packages[0].content_hash,
            "Not a workflow"
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).expect("after rejected script edit"), before);
}

#[test]
fn workflow_save_stages_a_new_immutable_snapshot_and_preserves_the_old_one() {
    let root = tempfile::tempdir().expect("owned fixture");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed config");
    let created = create(&path);
    let source = root.path().join("source");
    fs::create_dir(&source).expect("source directory");
    fs::write(
        source.join("extension.json"),
        serde_json::to_vec(&created.extensions.packages[0].manifest).expect("workflow manifest"),
    )
    .expect("write workflow manifest");
    let imported =
        AppConfig::import_extension_directory(&path, &source, &root.path().join("packages"), true)
            .expect("staged no-runtime workflow import");
    let package = &imported.extensions.packages[0];
    let snapshot = package
        .code_directory
        .as_ref()
        .expect("immutable snapshot")
        .join("extension.json");
    let snapshot_before = fs::read(&snapshot).expect("snapshot bytes");
    let imported = AppConfig::set_extension_enabled(&path, ID, true)
        .expect("explicitly enable imported workflow");
    let package = &imported.extensions.packages[0];
    let updated = edit(&path, &package.content_hash, "Updated imported workflow")
        .expect("checked snapshot edit");
    let next = &updated.extensions.packages[0];
    assert!(next.enabled);
    assert_eq!(next.source, package.source);
    assert_eq!(next.data_uuid, package.data_uuid);
    assert_ne!(next.content_hash, package.content_hash);
    assert_ne!(next.code_directory, package.code_directory);
    let next_path = next
        .code_directory
        .as_ref()
        .expect("new snapshot")
        .join("extension.json");
    let next_manifest = nxtools_extensions::ImportPreview::from_json(
        &fs::read(next_path).expect("new manifest bytes"),
    )
    .expect("valid snapshot");
    assert_eq!(next_manifest.manifest, next.manifest);
    assert_eq!(next_manifest.content_hash, next.content_hash);
    let reopened = AppConfig::load_from(&path).expect("reopen edited import");
    reopened.extensions.validate().expect("valid registry");
    assert_eq!(reopened.extensions.packages[0], *next);
    assert_eq!(
        fs::read(&snapshot).expect("unchanged snapshot"),
        snapshot_before
    );
}

#[test]
fn workflow_invalid_definition_or_manifest_never_replaces_last_good_bytes() {
    let root = tempfile::tempdir().expect("owned fixture");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed config");
    let created = create(&path);
    let hash = &created.extensions.packages[0].content_hash;
    let before = fs::read(&path).expect("last good bytes");
    let mut invalid = definition();
    invalid.version = 0;
    assert!(
        AppConfig::save_extension_workflow_checked(
            &path,
            ID,
            Some(hash),
            "Invalid definition".into(),
            String::new(),
            invalid,
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).expect("after invalid definition"), before);
    assert!(edit(&path, hash, &"x".repeat(257)).is_err());
    assert_eq!(fs::read(&path).expect("after invalid manifest"), before);
}

#[test]
fn workflow_missing_or_corrupt_config_is_not_recreated() {
    let root = tempfile::tempdir().expect("owned fixture");
    let path = root.path().join("config.json");
    assert!(
        AppConfig::save_extension_workflow_checked(
            &path,
            ID,
            None,
            "Missing config".into(),
            String::new(),
            definition(),
        )
        .is_err()
    );
    assert!(!path.exists());
    fs::write(&path, b"corrupt config").expect("corrupt fixture");
    assert!(
        AppConfig::save_extension_workflow_checked(
            &path,
            ID,
            None,
            "Corrupt config".into(),
            String::new(),
            definition(),
        )
        .is_err()
    );
    assert_eq!(
        fs::read(&path).expect("unchanged corrupt bytes"),
        b"corrupt config"
    );
}

#[test]
fn workflow_save_rejects_other_declarative_actions_and_multiple_handlers() {
    let root = tempfile::tempdir().expect("owned fixture");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed config");
    let created = create(&path);
    let mut manifest = created.extensions.packages[0].manifest.clone();
    let mut second = manifest.handlers[0].clone();
    second.id = "second".into();
    manifest.handlers.push(second);
    let multiple = AppConfig::import_extension_json(
        &path,
        &serde_json::to_vec(&manifest).expect("multiple handler manifest"),
        "fixture".into(),
        true,
    )
    .expect("valid multi-handler package");
    let before = fs::read(&path).expect("multi-handler bytes");
    assert!(
        edit(
            &path,
            &multiple.extensions.packages[0].content_hash,
            "Not a single workflow"
        )
        .is_err()
    );
    assert_eq!(
        fs::read(&path).expect("after multi-handler rejection"),
        before
    );

    manifest.handlers.truncate(1);
    manifest.handlers[0].feature = "tools".into();
    manifest.handlers[0].accepts = None;
    manifest.handlers[0].action = DeclarativeAction::Website {
        url_template: "https://example.com/{query}".into(),
    };
    let other = AppConfig::import_extension_json(
        &path,
        &serde_json::to_vec(&manifest).expect("declarative manifest"),
        "fixture".into(),
        true,
    )
    .expect("valid non-workflow package");
    let before = fs::read(&path).expect("other action bytes");
    assert!(
        edit(
            &path,
            &other.extensions.packages[0].content_hash,
            "Not a workflow"
        )
        .is_err()
    );
    assert_eq!(
        fs::read(&path).expect("after other action rejection"),
        before
    );
}

#[test]
fn workflow_typed_variables_and_output_mappings_survive_checked_save_and_reopen() {
    use nxtools_extensions::workflow::{
        OutputMapping, WorkflowOutput, WorkflowValue, WorkflowVariable,
    };
    let root = tempfile::tempdir().expect("owned fixture");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed config");
    let id = uuid::Uuid::new_v4();
    let mut definition = definition();
    definition.variables.push(WorkflowVariable {
        id,
        name: "待读文本".into(),
        default: WorkflowValue::Text("默认值".into()),
    });
    definition.steps[0].outputs.push(OutputMapping {
        output: WorkflowOutput::Content,
        variable_id: id,
    });
    let saved = AppConfig::save_extension_workflow_checked(
        &path,
        ID,
        None,
        "变量功能".into(),
        String::new(),
        definition.clone(),
    )
    .expect("save variables");
    let reopened = AppConfig::load_from(&path).expect("reopen variables");
    assert_eq!(reopened.extensions, saved.extensions);
    assert_eq!(
        reopened.extensions.packages[0].manifest.handlers[0].action,
        DeclarativeAction::Workflow { definition }
    );
}

fn role_handler(id: &str, feature: &str, entry: &str) -> nxtools_extensions::Handler {
    let result = if feature == "downloads" && entry == "resolve" {
        json!({"kind": "not_handled"})
    } else if feature == "quick_launch" {
        json!({"kind": "candidates", "items": []})
    } else {
        json!({"kind": "action"})
    };
    serde_json::from_value(json!({
        "id": id, "title": "Registered workflow", "feature": feature, "entry": entry,
        "keywords": if feature == "quick_launch" && entry == "command" { vec!["work"] } else { vec![] },
        "action": {"type": "workflow", "definition": {"version": 1, "steps": [], "result": result}}
    })).expect("typed handler")
}

#[test]
fn workflow_explicit_registration_roundtrips_all_existing_roles_disabled() {
    for (feature, entry) in [
        ("clipboard", "action"),
        ("clipboard", "committed"),
        ("downloads", "resolve"),
        ("downloads", "action"),
        ("downloads", "created"),
        ("downloads", "completed"),
        ("downloads", "failed"),
        ("quick_launch", "command"),
        ("quick_launch", "provider"),
        ("tools", "action"),
    ] {
        let root = tempfile::tempdir().expect("owned config");
        let path = root.path().join("config.json");
        AppConfig::default().save_to(&path).expect("seed");
        let handler = role_handler("run", feature, entry);
        let saved = AppConfig::save_extension_workflow_handler_checked(
            &path,
            ID,
            None,
            None,
            "Registered workflow".into(),
            String::new(),
            handler.clone(),
        )
        .expect("save registered workflow");
        let package = &saved.extensions.packages[0];
        assert!(
            !package.enabled,
            "{feature}/{entry} creation must not subscribe"
        );
        assert_eq!(package.manifest.handlers, vec![handler]);
        assert!(package.trust.is_none());
        assert_eq!(
            AppConfig::load_from(&path).expect("reopen").extensions,
            saved.extensions
        );
    }
}

#[test]
fn workflow_explicit_handler_edit_preserves_siblings_and_rejects_target_changes() {
    let root = tempfile::tempdir().expect("owned config");
    let path = root.path().join("config.json");
    AppConfig::default().save_to(&path).expect("seed");
    let first = role_handler("first", "clipboard", "action");
    let second = role_handler("second", "tools", "action");
    let manifest = json!({
        "schema_version": 1, "id": ID, "name": "Multi", "version": "1",
        "handlers": [first, second],
    });
    let imported = AppConfig::import_extension_json(
        &path,
        &serde_json::to_vec(&manifest).expect("manifest"),
        "fixture".into(),
        false,
    )
    .expect("install multiple workflows");
    let original = &imported.extensions.packages[0];
    let mut edited = role_handler("second", "quick_launch", "command");
    edited.title = "Keyword workflow".into();
    let saved = AppConfig::save_extension_workflow_handler_checked(
        &path,
        ID,
        Some(&original.content_hash),
        Some("second"),
        "Multi".into(),
        "Edited".into(),
        edited.clone(),
    )
    .expect("edit exact handler");
    assert_eq!(
        saved.extensions.packages[0].manifest.handlers[0],
        original.manifest.handlers[0]
    );
    assert_eq!(saved.extensions.packages[0].manifest.handlers[1], edited);
    assert_eq!(saved.extensions.packages[0].source, original.source);
    let bytes = fs::read(&path).expect("committed config");
    let hash = &saved.extensions.packages[0].content_hash;
    for target in ["missing", "first"] {
        assert!(
            AppConfig::save_extension_workflow_handler_checked(
                &path,
                ID,
                Some(hash),
                Some(target),
                "Multi".into(),
                String::new(),
                edited.clone(),
            )
            .is_err()
        );
        assert_eq!(fs::read(&path).expect("unchanged config"), bytes);
    }
}
