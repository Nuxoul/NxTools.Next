use nxtools_extensions::{ResolverCycleGuard, ResolverRoutingError};
#[test]
fn chain_cycle_guard_allows_pass_through_but_not_changed_url_revisit() {
    let original = url::Url::parse("https://fixture.test/page").expect("original");
    let mut guard = ResolverCycleGuard::new(&original);
    guard.accept(&original).expect("not-handled pass through");
    guard
        .accept(&url::Url::parse("https://fixture.test/file#fragment").expect("next"))
        .expect("next stage");
    guard
        .accept(&url::Url::parse("https://fixture.test/file#another").expect("same resource"))
        .expect("fragment isn't a resource change");
    assert_eq!(guard.accept(&original), Err(ResolverRoutingError::Cycle));
}

#[test]
fn builtin_workflow_resolver_routes_without_script_trust_and_respects_disable() {
    use nxtools_extensions::{HandlerReference, ImportPreview, PackageRegistry};
    let preview = ImportPreview::from_json(&serde_json::to_vec(&serde_json::json!({
        "schema_version": 1, "id": "fixture.workflow-resolver", "name": "Resolver", "version": "1",
        "handlers": [{"id": "resolve", "title": "Resolve", "feature": "downloads", "entry": "resolve",
            "url_matches": [{"host": "fixture.test", "path": "/*"}],
            "action": {"type": "workflow", "definition": {"version": 1, "steps": [], "result": {"kind": "not_handled"}}}}]
    })).expect("manifest")).expect("valid built-in resolver");
    let mut registry = PackageRegistry::default();
    registry
        .install(preview, "fixture".into(), false)
        .expect("install disabled");
    registry.packages[0].enabled = true;
    registry
        .validate()
        .expect("built-in needs no script approval");
    let url = url::Url::parse("https://fixture.test/file").expect("url");
    let reference = HandlerReference {
        package_id: "fixture.workflow-resolver".into(),
        handler_id: "resolve".into(),
    };
    assert_eq!(
        registry
            .resolver_route(&url)
            .expect("default workflow route"),
        vec![reference.clone()]
    );
    registry
        .set_resolver_chain("fixture.test".into(), vec![reference.clone()])
        .expect("explicit chain");
    assert_eq!(
        registry
            .resolver_route(&url)
            .expect("custom workflow route"),
        vec![reference]
    );
    registry.packages[0].enabled = false;
    assert_eq!(
        registry.resolver_route(&url),
        Err(ResolverRoutingError::Unavailable)
    );
    registry.resolver_chains.clear();
    assert!(
        registry
            .resolver_route(&url)
            .expect("disabled default route")
            .is_empty()
    );
}
