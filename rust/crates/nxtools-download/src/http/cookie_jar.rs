use std::collections::HashSet;
use std::net::IpAddr;
use std::time::{Duration, SystemTime};

use reqwest::header::{HeaderMap, SET_COOKIE};
use url::Url;

const MAX_COOKIES: usize = 128;
const MAX_COOKIE_NAME_BYTES: usize = 256;
const MAX_COOKIE_VALUE_BYTES: usize = 4096;

#[derive(Debug, Clone)]
struct StoredCookie {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
    expires_at: Option<SystemTime>,
}

/// Ephemeral, bounded, host-scoped cookie jar for a single probe/download operation.
/// Never persisted to disk or shared across unrelated download tasks.
#[derive(Debug, Default)]
pub(super) struct TemporaryCookieJar {
    cookies: Vec<StoredCookie>,
}

impl TemporaryCookieJar {
    pub(super) fn len(&self) -> usize {
        self.cookies.len()
    }

    pub(super) fn ingest_response(&mut self, response_url: &Url, headers: &HeaderMap) {
        let Some(response_host) = response_url.host_str().map(str::to_ascii_lowercase) else {
            return;
        };
        let now = SystemTime::now();
        let default_path = default_cookie_path(response_url.path());

        for raw_header in headers.get_all(SET_COOKIE) {
            let Ok(text) = raw_header
                .to_str()
                .map(str::to_owned)
                .or_else(|_| std::str::from_utf8(raw_header.as_bytes()).map(str::to_owned))
            else {
                continue;
            };
            let Some(parsed) = parse_set_cookie(&text, &response_host, &default_path, now) else {
                continue;
            };

            self.cookies.retain(|existing| {
                !(existing.name == parsed.cookie.name
                    && existing.domain == parsed.cookie.domain
                    && existing.path == parsed.cookie.path)
            });

            if parsed.expired {
                continue;
            }

            self.cookies
                .retain(|existing| existing.expires_at.is_none_or(|exp| exp > now));

            if self.cookies.len() >= MAX_COOKIES {
                self.cookies.remove(0);
            }
            self.cookies.push(parsed.cookie);
        }
    }

    pub(super) fn cookie_header_for(
        &self,
        target_url: &Url,
        static_cookie: Option<&str>,
    ) -> Option<String> {
        let now = SystemTime::now();
        let target_host = target_url.host_str().map(str::to_ascii_lowercase);
        let target_path = normalized_request_path(target_url.path());
        let is_https = target_url.scheme().eq_ignore_ascii_case("https");

        let mut matching: Vec<&StoredCookie> = if let Some(host) = target_host.as_deref() {
            self.cookies
                .iter()
                .filter(|cookie| {
                    if cookie.expires_at.is_some_and(|exp| exp <= now) {
                        return false;
                    }
                    if cookie.secure && !is_https {
                        return false;
                    }
                    domain_matches(host, &cookie.domain, cookie.host_only)
                        && path_matches(target_path, &cookie.path)
                })
                .collect()
        } else {
            Vec::new()
        };

        // Longest path first; preserve insertion order for equal path lengths (RFC 6265 §5.4).
        matching.sort_by_key(|cookie| std::cmp::Reverse(cookie.path.len()));

        if matching.is_empty() {
            return static_cookie
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned);
        }

        let mut jar_names = HashSet::with_capacity(matching.len());
        let mut jar_pairs = Vec::with_capacity(matching.len());
        for cookie in matching {
            if jar_names.insert(cookie.name.as_str()) {
                jar_pairs.push(format!("{}={}", cookie.name, cookie.value));
            }
        }

        let mut pairs = Vec::new();
        if let Some(static_header) = static_cookie.map(str::trim).filter(|s| !s.is_empty()) {
            for raw_pair in static_header.split(';') {
                let trimmed = raw_pair.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some((name, _)) = trimmed.split_once('=') {
                    let name = name.trim();
                    if name.is_empty() || jar_names.contains(name) {
                        continue;
                    }
                }
                pairs.push(trimmed.to_owned());
            }
        }
        pairs.extend(jar_pairs);

        if pairs.is_empty() {
            None
        } else {
            Some(pairs.join("; "))
        }
    }
}

struct ParsedSetCookie {
    cookie: StoredCookie,
    expired: bool,
}

fn parse_set_cookie(
    header: &str,
    response_host: &str,
    default_path: &str,
    now: SystemTime,
) -> Option<ParsedSetCookie> {
    let mut parts = header.split(';');
    let name_value = parts.next()?.trim();
    let (raw_name, raw_value) = name_value.split_once('=')?;
    let name = raw_name.trim();
    let value = raw_value.trim();

    if !is_valid_cookie_name(name) || value.len() > MAX_COOKIE_VALUE_BYTES {
        return None;
    }

    let mut domain = response_host.to_owned();
    let mut host_only = true;
    let mut path = default_path.to_owned();
    let mut secure = false;
    let mut max_age: Option<i64> = None;
    let mut expires: Option<SystemTime> = None;

    for raw_attr in parts {
        let attr = raw_attr.trim();
        if attr.is_empty() {
            continue;
        }
        if let Some((attr_name, attr_value)) = attr.split_once('=') {
            let attr_name = attr_name.trim();
            let attr_value = attr_value.trim();
            if attr_name.eq_ignore_ascii_case("domain") {
                let normalized = attr_value.trim_start_matches('.').to_ascii_lowercase();
                if !is_valid_cookie_domain(response_host, &normalized) {
                    return None;
                }
                domain = normalized;
                host_only = false;
            } else if attr_name.eq_ignore_ascii_case("path") {
                if attr_value.starts_with('/') {
                    path = attr_value.to_owned();
                }
            } else if attr_name.eq_ignore_ascii_case("max-age") {
                if let Ok(seconds) = attr_value.parse::<i64>() {
                    max_age = Some(seconds);
                }
            } else if attr_name.eq_ignore_ascii_case("expires")
                && let Some(parsed_time) = parse_cookie_expires(attr_value)
            {
                expires = Some(parsed_time);
            }
        } else if attr.eq_ignore_ascii_case("secure") {
            secure = true;
        }
    }

    let (expired, expires_at) = if let Some(seconds) = max_age {
        if seconds <= 0 {
            (true, Some(now))
        } else {
            let exp = now.checked_add(Duration::from_secs(seconds as u64));
            (false, exp)
        }
    } else if let Some(exp_time) = expires {
        (exp_time <= now, Some(exp_time))
    } else {
        (false, None)
    };

    Some(ParsedSetCookie {
        cookie: StoredCookie {
            name: name.to_owned(),
            value: value.to_owned(),
            domain,
            host_only,
            path,
            secure,
            expires_at,
        },
        expired,
    })
}

fn is_valid_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_COOKIE_NAME_BYTES
        && name
            .bytes()
            .all(|byte| byte > 0x20 && byte < 0x7f && !matches!(byte, b';' | b',' | b'='))
}

fn is_ip_literal(host: &str) -> bool {
    let stripped = host.trim_start_matches('[').trim_end_matches(']');
    stripped.parse::<IpAddr>().is_ok()
}

fn is_valid_cookie_domain(response_host: &str, domain: &str) -> bool {
    if domain.is_empty() || !domain.contains('.') {
        return false;
    }
    if is_ip_literal(response_host) {
        return response_host == domain;
    }
    response_host == domain || response_host.ends_with(&format!(".{domain}"))
}

fn domain_matches(target_host: &str, cookie_domain: &str, host_only: bool) -> bool {
    if host_only {
        return target_host == cookie_domain;
    }
    if is_ip_literal(target_host) {
        return target_host == cookie_domain;
    }
    target_host == cookie_domain || target_host.ends_with(&format!(".{cookie_domain}"))
}

fn default_cookie_path(uri_path: &str) -> String {
    if uri_path.is_empty() || !uri_path.starts_with('/') {
        return "/".to_owned();
    }
    match uri_path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(pos) => uri_path[..pos].to_owned(),
    }
}

fn normalized_request_path(path: &str) -> &str {
    if path.is_empty() { "/" } else { path }
}

fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    if request_path == cookie_path {
        return true;
    }
    if request_path.starts_with(cookie_path) {
        return cookie_path.ends_with('/')
            || request_path.as_bytes().get(cookie_path.len()) == Some(&b'/');
    }
    false
}

fn parse_cookie_expires(value: &str) -> Option<SystemTime> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(value) {
        return Some(SystemTime::from(dt));
    }
    for fmt in [
        "%a, %d %b %Y %H:%M:%S GMT",
        "%a, %d-%b-%Y %H:%M:%S GMT",
        "%A, %d-%b-%y %H:%M:%S GMT",
        "%a, %d-%b-%y %H:%M:%S GMT",
    ] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(value, fmt) {
            let dt = naive.and_utc();
            return Some(SystemTime::from(dt));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn host_only_and_domain_cookies_scope_and_override_static_cookies() {
        let mut jar = TemporaryCookieJar::default();
        let origin =
            Url::parse("https://cdn.example.com/files/pkg.zip").expect("valid fixture URL");
        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("sid=abc123; Path=/files; HttpOnly"),
        );
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("edge=v2; Domain=.example.com; Path=/"),
        );
        headers.append(SET_COOKIE, HeaderValue::from_static("evil=1; Domain=.com"));
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("other=1; Domain=other.example.net"),
        );
        jar.ingest_response(&origin, &headers);

        assert_eq!(jar.len(), 2);

        let same_host =
            Url::parse("https://cdn.example.com/files/part1").expect("valid fixture URL");
        let header = jar
            .cookie_header_for(&same_host, Some("static=1; sid=old"))
            .expect("matching cookie header");
        assert_eq!(header, "static=1; sid=abc123; edge=v2");

        let sibling_host =
            Url::parse("https://dl.example.com/files/part1").expect("valid fixture URL");
        let sibling_header = jar
            .cookie_header_for(&sibling_host, None)
            .expect("matching cookie header");
        assert_eq!(sibling_header, "edge=v2");

        let unrelated_host =
            Url::parse("https://unrelated.test/files/part1").expect("valid fixture URL");
        assert_eq!(jar.cookie_header_for(&unrelated_host, None), None);
    }

    #[test]
    fn max_age_zero_and_secure_and_path_boundaries_are_respected() {
        let mut jar = TemporaryCookieJar::default();
        let origin = Url::parse("https://cdn.example.com/a/b/c").expect("valid fixture URL");
        let mut headers = HeaderMap::new();
        headers.append(SET_COOKIE, HeaderValue::from_static("token=live; Secure"));
        headers.append(SET_COOKIE, HeaderValue::from_static("temp=gone"));
        jar.ingest_response(&origin, &headers);

        let http_target = Url::parse("http://cdn.example.com/a/b/file").expect("valid fixture URL");
        assert_eq!(
            jar.cookie_header_for(&http_target, None).as_deref(),
            Some("temp=gone")
        );

        let https_target =
            Url::parse("https://cdn.example.com/a/b/file").expect("valid fixture URL");
        assert_eq!(
            jar.cookie_header_for(&https_target, None).as_deref(),
            Some("token=live; temp=gone")
        );

        let wrong_path = Url::parse("https://cdn.example.com/a/bc").expect("valid fixture URL");
        assert_eq!(jar.cookie_header_for(&wrong_path, None), None);

        let mut expire_headers = HeaderMap::new();
        expire_headers.append(SET_COOKIE, HeaderValue::from_static("temp=x; Max-Age=0"));
        jar.ingest_response(&origin, &expire_headers);
        assert_eq!(
            jar.cookie_header_for(&https_target, None).as_deref(),
            Some("token=live")
        );
    }
}
