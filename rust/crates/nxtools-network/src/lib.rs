use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

#[cfg(not(windows))]
use hyper_util::client::proxy::matcher as system_matcher;
use nxtools_core::{
    NetworkProxyMode, NetworkRouteOverride, NetworkSettings, NetworkSiteProxyAction,
    NetworkSiteProxyRule, normalize_site_proxy_pattern,
};
use reqwest::{Client, ClientBuilder, Url};
use thiserror::Error;

const PAC_CACHE_TTL: Duration = Duration::from_secs(60);
const PAC_CACHE_MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemProxyRouteDecision {
    Direct,
    Proxy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSystemProxy {
    pub decision: SystemProxyRouteDecision,
    pub endpoints: Vec<String>,
    pub fallback_direct: bool,
    pub source: String,
}

pub type SystemPacFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Option<ResolvedSystemProxy>> + Send + 'a>>;

pub trait SystemPacResolver: Send + Sync {
    fn resolve_for_url<'a>(&'a self, target_url: &'a str) -> SystemPacFuture<'a>;
}

/// Product-wide outbound HTTP policy.
///
/// Consumers freeze an immutable snapshot at the start of an operation. Updating the policy only
/// changes snapshots created afterwards, so one operation cannot mix routes while it is running.
#[derive(Clone)]
pub struct NetworkPolicy {
    settings: Arc<RwLock<NetworkSettings>>,
    generation: Arc<std::sync::atomic::AtomicU64>,
    pac_resolver: Arc<RwLock<Option<Arc<dyn SystemPacResolver>>>>,
}

impl NetworkPolicy {
    pub fn new(mut settings: NetworkSettings) -> Result<Self, NetworkPolicyError> {
        normalize_and_validate(&mut settings)?;
        Ok(Self {
            settings: Arc::new(RwLock::new(settings)),
            generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            pac_resolver: Arc::new(RwLock::new(None)),
        })
    }

    pub fn set_system_pac_resolver(&self, resolver: Option<Arc<dyn SystemPacResolver>>) {
        match self.pac_resolver.write() {
            Ok(mut guard) => *guard = resolver,
            Err(poisoned) => *poisoned.into_inner() = resolver,
        }
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    pub fn update(&self, mut settings: NetworkSettings) -> Result<(), NetworkPolicyError> {
        normalize_and_validate(&mut settings)?;
        *self
            .settings
            .write()
            .map_err(|_| NetworkPolicyError::LockPoisoned)? = settings;
        // Bumped after the write so a snapshot that observes the new generation
        // also observes the new settings. Consumers that cache built clients use
        // it to drop clients made under the previous route.
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(())
    }

    /// Monotonic counter that changes whenever the policy is updated.
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn snapshot(&self) -> Result<NetworkOperationSnapshot, NetworkPolicyError> {
        let settings = self
            .settings
            .read()
            .map_err(|_| NetworkPolicyError::LockPoisoned)?
            .clone();
        let pac_resolver = self
            .pac_resolver
            .read()
            .map_err(|_| NetworkPolicyError::LockPoisoned)?
            .clone();
        NetworkOperationSnapshot::from_settings_with_pac(settings, pac_resolver)
    }

    pub fn snapshot_for_route(
        &self,
        route_override: NetworkRouteOverride,
    ) -> Result<NetworkOperationSnapshot, NetworkPolicyError> {
        Ok(self.snapshot()?.with_route_override(route_override))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedSiteRoute {
    Direct,
    System,
    ManualHttp { endpoint: String },
    ManualSocks5 { endpoint: String },
}

impl ResolvedSiteRoute {
    pub const fn mode(&self) -> NetworkProxyMode {
        match self {
            Self::Direct => NetworkProxyMode::Direct,
            Self::System => NetworkProxyMode::System,
            Self::ManualHttp { .. } => NetworkProxyMode::ManualHttp,
            Self::ManualSocks5 { .. } => NetworkProxyMode::ManualSocks5,
        }
    }

    pub fn endpoint(&self) -> Option<&str> {
        match self {
            Self::ManualHttp { endpoint } | Self::ManualSocks5 { endpoint } => Some(endpoint),
            Self::Direct | Self::System => None,
        }
    }
}

#[derive(Clone)]
pub struct NetworkOperationSnapshot {
    route: NetworkRoute,
    manual_proxy: Option<ManualProxyTarget>,
    site_rules: Arc<Vec<CompiledSiteRule>>,
    pac_resolver: Option<Arc<dyn SystemPacResolver>>,
    pac_cache: Arc<RwLock<PacResolutionCache>>,
}

#[derive(Default)]
struct PacResolutionCache {
    entries: HashMap<(String, String, u16), CachedPacEntry>,
}

#[derive(Clone)]
struct CachedPacEntry {
    proxy_url: Option<Url>,
    inserted_at: Instant,
}

impl PacResolutionCache {
    fn get(&self, key: &(String, String, u16)) -> Option<Option<Url>> {
        let entry = self.entries.get(key)?;
        if entry.inserted_at.elapsed() < PAC_CACHE_TTL {
            Some(entry.proxy_url.clone())
        } else {
            None
        }
    }

    fn insert(&mut self, key: (String, String, u16), proxy_url: Option<Url>) {
        if !self.entries.contains_key(&key) && self.entries.len() >= PAC_CACHE_MAX_ENTRIES {
            self.entries
                .retain(|_, entry| entry.inserted_at.elapsed() < PAC_CACHE_TTL);
            if self.entries.len() >= PAC_CACHE_MAX_ENTRIES
                && let Some(oldest_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.inserted_at)
                    .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest_key);
            }
        }
        self.entries.insert(
            key,
            CachedPacEntry {
                proxy_url,
                inserted_at: Instant::now(),
            },
        );
    }
}

#[derive(Clone)]
enum NetworkRoute {
    Direct,
    System,
    ManualHttp { endpoint: String },
    ManualSocks5 { endpoint: String },
}

#[derive(Clone)]
enum ManualProxyTarget {
    Http(String),
    Socks5(String),
}

impl ManualProxyTarget {
    fn to_resolved(&self) -> ResolvedSiteRoute {
        match self {
            Self::Http(endpoint) => ResolvedSiteRoute::ManualHttp {
                endpoint: endpoint.clone(),
            },
            Self::Socks5(endpoint) => ResolvedSiteRoute::ManualSocks5 {
                endpoint: endpoint.clone(),
            },
        }
    }

    fn key_fragment(&self) -> String {
        match self {
            Self::Http(endpoint) => format!("http:{}", sanitize_endpoint_for_key(endpoint)),
            Self::Socks5(endpoint) => format!("socks5h:{}", sanitize_endpoint_for_key(endpoint)),
        }
    }
}

#[derive(Clone)]
enum SitePattern {
    Exact(String),
    WildcardSuffix(String),
}

#[derive(Clone)]
struct CompiledSiteRule {
    canonical: String,
    pattern: SitePattern,
    action: NetworkSiteProxyAction,
}

impl NetworkOperationSnapshot {
    fn from_settings_with_pac(
        mut settings: NetworkSettings,
        pac_resolver: Option<Arc<dyn SystemPacResolver>>,
    ) -> Result<Self, NetworkPolicyError> {
        normalize_and_validate(&mut settings)?;
        let manual_proxy = if settings.requires_manual_proxy() {
            match settings.proxy.mode {
                NetworkProxyMode::ManualSocks5 => Some(ManualProxyTarget::Socks5(
                    manual_socks5_endpoint(&settings.proxy.host, settings.proxy.port),
                )),
                NetworkProxyMode::ManualHttp
                | NetworkProxyMode::Direct
                | NetworkProxyMode::System => Some(ManualProxyTarget::Http(manual_http_endpoint(
                    &settings.proxy.host,
                    settings.proxy.port,
                ))),
            }
        } else {
            None
        };
        let route = match settings.proxy.mode {
            NetworkProxyMode::Direct => NetworkRoute::Direct,
            NetworkProxyMode::System => NetworkRoute::System,
            NetworkProxyMode::ManualHttp => NetworkRoute::ManualHttp {
                endpoint: manual_http_endpoint(&settings.proxy.host, settings.proxy.port),
            },
            NetworkProxyMode::ManualSocks5 => NetworkRoute::ManualSocks5 {
                endpoint: manual_socks5_endpoint(&settings.proxy.host, settings.proxy.port),
            },
        };
        let compiled_rules = compile_site_rules(&settings.site_rules);
        Ok(Self {
            route,
            manual_proxy,
            site_rules: Arc::new(compiled_rules),
            pac_resolver,
            pac_cache: Arc::new(RwLock::new(PacResolutionCache::default())),
        })
    }

    pub fn with_route_override(&self, route_override: NetworkRouteOverride) -> Self {
        match route_override {
            NetworkRouteOverride::FollowGlobal => self.clone(),
            NetworkRouteOverride::Direct => Self {
                route: NetworkRoute::Direct,
                manual_proxy: None,
                site_rules: Arc::new(Vec::new()),
                pac_resolver: None,
                pac_cache: Arc::new(RwLock::new(PacResolutionCache::default())),
            },
            NetworkRouteOverride::System => Self {
                route: NetworkRoute::System,
                manual_proxy: None,
                site_rules: Arc::new(Vec::new()),
                pac_resolver: self.pac_resolver.clone(),
                pac_cache: Arc::clone(&self.pac_cache),
            },
        }
    }

    pub const fn mode(&self) -> NetworkProxyMode {
        match self.route {
            NetworkRoute::Direct => NetworkProxyMode::Direct,
            NetworkRoute::System => NetworkProxyMode::System,
            NetworkRoute::ManualHttp { .. } => NetworkProxyMode::ManualHttp,
            NetworkRoute::ManualSocks5 { .. } => NetworkProxyMode::ManualSocks5,
        }
    }

    pub const fn source(&self) -> &'static str {
        match self.route {
            NetworkRoute::Direct => "none",
            NetworkRoute::System => "system",
            NetworkRoute::ManualHttp { .. } | NetworkRoute::ManualSocks5 { .. } => "configured",
        }
    }

    pub fn has_site_rules(&self) -> bool {
        !self.site_rules.is_empty()
    }

    pub fn uses_system_proxy(&self) -> bool {
        matches!(self.route, NetworkRoute::System)
            || self
                .site_rules
                .iter()
                .any(|rule| rule.action == NetworkSiteProxyAction::System)
    }

    /// Resolves the effective outbound route for a target host (exact match > longest `*.domain`
    /// wildcard > global mode fallback).
    pub fn resolve_route_for_host(&self, host: &str) -> ResolvedSiteRoute {
        let normalized_host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if !normalized_host.is_empty()
            && let Some(action) = match_site_rule(&self.site_rules, &normalized_host)
        {
            return match action {
                NetworkSiteProxyAction::Direct => ResolvedSiteRoute::Direct,
                NetworkSiteProxyAction::System => ResolvedSiteRoute::System,
                NetworkSiteProxyAction::UseProxy => self.manual_proxy.as_ref().map_or_else(
                    || self.global_resolved_route(),
                    ManualProxyTarget::to_resolved,
                ),
            };
        }
        self.global_resolved_route()
    }

    pub fn resolve_route_for_url(&self, url: &Url) -> ResolvedSiteRoute {
        url.host_str().map_or_else(
            || self.global_resolved_route(),
            |host| self.resolve_route_for_host(host),
        )
    }

    pub fn resolve_route_for_url_str(&self, target_url: &str) -> ResolvedSiteRoute {
        Url::parse(target_url).map_or_else(
            |_| self.global_resolved_route(),
            |url| self.resolve_route_for_url(&url),
        )
    }

    fn global_resolved_route(&self) -> ResolvedSiteRoute {
        match &self.route {
            NetworkRoute::Direct => ResolvedSiteRoute::Direct,
            NetworkRoute::System => ResolvedSiteRoute::System,
            NetworkRoute::ManualHttp { endpoint } => ResolvedSiteRoute::ManualHttp {
                endpoint: endpoint.clone(),
            },
            NetworkRoute::ManualSocks5 { endpoint } => ResolvedSiteRoute::ManualSocks5 {
                endpoint: endpoint.clone(),
            },
        }
    }

    /// Pre-evaluates the Windows PAC/WPAD system proxy asynchronously for `target_url` and stores
    /// the bounded result in this snapshot's cache so `reqwest::Proxy::custom` remains synchronous.
    pub async fn prewarm_system_proxy(&self, target_url: &str) {
        let Ok(url) = Url::parse(target_url) else {
            return;
        };
        if self.resolve_route_for_url(&url) != ResolvedSiteRoute::System {
            return;
        }
        let Some(resolver) = self.pac_resolver.as_ref() else {
            return;
        };
        let Some(cache_key) = pac_cache_key(&url) else {
            return;
        };
        if self.lookup_pac_cache(&url).is_some() {
            return;
        }
        let Some(resolved) = resolver.resolve_for_url(target_url).await else {
            return;
        };
        let proxy_url = select_pac_proxy_url(&resolved);
        if let Ok(mut cache) = self.pac_cache.write() {
            cache.insert(cache_key, proxy_url);
        }
    }

    fn lookup_pac_cache(&self, target_url: &Url) -> Option<Option<Url>> {
        let key = pac_cache_key(target_url)?;
        self.pac_cache.read().ok().and_then(|cache| cache.get(&key))
    }

    fn resolve_system_proxy_cached(
        &self,
        target_url: &Url,
        #[cfg(windows)] static_proxy: Option<&WindowsSystemProxy>,
        #[cfg(not(windows))] static_matcher: Option<&system_matcher::Matcher>,
    ) -> Option<Url> {
        if let Some(cached) = self.lookup_pac_cache(target_url) {
            return cached;
        }
        #[cfg(windows)]
        {
            static_proxy.and_then(|cfg| cfg.resolve_url(target_url))
        }
        #[cfg(not(windows))]
        {
            let matcher = static_matcher?;
            let uri: http::Uri = target_url.as_str().parse().ok()?;
            let intercepted = matcher.intercept(&uri)?;
            Url::parse(&intercepted.uri().to_string()).ok()
        }
    }

    /// Stable identity of the outbound route, used to decide whether a built
    /// client can be reused. Two snapshots with equal keys build equivalent
    /// clients. Credentials are never emitted in plaintext.
    pub fn route_key(&self) -> String {
        let mut base = match &self.route {
            NetworkRoute::Direct => "direct".to_owned(),
            NetworkRoute::System => "system".to_owned(),
            NetworkRoute::ManualHttp { endpoint } => {
                format!("manual_http:{}", sanitize_endpoint_for_key(endpoint))
            }
            NetworkRoute::ManualSocks5 { endpoint } => {
                format!("manual_socks5:{}", sanitize_endpoint_for_key(endpoint))
            }
        };
        if self.pac_resolver.is_some() && self.uses_system_proxy() {
            base.push_str("|pac");
        }
        if self.site_rules.is_empty() {
            return base;
        }
        let rules_hash = fingerprint_site_rules(&self.site_rules, self.manual_proxy.as_ref());
        format!("{base}|rules:{rules_hash:016x}")
    }

    pub fn build_client(&self, builder: ClientBuilder) -> Result<Client, NetworkPolicyError> {
        #[cfg(windows)]
        let system_proxy = self
            .uses_system_proxy()
            .then(|| Arc::new(WindowsSystemProxy::from_registry()));
        #[cfg(not(windows))]
        let system_proxy = self
            .uses_system_proxy()
            .then(|| Arc::new(system_matcher::Matcher::from_system()));
        self.build_client_with_system_proxy(builder, system_proxy)
    }

    fn build_client_with_system_proxy(
        &self,
        builder: ClientBuilder,
        #[cfg(windows)] system_proxy: Option<Arc<WindowsSystemProxy>>,
        #[cfg(not(windows))] system_proxy: Option<Arc<system_matcher::Matcher>>,
    ) -> Result<Client, NetworkPolicyError> {
        let builder =
            if self.site_rules.is_empty() {
                match &self.route {
                    NetworkRoute::Direct => builder.no_proxy(),
                    NetworkRoute::System => {
                        #[cfg(windows)]
                        {
                            let builder = builder.no_proxy();
                            if self.pac_resolver.is_some()
                                || system_proxy.as_ref().is_some_and(|cfg| cfg.is_enabled())
                            {
                                let snapshot = self.clone();
                                builder.proxy(reqwest::Proxy::custom(move |target_url| {
                                    snapshot.resolve_system_proxy_cached(
                                        target_url,
                                        system_proxy.as_deref(),
                                    )
                                }))
                            } else {
                                builder
                            }
                        }
                        #[cfg(not(windows))]
                        {
                            if self.pac_resolver.is_some() {
                                let snapshot = self.clone();
                                builder.no_proxy().proxy(reqwest::Proxy::custom(
                                    move |target_url| {
                                        snapshot.resolve_system_proxy_cached(
                                            target_url,
                                            system_proxy.as_deref(),
                                        )
                                    },
                                ))
                            } else {
                                let _ = system_proxy;
                                builder
                            }
                        }
                    }
                    NetworkRoute::ManualHttp { endpoint }
                    | NetworkRoute::ManualSocks5 { endpoint } => builder
                        .no_proxy()
                        .proxy(reqwest::Proxy::all(endpoint).map_err(NetworkPolicyError::Client)?),
                }
            } else {
                let router = self.clone();
                builder
                    .no_proxy()
                    .proxy(reqwest::Proxy::custom(move |target_url| {
                        match router.resolve_route_for_url(target_url) {
                            ResolvedSiteRoute::Direct => None,
                            ResolvedSiteRoute::ManualHttp { endpoint }
                            | ResolvedSiteRoute::ManualSocks5 { endpoint } => {
                                Url::parse(&endpoint).ok()
                            }
                            ResolvedSiteRoute::System => router
                                .resolve_system_proxy_cached(target_url, system_proxy.as_deref()),
                        }
                    }))
            };
        builder
            // Multi-segment transfers hammer one host concurrently; keep idle
            // connections alive so segment rebalances reuse TLS sessions
            // instead of re-handshaking.
            .pool_max_idle_per_host(16)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .build()
            .map_err(NetworkPolicyError::Client)
    }

    pub fn build_client_for_url(
        &self,
        builder: ClientBuilder,
        _target_url: &str,
    ) -> Result<Client, NetworkPolicyError> {
        self.build_client(builder)
    }
}

pub const fn proxy_mode_name(mode: NetworkProxyMode) -> &'static str {
    match mode {
        NetworkProxyMode::Direct => "direct",
        NetworkProxyMode::System => "system",
        NetworkProxyMode::ManualHttp => "manual_http",
        NetworkProxyMode::ManualSocks5 => "manual_socks5",
    }
}

fn normalize_and_validate(settings: &mut NetworkSettings) -> Result<(), NetworkPolicyError> {
    settings.normalize();
    settings
        .validate()
        .map_err(NetworkPolicyError::InvalidSettings)
}

fn manual_http_endpoint(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("http://[{host}]:{port}")
    } else {
        format!("http://{host}:{port}")
    }
}

fn manual_socks5_endpoint(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("socks5h://[{host}]:{port}")
    } else {
        format!("socks5h://{host}:{port}")
    }
}

fn sanitize_endpoint_for_key(endpoint: &str) -> String {
    let Ok(mut parsed) = Url::parse(endpoint) else {
        return "invalid".to_owned();
    };
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    match (parsed.host_str(), parsed.port()) {
        (Some(host), Some(port)) => format!("{}://{host}:{port}", parsed.scheme()),
        (Some(host), None) => format!("{}://{host}", parsed.scheme()),
        _ => parsed.scheme().to_owned(),
    }
}

fn compile_site_rules(rules: &[NetworkSiteProxyRule]) -> Vec<CompiledSiteRule> {
    rules
        .iter()
        .filter(|rule| rule.enabled)
        .filter_map(|rule| {
            let canonical = normalize_site_proxy_pattern(&rule.pattern);
            if canonical.is_empty() {
                return None;
            }
            let pattern = if let Some(suffix) = canonical.strip_prefix("*.") {
                SitePattern::WildcardSuffix(suffix.to_owned())
            } else {
                SitePattern::Exact(canonical.clone())
            };
            Some(CompiledSiteRule {
                canonical,
                pattern,
                action: rule.action,
            })
        })
        .collect()
}

fn match_site_rule(rules: &[CompiledSiteRule], host: &str) -> Option<NetworkSiteProxyAction> {
    let mut best_wildcard: Option<(usize, NetworkSiteProxyAction)> = None;
    for rule in rules {
        match &rule.pattern {
            SitePattern::Exact(exact) => {
                if host == exact {
                    return Some(rule.action);
                }
            }
            SitePattern::WildcardSuffix(suffix) => {
                if host.len() > suffix.len()
                    && host.ends_with(suffix.as_str())
                    && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
                {
                    let len = suffix.len();
                    if best_wildcard.is_none_or(|(best_len, _)| len > best_len) {
                        best_wildcard = Some((len, rule.action));
                    }
                }
            }
        }
    }
    best_wildcard.map(|(_, action)| action)
}

fn fingerprint_site_rules(
    rules: &[CompiledSiteRule],
    manual_proxy: Option<&ManualProxyTarget>,
) -> u64 {
    // 64-bit FNV-1a over canonical rule ordering + non-secret manual endpoint kind.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    };
    if let Some(target) = manual_proxy {
        feed(target.key_fragment().as_bytes());
    }
    for rule in rules {
        feed(rule.canonical.as_bytes());
        feed(rule.action.diagnostic_name().as_bytes());
    }
    hash
}

#[derive(Debug, Error)]
pub enum NetworkPolicyError {
    #[error("invalid network settings: {0}")]
    InvalidSettings(String),
    #[error("network policy lock is poisoned")]
    LockPoisoned,
    #[error("could not build HTTP client: {0}")]
    Client(#[source] reqwest::Error),
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    use nxtools_core::{
        NetworkProxySettings, NetworkSettings, NetworkSiteProxyAction, NetworkSiteProxyRule,
    };

    use super::*;

    fn accept_bounded(listener: TcpListener) -> std::net::TcpStream {
        listener.set_nonblocking(true).expect("bounded listener");
        let deadline = Instant::now() + Duration::from_secs(3);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "route fixture accept deadline");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("route fixture accept failed: {error}"),
            }
        };
        stream
            .set_nonblocking(false)
            .expect("blocking fixture socket");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("read deadline");
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .expect("write deadline");
        stream
    }

    #[test]
    fn operation_snapshot_is_immutable_across_policy_updates() {
        let policy = NetworkPolicy::new(NetworkSettings::default()).expect("direct policy");
        let active = policy.snapshot().expect("active snapshot");

        policy
            .update(NetworkSettings {
                proxy: NetworkProxySettings {
                    mode: NetworkProxyMode::ManualHttp,
                    host: "127.0.0.1".into(),
                    port: 3128,
                },
                site_rules: Vec::new(),
            })
            .expect("update policy");
        let next = policy.snapshot().expect("next snapshot");

        assert_eq!(active.mode(), NetworkProxyMode::Direct);
        assert_eq!(next.mode(), NetworkProxyMode::ManualHttp);
    }

    #[test]
    fn p1_site_rule_matching_precedence_and_socks5_endpoints() {
        let policy = NetworkPolicy::new(NetworkSettings {
            proxy: NetworkProxySettings {
                mode: NetworkProxyMode::ManualSocks5,
                host: "::1".into(),
                port: 1080,
            },
            site_rules: vec![
                NetworkSiteProxyRule {
                    pattern: "*.example.com".into(),
                    action: NetworkSiteProxyAction::Direct,
                    enabled: true,
                },
                NetworkSiteProxyRule {
                    pattern: "*.cn.example.com".into(),
                    action: NetworkSiteProxyAction::System,
                    enabled: true,
                },
                NetworkSiteProxyRule {
                    pattern: "api.cn.example.com".into(),
                    action: NetworkSiteProxyAction::UseProxy,
                    enabled: true,
                },
                NetworkSiteProxyRule {
                    pattern: "disabled.example.com".into(),
                    action: NetworkSiteProxyAction::System,
                    enabled: false,
                },
            ],
        })
        .expect("valid socks5 policy with site rules");
        let snapshot = policy.snapshot().expect("snapshot");

        assert_eq!(snapshot.mode(), NetworkProxyMode::ManualSocks5);
        assert_eq!(
            snapshot.resolve_route_for_host("API.CN.EXAMPLE.COM."),
            ResolvedSiteRoute::ManualSocks5 {
                endpoint: "socks5h://[::1]:1080".into()
            }
        );
        assert_eq!(
            snapshot.resolve_route_for_host("cdn.cn.example.com"),
            ResolvedSiteRoute::System
        );
        assert_eq!(
            snapshot.resolve_route_for_host("sub.example.com"),
            ResolvedSiteRoute::Direct
        );
        // Disabled rule does not match exact host; wildcard *.example.com still applies.
        assert_eq!(
            snapshot.resolve_route_for_host("disabled.example.com"),
            ResolvedSiteRoute::Direct
        );
        // Bare apex does not match *.example.com -> falls back to global ManualSocks5.
        assert_eq!(
            snapshot.resolve_route_for_host("example.com"),
            ResolvedSiteRoute::ManualSocks5 {
                endpoint: "socks5h://[::1]:1080".into()
            }
        );
        // Unrelated host falls back to global ManualSocks5.
        assert_eq!(
            snapshot.resolve_route_for_host("github.com"),
            ResolvedSiteRoute::ManualSocks5 {
                endpoint: "socks5h://[::1]:1080".into()
            }
        );

        let key_with_rules = snapshot.route_key();
        assert!(key_with_rules.starts_with("manual_socks5:socks5h://[::1]:1080|rules:"));

        // Changing a rule must change route_key so cached clients invalidate.
        policy
            .update(NetworkSettings {
                proxy: NetworkProxySettings {
                    mode: NetworkProxyMode::ManualSocks5,
                    host: "::1".into(),
                    port: 1080,
                },
                site_rules: vec![NetworkSiteProxyRule {
                    pattern: "*.example.com".into(),
                    action: NetworkSiteProxyAction::Direct,
                    enabled: true,
                }],
            })
            .expect("updated rules");
        let updated_key = policy.snapshot().expect("updated snapshot").route_key();
        assert_ne!(key_with_rules, updated_key);
    }

    #[test]
    fn p1_socks5_client_builds_cleanly() {
        let policy = NetworkPolicy::new(NetworkSettings {
            proxy: NetworkProxySettings {
                mode: NetworkProxyMode::ManualSocks5,
                host: "127.0.0.1".into(),
                port: 1080,
            },
            site_rules: Vec::new(),
        })
        .expect("socks5 policy");
        let snapshot = policy.snapshot().expect("snapshot");
        assert_eq!(
            snapshot.resolve_route_for_url_str("https://github.com/file.zip"),
            ResolvedSiteRoute::ManualSocks5 {
                endpoint: "socks5h://127.0.0.1:1080".into()
            }
        );
        assert!(snapshot.build_client(Client::builder()).is_ok());
    }

    #[tokio::test]
    async fn manual_snapshot_routes_a_real_http_request_through_the_proxy() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind proxy fixture");
        let address = listener.local_addr().expect("proxy fixture address");
        let fixture = std::thread::spawn(move || {
            let mut stream = accept_bounded(listener);
            let mut request = [0_u8; 4096];
            let read = stream.read(&mut request).expect("read proxied request");
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(
                request.starts_with("GET http://example.invalid/network-policy HTTP/1.1"),
                "proxy must receive the absolute request target: {request}"
            );
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nproxied",
                )
                .expect("write proxy response");
        });
        let policy = NetworkPolicy::new(NetworkSettings {
            proxy: NetworkProxySettings {
                mode: NetworkProxyMode::ManualHttp,
                host: address.ip().to_string(),
                port: address.port(),
            },
            site_rules: Vec::new(),
        })
        .expect("manual policy");
        let response = policy
            .snapshot()
            .expect("manual snapshot")
            .build_client(
                reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(2))
                    .read_timeout(Duration::from_secs(2)),
            )
            .expect("proxied client")
            .get("http://example.invalid/network-policy")
            .send()
            .await
            .expect("proxied request");
        assert_eq!(response.bytes().await.expect("response body"), "proxied");
        fixture.join().expect("join proxy fixture");
    }

    #[tokio::test]
    async fn p1_site_rules_route_direct_and_proxied_hosts_including_cross_domain_redirect() {
        let proxy_listener = TcpListener::bind("127.0.0.1:0").expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let direct_listener = TcpListener::bind("127.0.0.1:0").expect("bind direct origin");
        let direct_addr = direct_listener.local_addr().expect("direct addr");

        let direct_port = direct_addr.port();
        let proxy_thread = std::thread::spawn(move || {
            let mut stream = accept_bounded(proxy_listener);
            let mut request = [0_u8; 4096];
            let read = stream.read(&mut request).expect("read proxied request");
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(
                request.starts_with("GET http://proxied.example.invalid/start HTTP/1.1"),
                "proxied host must go through proxy: {request}"
            );
            let redirect = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://mirror.cn.invalid:{direct_port}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream
                .write_all(redirect.as_bytes())
                .expect("write redirect response");
        });

        let direct_thread = std::thread::spawn(move || {
            let mut stream = accept_bounded(direct_listener);
            let mut request = [0_u8; 4096];
            let read = stream.read(&mut request).expect("read direct request");
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(
                request.starts_with("GET /final HTTP/1.1"),
                "direct site rule must bypass proxy after cross-domain redirect: {request}"
            );
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\ndirect-hit",
                )
                .expect("write direct response");
        });

        let policy = NetworkPolicy::new(NetworkSettings {
            proxy: NetworkProxySettings {
                mode: NetworkProxyMode::ManualHttp,
                host: proxy_addr.ip().to_string(),
                port: proxy_addr.port(),
            },
            site_rules: vec![NetworkSiteProxyRule {
                pattern: "*.cn.invalid".into(),
                action: NetworkSiteProxyAction::Direct,
                enabled: true,
            }],
        })
        .expect("policy with direct override");

        let client = policy
            .snapshot()
            .expect("snapshot")
            .build_client(
                Client::builder()
                    .resolve("mirror.cn.invalid", direct_addr)
                    .connect_timeout(Duration::from_secs(2))
                    .read_timeout(Duration::from_secs(2)),
            )
            .expect("routed client");

        let response = client
            .get("http://proxied.example.invalid/start")
            .send()
            .await
            .expect("redirected request");
        assert_eq!(response.bytes().await.expect("body"), "direct-hit");
        proxy_thread.join().expect("join proxy");
        direct_thread.join().expect("join direct");
    }

    #[tokio::test]
    async fn direct_and_system_routes_use_real_requests_with_an_injected_resolver() {
        for mode in [NetworkProxyMode::Direct, NetworkProxyMode::System] {
            let listener = TcpListener::bind("127.0.0.1:0").expect("route fixture");
            let address = listener.local_addr().expect("route address");
            let fixture = std::thread::spawn(move || {
                let mut stream = accept_bounded(listener);
                let mut bytes = [0u8; 4096];
                let count = stream.read(&mut bytes).expect("actual request");
                let request = String::from_utf8_lossy(&bytes[..count]);
                match mode {
                    NetworkProxyMode::Direct => {
                        assert!(request.starts_with("GET /route-check HTTP/1.1"))
                    }
                    NetworkProxyMode::System => {
                        assert!(request.starts_with("GET http://example.invalid:"))
                    }
                    _ => unreachable!(),
                }
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .expect("response");
            });
            let policy = NetworkPolicy::new(NetworkSettings {
                proxy: NetworkProxySettings {
                    mode,
                    ..Default::default()
                },
                site_rules: Vec::new(),
            })
            .expect("policy");
            let builder = Client::builder()
                .resolve("example.invalid", address)
                .timeout(Duration::from_secs(2));
            #[cfg(windows)]
            let client = {
                let injected = Arc::new(WindowsSystemProxy::parse(
                    true,
                    &format!("http={address};https={address}"),
                    "<local>;192.168.*",
                ));
                policy
                    .snapshot()
                    .expect("snapshot")
                    .build_client_with_system_proxy(builder, Some(injected))
                    .expect("client")
            };
            #[cfg(not(windows))]
            let client = {
                let builder = builder.proxy(
                    reqwest::Proxy::all(format!("http://{address}")).expect("injected resolver"),
                );
                policy
                    .snapshot()
                    .expect("snapshot")
                    .build_client(builder)
                    .expect("client")
            };
            let response = client
                .get(format!(
                    "http://example.invalid:{}/route-check",
                    address.port()
                ))
                .send()
                .await
                .expect("routed request");
            assert_eq!(response.bytes().await.expect("body"), "ok");
            fixture.join().expect("join bounded route fixture");
        }
    }

    #[test]
    fn route_override_forces_direct_or_system_over_global_and_site_rules() {
        let policy = NetworkPolicy::new(NetworkSettings {
            proxy: NetworkProxySettings {
                mode: NetworkProxyMode::ManualHttp,
                host: "127.0.0.1".into(),
                port: 7890,
            },
            site_rules: vec![NetworkSiteProxyRule {
                pattern: "*.github.com".into(),
                action: NetworkSiteProxyAction::UseProxy,
                enabled: true,
            }],
        })
        .expect("policy");
        let base = policy.snapshot().expect("base");
        assert_eq!(base.mode(), NetworkProxyMode::ManualHttp);

        let direct = policy
            .snapshot_for_route(NetworkRouteOverride::Direct)
            .expect("direct");
        assert_eq!(direct.mode(), NetworkProxyMode::Direct);
        assert_eq!(direct.route_key(), "direct");
        assert_eq!(
            direct.resolve_route_for_url_str("https://objects.github.com/file.zip"),
            ResolvedSiteRoute::Direct
        );

        let system = policy
            .snapshot_for_route(NetworkRouteOverride::System)
            .expect("system");
        assert_eq!(system.mode(), NetworkProxyMode::System);
        assert_eq!(system.route_key(), "system");
        assert_eq!(
            system.resolve_route_for_url_str("https://objects.github.com/file.zip"),
            ResolvedSiteRoute::System
        );
    }

    #[test]
    fn windows_system_proxy_parses_per_protocol_and_bypass_rules() {
        let cfg = WindowsSystemProxy::parse(
            true,
            "http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:1080",
            "<local>;*.corp.local;10.*;192.168.*",
        );
        assert_eq!(
            cfg.resolve_url(&Url::parse("http://example.com/a").expect("valid fixture URL"))
                .map(|u| u.to_string()),
            Some("http://127.0.0.1:7890/".to_owned())
        );
        assert_eq!(
            cfg.resolve_url(&Url::parse("https://github.com/a").expect("valid fixture URL"))
                .map(|u| u.to_string()),
            Some("http://127.0.0.1:7891/".to_owned())
        );
        assert!(
            cfg.resolve_url(&Url::parse("http://intranet/a").expect("valid fixture URL"))
                .is_none()
        );
        assert!(
            cfg.resolve_url(&Url::parse("http://localhost:8080/a").expect("valid fixture URL"))
                .is_none()
        );
        assert!(
            cfg.resolve_url(&Url::parse("https://git.corp.local/a").expect("valid fixture URL"))
                .is_none()
        );
        assert!(
            cfg.resolve_url(&Url::parse("http://192.168.1.50/a").expect("valid fixture URL"))
                .is_none()
        );
        assert!(
            cfg.resolve_url(&Url::parse("http://10.0.0.5/a").expect("valid fixture URL"))
                .is_none()
        );

        let socks_only = WindowsSystemProxy::parse(true, "socks=127.0.0.1:10808", "");
        assert_eq!(
            socks_only
                .resolve_url(&Url::parse("https://github.com/a").expect("valid fixture URL"))
                .map(|u| u.to_string()),
            Some("socks5h://127.0.0.1:10808".to_owned())
        );

        let disabled = WindowsSystemProxy::parse(false, "127.0.0.1:7890", "");
        assert!(!disabled.is_enabled());
        assert!(
            disabled
                .resolve_url(&Url::parse("https://github.com/a").expect("valid fixture URL"))
                .is_none()
        );

        let pac_only = WindowsSystemProxy::parse_with_auto_config(
            false,
            "",
            "",
            Some("http://127.0.0.1:8080/proxy.pac"),
        );
        assert!(pac_only.is_enabled());
        assert_eq!(
            pac_only.auto_config_url(),
            Some("http://127.0.0.1:8080/proxy.pac")
        );
        assert!(
            pac_only
                .resolve_url(&Url::parse("https://github.com/a").expect("valid fixture URL"))
                .is_none()
        );
    }

    #[tokio::test]
    async fn pac_resolver_prewarm_caches_socks5h_and_direct_and_invalidates_on_generation_bump() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct FakePacResolver {
            calls: AtomicUsize,
            endpoint: String,
        }

        impl SystemPacResolver for FakePacResolver {
            fn resolve_for_url<'a>(&'a self, target_url: &'a str) -> SystemPacFuture<'a> {
                let count = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
                let endpoint = self.endpoint.clone();
                let is_direct = target_url.contains("direct.invalid");
                Box::pin(async move {
                    let _ = count;
                    if is_direct {
                        Some(ResolvedSystemProxy {
                            decision: SystemProxyRouteDecision::Direct,
                            endpoints: Vec::new(),
                            fallback_direct: false,
                            source: "wpad".into(),
                        })
                    } else {
                        Some(ResolvedSystemProxy {
                            decision: SystemProxyRouteDecision::Proxy,
                            endpoints: vec![endpoint],
                            fallback_direct: false,
                            source: "pac_url".into(),
                        })
                    }
                })
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind pac proxy fixture");
        let proxy_addr = listener.local_addr().expect("pac proxy addr");
        let fixture = std::thread::spawn(move || {
            let mut stream = accept_bounded(listener);
            let mut request = [0_u8; 4096];
            let read = stream.read(&mut request).expect("read pac-routed request");
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(
                request.starts_with("GET http://pac-target.invalid/file.bin HTTP/1.1"),
                "PAC proxy must receive absolute target: {request}"
            );
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\npac-hit",
                )
                .expect("write pac proxy response");
        });

        let policy = NetworkPolicy::new(NetworkSettings {
            proxy: NetworkProxySettings {
                mode: NetworkProxyMode::System,
                ..Default::default()
            },
            site_rules: Vec::new(),
        })
        .expect("system policy");
        let cloned_policy = policy.clone();
        let before_gen = cloned_policy.generation();
        let resolver = Arc::new(FakePacResolver {
            calls: AtomicUsize::new(0),
            endpoint: format!("http://{proxy_addr}"),
        });
        policy.set_system_pac_resolver(Some(resolver.clone()));
        assert!(cloned_policy.generation() > before_gen);

        let snapshot = cloned_policy.snapshot().expect("snapshot with pac");
        assert!(snapshot.route_key().contains("|pac"));

        // Prewarm twice for same (scheme, host, port): second call hits cache.
        snapshot
            .prewarm_system_proxy("http://pac-target.invalid/file.bin")
            .await;
        snapshot
            .prewarm_system_proxy("http://pac-target.invalid/other.bin")
            .await;
        assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);

        // Prewarm direct negative entry: cached as None.
        snapshot
            .prewarm_system_proxy("https://direct.invalid/resource")
            .await;
        assert_eq!(resolver.calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            snapshot.lookup_pac_cache(
                &Url::parse("https://direct.invalid/another").expect("valid fixture URL")
            ),
            Some(None)
        );

        let client = snapshot
            .build_client_with_system_proxy(
                Client::builder()
                    .connect_timeout(Duration::from_secs(2))
                    .read_timeout(Duration::from_secs(2)),
                #[cfg(windows)]
                Some(Arc::new(WindowsSystemProxy::default())),
                #[cfg(not(windows))]
                None,
            )
            .expect("client with pac");
        let response = client
            .get("http://pac-target.invalid/file.bin")
            .send()
            .await
            .expect("pac proxied request");
        assert_eq!(response.bytes().await.expect("body"), "pac-hit");
        fixture.join().expect("join pac fixture");

        // Verify socks5:// normalizes to socks5h://.
        let socks_resolved = ResolvedSystemProxy {
            decision: SystemProxyRouteDecision::Proxy,
            endpoints: vec!["socks5://127.0.0.1:1080".into()],
            fallback_direct: false,
            source: "pac_url".into(),
        };
        assert_eq!(
            select_pac_proxy_url(&socks_resolved).map(|u| u.to_string()),
            Some("socks5h://127.0.0.1:1080".to_owned())
        );
    }
}

fn pac_cache_key(url: &Url) -> Option<(String, String, u16)> {
    let host = url
        .host_str()?
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    Some((
        url.scheme().to_ascii_lowercase(),
        host,
        url.port_or_known_default().unwrap_or(0),
    ))
}

fn select_pac_proxy_url(resolved: &ResolvedSystemProxy) -> Option<Url> {
    if resolved.decision == SystemProxyRouteDecision::Direct {
        return None;
    }
    resolved
        .endpoints
        .iter()
        .find_map(|endpoint| parse_pac_endpoint_url(endpoint))
}

fn parse_pac_endpoint_url(raw: &str) -> Option<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return None;
    }
    let normalized = if let Some(rest) = trimmed.strip_prefix("socks5://") {
        format!("socks5h://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("socks://") {
        format!("socks5h://{rest}")
    } else {
        trimmed.to_owned()
    };
    let parsed = Url::parse(&normalized).ok()?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.host_str().is_none() {
        return None;
    }
    matches!(
        parsed.scheme(),
        "http" | "https" | "socks5h" | "socks4" | "socks4a"
    )
    .then_some(parsed)
}

/// Pure-safe Windows Internet Settings proxy snapshot (`ProxyEnable`, `ProxyServer`,
/// `ProxyOverride`, `AutoConfigURL`). Reads Windows' own settings directly instead of letting stale
/// `HTTP_PROXY`/`HTTPS_PROXY` environment variables override system proxy mode, and
/// supports per-protocol `http=/https=/socks=` entries plus `<local>` and wildcard bypasses.
#[derive(Clone, Debug, Default)]
struct WindowsSystemProxy {
    enabled: bool,
    auto_config_url: Option<String>,
    all_proxy: Option<Url>,
    http_proxy: Option<Url>,
    https_proxy: Option<Url>,
    socks_proxy: Option<Url>,
    bypass_local: bool,
    bypass_patterns: Vec<String>,
}

impl WindowsSystemProxy {
    #[cfg(windows)]
    fn from_registry() -> Self {
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let Ok(settings) =
            hkcu.open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        else {
            return Self::default();
        };
        let enable: u32 = settings.get_value("ProxyEnable").unwrap_or(0);
        let auto_config_url: Option<String> = settings
            .get_value::<String, _>("AutoConfigURL")
            .ok()
            .map(|url| url.trim().to_owned())
            .filter(|url| !url.is_empty());
        let server: String = if enable != 0 {
            settings.get_value("ProxyServer").unwrap_or_default()
        } else {
            String::new()
        };
        let override_list: String = if enable != 0 {
            settings.get_value("ProxyOverride").unwrap_or_default()
        } else {
            String::new()
        };
        Self::parse_with_auto_config(
            enable != 0,
            &server,
            &override_list,
            auto_config_url.as_deref(),
        )
    }

    #[cfg(test)]
    fn parse(enabled: bool, server: &str, override_list: &str) -> Self {
        Self::parse_with_auto_config(enabled, server, override_list, None)
    }

    fn parse_with_auto_config(
        enabled: bool,
        server: &str,
        override_list: &str,
        auto_config_url: Option<&str>,
    ) -> Self {
        let mut parsed = Self {
            auto_config_url: auto_config_url
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(str::to_owned),
            ..Self::default()
        };
        if !enabled {
            return parsed;
        }
        let server = server.trim();
        if server.is_empty() {
            return parsed;
        }
        parsed.enabled = true;
        if server.contains('=') {
            for entry in server.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let Some((proto, addr)) = entry.split_once('=') else {
                    continue;
                };
                let proto = proto.trim().to_ascii_lowercase();
                let addr = addr.trim();
                if addr.is_empty() {
                    continue;
                }
                match proto.as_str() {
                    "http" => parsed.http_proxy = parse_windows_proxy_url(addr, "http"),
                    "https" => parsed.https_proxy = parse_windows_proxy_url(addr, "http"),
                    "socks" | "socks5" | "socks5h" => {
                        parsed.socks_proxy = parse_windows_proxy_url(addr, "socks5h")
                    }
                    "socks4" | "socks4a" => {
                        parsed.socks_proxy = parse_windows_proxy_url(addr, &proto)
                    }
                    _ => {}
                }
            }
        } else {
            parsed.all_proxy = parse_windows_proxy_url(server, "http");
        }
        if parsed.all_proxy.is_none()
            && parsed.http_proxy.is_none()
            && parsed.https_proxy.is_none()
            && parsed.socks_proxy.is_none()
        {
            parsed.enabled = false;
            return parsed;
        }
        for raw in override_list
            .split([';', ','])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if raw.eq_ignore_ascii_case("<local>") {
                parsed.bypass_local = true;
            } else {
                parsed.bypass_patterns.push(raw.to_ascii_lowercase());
            }
        }
        parsed
    }

    fn is_enabled(&self) -> bool {
        self.enabled || self.auto_config_url.is_some()
    }

    #[cfg(test)]
    fn auto_config_url(&self) -> Option<&str> {
        self.auto_config_url.as_deref()
    }

    fn resolve_url(&self, target: &Url) -> Option<Url> {
        if !self.enabled {
            return None;
        }
        if let Some(host) = target.host_str()
            && self.is_bypassed(host, target.port_or_known_default())
        {
            return None;
        }
        let scheme = target.scheme();
        if scheme.eq_ignore_ascii_case("https") {
            self.https_proxy
                .clone()
                .or_else(|| self.all_proxy.clone())
                .or_else(|| self.socks_proxy.clone())
        } else if scheme.eq_ignore_ascii_case("http") {
            self.http_proxy
                .clone()
                .or_else(|| self.all_proxy.clone())
                .or_else(|| self.socks_proxy.clone())
        } else {
            self.all_proxy.clone().or_else(|| self.socks_proxy.clone())
        }
    }

    fn is_bypassed(&self, host: &str, port: Option<u16>) -> bool {
        let host_lc = host.trim_matches(['[', ']']).to_ascii_lowercase();
        if self.bypass_local
            && (!host_lc.contains('.')
                || host_lc == "localhost"
                || host_lc == "127.0.0.1"
                || host_lc == "::1")
        {
            return true;
        }
        let host_with_port = port.map(|p| format!("{host_lc}:{p}"));
        for pattern in &self.bypass_patterns {
            let pat = pattern
                .strip_prefix("http://")
                .or_else(|| pattern.strip_prefix("https://"))
                .unwrap_or(pattern);
            if pat.is_empty() {
                continue;
            }
            if let Some(suffix) = pat.strip_prefix("*.") {
                if host_lc == suffix
                    || (host_lc.ends_with(suffix)
                        && host_lc.as_bytes().get(host_lc.len() - suffix.len() - 1) == Some(&b'.'))
                {
                    return true;
                }
                continue;
            }
            if let Some(suffix) = pat.strip_prefix('.') {
                if host_lc == suffix
                    || (host_lc.ends_with(suffix)
                        && host_lc.as_bytes().get(host_lc.len() - suffix.len() - 1) == Some(&b'.'))
                {
                    return true;
                }
                continue;
            }
            if pat.contains('*') {
                if wildcard_match(pat, &host_lc)
                    || host_with_port
                        .as_deref()
                        .is_some_and(|hp| wildcard_match(pat, hp))
                {
                    return true;
                }
                continue;
            }
            if host_lc == pat || host_with_port.as_deref() == Some(pat) {
                return true;
            }
        }
        false
    }
}

fn parse_windows_proxy_url(raw: &str, default_scheme: &str) -> Option<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("://") {
        Url::parse(trimmed).ok()
    } else {
        Url::parse(&format!("{default_scheme}://{trimmed}")).ok()
    }
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi = None;
    let mut star_ti = 0usize;
    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}
