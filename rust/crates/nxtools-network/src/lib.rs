use std::sync::{Arc, RwLock};
use std::time::Duration;

use hyper_util::client::proxy::matcher as system_matcher;
use nxtools_core::{
    NetworkProxyMode, NetworkSettings, NetworkSiteProxyAction, NetworkSiteProxyRule,
    normalize_site_proxy_pattern,
};
use reqwest::{Client, ClientBuilder, Url};
use thiserror::Error;

/// Product-wide outbound HTTP policy.
///
/// Consumers freeze an immutable snapshot at the start of an operation. Updating the policy only
/// changes snapshots created afterwards, so one operation cannot mix routes while it is running.
#[derive(Clone)]
pub struct NetworkPolicy {
    settings: Arc<RwLock<NetworkSettings>>,
    generation: Arc<std::sync::atomic::AtomicU64>,
}

impl NetworkPolicy {
    pub fn new(mut settings: NetworkSettings) -> Result<Self, NetworkPolicyError> {
        normalize_and_validate(&mut settings)?;
        Ok(Self {
            settings: Arc::new(RwLock::new(settings)),
            generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        })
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
        NetworkOperationSnapshot::from_settings(settings)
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
    fn from_settings(mut settings: NetworkSettings) -> Result<Self, NetworkPolicyError> {
        normalize_and_validate(&mut settings)?;
        let manual_proxy = if settings.requires_manual_proxy() {
            match settings.proxy.mode {
                NetworkProxyMode::ManualSocks5 => Some(ManualProxyTarget::Socks5(
                    manual_socks5_endpoint(&settings.proxy.host, settings.proxy.port),
                )),
                NetworkProxyMode::ManualHttp
                | NetworkProxyMode::Direct
                | NetworkProxyMode::System => Some(ManualProxyTarget::Http(
                    manual_http_endpoint(&settings.proxy.host, settings.proxy.port),
                )),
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
        })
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
                NetworkSiteProxyAction::UseProxy => self
                    .manual_proxy
                    .as_ref()
                    .map_or_else(|| self.global_resolved_route(), ManualProxyTarget::to_resolved),
            };
        }
        self.global_resolved_route()
    }

    pub fn resolve_route_for_url(&self, url: &Url) -> ResolvedSiteRoute {
        url.host_str()
            .map_or_else(|| self.global_resolved_route(), |host| self.resolve_route_for_host(host))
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

    /// Stable identity of the outbound route, used to decide whether a built
    /// client can be reused. Two snapshots with equal keys build equivalent
    /// clients. Credentials are never emitted in plaintext.
    pub fn route_key(&self) -> String {
        let base = match &self.route {
            NetworkRoute::Direct => "direct".to_owned(),
            NetworkRoute::System => "system".to_owned(),
            NetworkRoute::ManualHttp { endpoint } => {
                format!("manual_http:{}", sanitize_endpoint_for_key(endpoint))
            }
            NetworkRoute::ManualSocks5 { endpoint } => {
                format!("manual_socks5:{}", sanitize_endpoint_for_key(endpoint))
            }
        };
        if self.site_rules.is_empty() {
            return base;
        }
        let rules_hash = fingerprint_site_rules(&self.site_rules, self.manual_proxy.as_ref());
        format!("{base}|rules:{rules_hash:016x}")
    }

    pub fn build_client(&self, builder: ClientBuilder) -> Result<Client, NetworkPolicyError> {
        let builder = if self.site_rules.is_empty() {
            match &self.route {
                NetworkRoute::Direct => builder.no_proxy(),
                NetworkRoute::System => builder,
                NetworkRoute::ManualHttp { endpoint } | NetworkRoute::ManualSocks5 { endpoint } => {
                    builder
                        .no_proxy()
                        .proxy(reqwest::Proxy::all(endpoint).map_err(NetworkPolicyError::Client)?)
                }
            }
        } else {
            let router = self.clone();
            let system_proxy = self
                .uses_system_proxy()
                .then(|| Arc::new(system_matcher::Matcher::from_system()));
            builder
                .no_proxy()
                .proxy(reqwest::Proxy::custom(move |target_url| {
                    match router.resolve_route_for_url(target_url) {
                        ResolvedSiteRoute::Direct => None,
                        ResolvedSiteRoute::ManualHttp { endpoint }
                        | ResolvedSiteRoute::ManualSocks5 { endpoint } => Url::parse(&endpoint).ok(),
                        ResolvedSiteRoute::System => {
                            let matcher = system_proxy.as_ref()?;
                            let uri: http::Uri = target_url.as_str().parse().ok()?;
                            let intercepted = matcher.intercept(&uri)?;
                            Url::parse(&intercepted.uri().to_string()).ok()
                        }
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
                .proxy(reqwest::Proxy::all(format!("http://{address}")).expect("injected resolver"))
                .timeout(Duration::from_secs(2));
            let response = policy
                .snapshot()
                .expect("snapshot")
                .build_client(builder)
                .expect("client")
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
}
