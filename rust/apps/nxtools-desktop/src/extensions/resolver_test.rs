//! Explicit resolution without DownloadEngine probe, submission or task creation.
use super::download_resolver::ExtensionDownloadResolver;
use super::service::ExtensionService;
use nxtools_download::{
    DownloadRequest, DownloadRequestResolver, DownloadResolutionControl, DownloadResolutionError,
    DownloadResolutionOperation, DownloadResolutionResult,
};
use nxtools_extensions::{HandlerReference, PackageRegistry};
use std::{sync::Arc, time::Instant};
use tokio::sync::watch;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct ResolverTestResult {
    pub(crate) url: String,
    pub(crate) stages: usize,
    pub(crate) changed: bool,
}

impl super::ExtensionApplication {
    pub(crate) fn resolver_test_service(&self) -> Option<ExtensionService> {
        self.service.clone()
    }
}

impl ExtensionService {
    pub(crate) fn test_resolver(
        &self,
        mut registry: PackageRegistry,
        url: String,
        route: Vec<HandlerReference>,
        custom: bool,
        cancellation: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<Result<ResolverTestResult, DownloadResolutionError>> {
        let service = self.clone();
        self.executor().spawn(async move {
            let parsed = url::Url::parse(&url).map_err(|_| DownloadResolutionError::InvalidResult)?;
            if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none()
                || !parsed.username().is_empty() || parsed.password().is_some()
            {
                return Err(DownloadResolutionError::InvalidResult);
            }
            let current = service.runtime.snapshot().map_err(|_| DownloadResolutionError::IdentityChanged)?;
            if current.packages != registry.packages {
                return Err(DownloadResolutionError::IdentityChanged);
            }
            let host = parsed.host_str().ok_or(DownloadResolutionError::InvalidResult)?.to_ascii_lowercase();
            registry.resolver_chains.remove(&host);
            if custom {
                if route.is_empty() { return Err(DownloadResolutionError::Rejected); }
                registry.set_resolver_chain(host, route).map_err(|_| DownloadResolutionError::Rejected)?;
            }
            let request = DownloadRequest {
                source_url: url.clone(), save_directory: std::path::PathBuf::from("."),
                save_directory_explicit: false, file_name: None, headers: vec![nxtools_download::DownloadRequestHeader {
                    name: "User-Agent".into(), value: "NxTools".into(),
                }], cookie: None, referrer: None, source_page: None, certificate_policy: Default::default(),
                route_override: Default::default(),
                connection_limit: None, speed_limit_bytes_per_second: None, expected_total_bytes: None,
                scheduled_at_unix_ms: None, adaptive_segment_policy: None, media: None, category_id: None,
                category_name: None, duplicate_strategy: Default::default(),
            };
            let control = DownloadResolutionControl::default().with_host_cancellation(cancellation);
            let id = Uuid::new_v4();
            let operation = DownloadResolutionOperation { operation_id: id, correlation_id: id, session_generation: 0,
                deadline: Instant::now() + control.timeout(), control };
            let started = Instant::now();
            tracing::info!(event="extension.resolve_test.started",correlation_id=%id);
            let resolver = ExtensionDownloadResolver::new(registry, Arc::new(service));
            let result = resolver.resolve(&request, &operation).await.map(|result| match result {
                DownloadResolutionResult::NotHandled => ResolverTestResult { url, stages: 0, changed: false },
                DownloadResolutionResult::Resolved(result) => ResolverTestResult {
                    changed: result.source_url != url, url: result.source_url, stages: result.provenance.len(),
                },
            });
            tracing::info!(event="extension.resolve_test.terminal",correlation_id=%id,success=result.is_ok(),elapsed_ms=started.elapsed().as_millis());
            result
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_test_does_not_probe_or_create_tasks() {
        let root = tempfile::tempdir().expect("owned resolver test");
        let engine = nxtools_download::DownloadEngine::open(root.path().join("downloads.db"))
            .expect("engine");
        let registry = PackageRegistry::default();
        let (service, _) =
            ExtensionService::new(&engine, registry.clone(), None, false).expect("service");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test executor");
        let (cancel, cancellation) = watch::channel(false);
        let result = executor
            .block_on(service.test_resolver(
                registry.clone(),
                "https://example.invalid/file".into(),
                Vec::new(),
                false,
                cancellation.clone(),
            ))
            .expect("test task")
            .expect("no matching handler");
        assert_eq!(result.url, "https://example.invalid/file");
        assert_eq!(result.stages, 0);
        assert!(!result.changed);
        assert!(engine.tasks().expect("tasks").is_empty());
        cancel.send(true).expect("cancel");
        let result = executor
            .block_on(service.test_resolver(
                registry,
                "https://example.invalid/file".into(),
                Vec::new(),
                false,
                cancellation,
            ))
            .expect("cancelled task");
        assert!(matches!(result, Err(DownloadResolutionError::Cancelled)));
        assert!(engine.tasks().expect("tasks after cancellation").is_empty());
        service.shutdown_and_wait().expect("owned service cleanup");
    }
}

#[cfg(test)]
mod workflow_tests {
    use super::*;
    #[test]
    fn builtin_workflow_resolves_default_and_custom_chain_without_creating_a_task() {
        let root = tempfile::tempdir().expect("owned resolver root");
        let engine = nxtools_download::DownloadEngine::open(root.path().join("downloads.db"))
            .expect("engine");
        let manifest = br#"{"schema_version":1,"id":"fixture.workflow-resolve","name":"Resolver","version":"1","handlers":[{"id":"resolve","title":"Resolve","feature":"downloads","entry":"resolve","url_matches":[{"host":"fixture.invalid","path":"*"}],"action":{"type":"workflow","definition":{"version":1,"steps":[],"result":{"kind":"resolve","url":{"source":"literal","value":"https://resolved.invalid/file"}}}}}]}"#;
        let mut registry = PackageRegistry::default();
        registry
            .install(
                nxtools_extensions::ImportPreview::from_json(manifest).expect("workflow resolver"),
                "owned".into(),
                false,
            )
            .expect("install");
        registry
            .set_enabled("fixture.workflow-resolve", true, &[])
            .expect("enable without Script approval");
        let (service, _) = ExtensionService::new(&engine, registry.clone(), None, false)
            .expect("production service");
        let (_cancel, cancellation) = watch::channel(false);
        for custom in [false, true] {
            let result = service
                .executor()
                .block_on(service.test_resolver(
                    registry.clone(),
                    "https://fixture.invalid/file".into(),
                    vec![HandlerReference {
                        package_id: "fixture.workflow-resolve".into(),
                        handler_id: "resolve".into(),
                    }],
                    custom,
                    cancellation.clone(),
                ))
                .expect("adapter task")
                .expect("resolved");
            assert_eq!(result.url, "https://resolved.invalid/file");
            assert_eq!(result.stages, 1);
            assert!(result.changed);
            assert!(engine.tasks().expect("task snapshot").is_empty());
        }
        service.shutdown_and_wait().expect("cleanup");
    }
}
