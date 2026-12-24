//! Read-only Windows current-user proxy configuration and bounded PAC URL resolution contracts.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemProxySnapshot {
    pub auto_detect: bool,
    pub pac_configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_config_url: Option<String>,
    pub endpoints: Vec<SystemProxyEndpoint>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemProxyEndpoint {
    pub protocol: String,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveSystemProxyForUrlCommand {
    pub target_url: String,
}

impl ResolveSystemProxyForUrlCommand {
    pub const MAX_TARGET_URL_BYTES: usize = 4096;

    pub fn is_valid(&self) -> bool {
        if self.target_url.is_empty()
            || self.target_url.len() > Self::MAX_TARGET_URL_BYTES
            || self.target_url.chars().any(char::is_control)
        {
            return false;
        }
        let Some((scheme, rest)) = self.target_url.split_once("://") else {
            return false;
        };
        let valid_scheme = scheme.eq_ignore_ascii_case("http")
            || scheme.eq_ignore_ascii_case("https")
            || scheme.eq_ignore_ascii_case("ftp")
            || scheme.eq_ignore_ascii_case("ws")
            || scheme.eq_ignore_ascii_case("wss");
        valid_scheme && !rest.trim().is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemProxyRouteDecision {
    Direct,
    Proxy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedSystemProxy {
    pub decision: SystemProxyRouteDecision,
    #[serde(default)]
    pub endpoints: Vec<String>,
    #[serde(default)]
    pub fallback_direct: bool,
    pub source: String,
}

impl ResolvedSystemProxy {
    pub fn is_bounded(&self) -> bool {
        let valid_source = matches!(
            self.source.as_str(),
            "pac_url" | "wpad" | "static" | "direct"
        );
        let valid_decision = match self.decision {
            SystemProxyRouteDecision::Direct => self.endpoints.is_empty(),
            SystemProxyRouteDecision::Proxy => !self.endpoints.is_empty(),
        };
        valid_source
            && valid_decision
            && self.endpoints.len() <= 8
            && self.endpoints.iter().all(|endpoint| {
                !endpoint.is_empty()
                    && endpoint.len() <= 512
                    && !endpoint
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control() || c == '@')
                    && (endpoint.starts_with("http://")
                        || endpoint.starts_with("https://")
                        || endpoint.starts_with("socks5h://")
                        || endpoint.starts_with("socks5://")
                        || endpoint.starts_with("socks4a://")
                        || endpoint.starts_with("socks4://")
                        || endpoint.starts_with("socks://"))
            })
    }
}

impl SystemProxySnapshot {
    pub fn is_bounded(&self) -> bool {
        let valid_auto_config_url = self.auto_config_url.as_ref().is_none_or(|url| {
            !url.trim().is_empty() && url.len() <= 2048 && !url.chars().any(char::is_control)
        });
        valid_auto_config_url
            && self.endpoints.len() <= 8
            && self.endpoints.iter().all(|endpoint| {
                matches!(
                    endpoint.protocol.as_str(),
                    "all" | "http" | "https" | "socks"
                ) && !endpoint.host.is_empty()
                    && endpoint.host.len() <= 253
                    && endpoint.port > 0
                    && !endpoint.host.chars().any(|c| {
                        c.is_whitespace()
                            || c.is_control()
                            || matches!(c, '@' | '/' | '\\' | '?' | '#')
                    })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_proxy_wire_and_endpoint_budgets() {
        let command = crate::PlatformCommand::ReadSystemProxy;
        let value = serde_json::to_value(&command).expect("serialize command");
        assert_eq!(value["command"], "read_system_proxy");
        assert_eq!(
            serde_json::from_value::<crate::PlatformCommand>(value).expect("roundtrip"),
            command
        );
        let mut snapshot = SystemProxySnapshot {
            auto_detect: true,
            pac_configured: true,
            auto_config_url: Some("http://127.0.0.1:8080/proxy.pac".into()),
            endpoints: vec![SystemProxyEndpoint {
                protocol: "http".into(),
                host: "::1".into(),
                port: 8080,
            }],
        };
        assert!(snapshot.is_bounded());
        snapshot.auto_config_url = Some("x".repeat(2049));
        assert!(!snapshot.is_bounded());
        snapshot.auto_config_url = None;
        snapshot.endpoints[0].host = "credential@host".into();
        assert!(!snapshot.is_bounded());
        snapshot.endpoints[0].host = "host".into();
        snapshot.endpoints = vec![snapshot.endpoints[0].clone(); 9];
        assert!(!snapshot.is_bounded());

        let legacy_json = r#"{"auto_detect":false,"pac_configured":false,"endpoints":[]}"#;
        let legacy: SystemProxySnapshot =
            serde_json::from_str(legacy_json).expect("legacy snapshot without auto_config_url");
        assert_eq!(legacy.auto_config_url, None);
        assert!(legacy.is_bounded());
    }

    #[test]
    fn resolve_system_proxy_for_url_wire_and_bounds() {
        let valid = ResolveSystemProxyForUrlCommand {
            target_url: "https://example.com/archive.zip".into(),
        };
        assert!(valid.is_valid());
        let command = crate::PlatformCommand::ResolveSystemProxyForUrl(valid);
        let value = serde_json::to_value(&command).expect("serialize resolve command");
        assert_eq!(value["command"], "resolve_system_proxy_for_url");
        assert_eq!(
            value["data"]["target_url"],
            "https://example.com/archive.zip"
        );
        assert_eq!(
            serde_json::from_value::<crate::PlatformCommand>(value).expect("roundtrip"),
            command
        );

        assert!(
            !ResolveSystemProxyForUrlCommand {
                target_url: "file:///C:/test.pac".into(),
            }
            .is_valid()
        );
        assert!(
            !ResolveSystemProxyForUrlCommand {
                target_url: format!("https://example.com/{}", "a".repeat(4096)),
            }
            .is_valid()
        );

        let resolved = ResolvedSystemProxy {
            decision: SystemProxyRouteDecision::Proxy,
            endpoints: vec![
                "http://127.0.0.1:7890".into(),
                "socks5h://127.0.0.1:1080".into(),
            ],
            fallback_direct: true,
            source: "pac_url".into(),
        };
        assert!(resolved.is_bounded());
        let encoded = serde_json::to_string(&resolved).expect("serialize resolved proxy");
        assert_eq!(
            serde_json::from_str::<ResolvedSystemProxy>(&encoded).expect("decode resolved proxy"),
            resolved
        );

        let direct = ResolvedSystemProxy {
            decision: SystemProxyRouteDecision::Direct,
            endpoints: vec![],
            fallback_direct: false,
            source: "wpad".into(),
        };
        assert!(direct.is_bounded());

        let invalid_cred = ResolvedSystemProxy {
            decision: SystemProxyRouteDecision::Proxy,
            endpoints: vec!["http://user:pass@127.0.0.1:7890".into()],
            fallback_direct: false,
            source: "pac_url".into(),
        };
        assert!(!invalid_cred.is_bounded());
    }
}
