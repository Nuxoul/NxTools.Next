//! 链接识别: extract URLs and existing local paths from copied text.
//! Matching is deliberately conservative — the panel appears on every
//! matching copy, so false positives are worse than misses.

/// The kind determines the action taken after the row is clicked. It is kept
/// separate from the display/copy strings so local paths never enter the URL
/// construction branch in the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetectedLinkKind {
    Web,
    LocalFile,
    LocalDirectory,
}

impl DetectedLinkKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::LocalFile => "local_file",
            Self::LocalDirectory => "local_directory",
        }
    }
}

/// One recognized target. `display` preserves the original target; `copy_value`
/// resolves environment-variable local paths for explicit copy and typed open actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DetectedLink {
    pub display: String,
    pub copy_value: String,
    pub kind: DetectedLinkKind,
}

const MAX_CANDIDATES: usize = 128;
const UNC_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(600);
const MAX_INFLIGHT_UNC_PROBES: usize = 4;

static INFLIGHT_UNC_PROBES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[derive(Clone, Copy)]
enum TargetSource {
    Standalone,
    Wrapped,
    Markdown,
    Prose,
    WholePath,
}

fn probe_local_metadata(path: &str) -> Option<DetectedLinkKind> {
    let metadata = std::path::Path::new(path).metadata().ok()?;
    Some(if metadata.is_dir() {
        DetectedLinkKind::LocalDirectory
    } else {
        DetectedLinkKind::LocalFile
    })
}

fn unc_server_key(path: &str) -> Option<String> {
    let rest = if path
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"\\?\UNC\"))
    {
        &path[8..]
    } else {
        path.strip_prefix("\\\\")?
    };
    let server = rest.split(['\\', '/']).next()?;
    (!server.is_empty()).then(|| server.to_ascii_lowercase())
}

struct UncProbeGuard;

impl Drop for UncProbeGuard {
    fn drop(&mut self) {
        INFLIGHT_UNC_PROBES.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

fn try_acquire_unc_probe_slot() -> Option<UncProbeGuard> {
    let mut current = INFLIGHT_UNC_PROBES.load(std::sync::atomic::Ordering::Acquire);
    while current < MAX_INFLIGHT_UNC_PROBES {
        match INFLIGHT_UNC_PROBES.compare_exchange_weak(
            current,
            current + 1,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        ) {
            Ok(_) => return Some(UncProbeGuard),
            Err(observed) => current = observed,
        }
    }
    None
}

fn probe_unc_bounded(
    path: &str,
    timeout: std::time::Duration,
    probe: impl FnOnce(&str) -> Option<DetectedLinkKind> + Send + 'static,
) -> Result<Option<DetectedLinkKind>, ()> {
    let Some(guard) = try_acquire_unc_probe_slot() else {
        tracing::warn!(
            event = "tools.link_detector.unc_probe_saturated",
            max_inflight = MAX_INFLIGHT_UNC_PROBES,
            "skipping UNC metadata probe while previous probes are still blocked"
        );
        return Err(());
    };
    let owned = path.to_owned();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let spawned = std::thread::Builder::new()
        .name("link-unc-probe".into())
        .spawn(move || {
            let _guard = guard;
            let result = probe(&owned);
            let _ = tx.send(result);
        });
    if spawned.is_err() {
        return Err(());
    }
    match rx.recv_timeout(timeout) {
        Ok(kind) => Ok(kind),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            tracing::warn!(
                event = "tools.link_detector.unc_probe_timeout",
                timeout_ms = timeout.as_millis() as u64,
                inflight = INFLIGHT_UNC_PROBES.load(std::sync::atomic::Ordering::Acquire),
                "UNC metadata probe timed out; skipping offline share"
            );
            Err(())
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(()),
    }
}

pub(crate) fn detect_links(text: &str) -> Vec<DetectedLink> {
    detect_links_with_unc_probe_budget(text, UNC_PROBE_TIMEOUT, probe_local_metadata)
}

pub(crate) fn detect_links_with_unc_probe_budget(
    text: &str,
    unc_timeout: std::time::Duration,
    probe: impl Fn(&str) -> Option<DetectedLinkKind> + Send + Sync + Clone + 'static,
) -> Vec<DetectedLink> {
    let mut timed_out_servers = std::collections::HashSet::new();
    detect_links_with_path_kind(text, |path| {
        if looks_like_unc_path(path) {
            let server = unc_server_key(path);
            if server
                .as_ref()
                .is_some_and(|host| timed_out_servers.contains(host))
            {
                return None;
            }
            let probe = probe.clone();
            match probe_unc_bounded(path, unc_timeout, move |target| probe(target)) {
                Ok(kind) => kind,
                Err(()) => {
                    if let Some(host) = server {
                        timed_out_servers.insert(host);
                    }
                    None
                }
            }
        } else {
            probe(path)
        }
    })
}

fn detect_links_with_path_kind(
    text: &str,
    mut path_kind: impl FnMut(&str) -> Option<DetectedLinkKind>,
) -> Vec<DetectedLink> {
    let mut links = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut candidates = 0;
    for line in text.lines().take(64) {
        let line = line.trim();
        let mut accept = |raw: &str, source| {
            let target = match source {
                TargetSource::Prose => trim_target_wrappers(raw),
                _ => raw,
            };
            if !is_candidate(target) {
                return true;
            }
            if !seen.insert(target.to_owned()) {
                return true;
            }
            if candidates == MAX_CANDIDATES {
                return false;
            }
            candidates += 1;
            if let Some(link) = classify(target, &mut path_kind) {
                links.push(link);
            }
            candidates < MAX_CANDIDATES
        };
        let unwrapped = trim_target_wrappers(line);
        let path_line = if looks_like_local_path(line) {
            Some(line)
        } else if looks_like_local_path(unwrapped) {
            Some(unwrapped)
        } else {
            None
        };
        if let Some(path) = path_line {
            if !accept(path, TargetSource::WholePath) {
                break;
            }
        } else if !scan_line(line, &mut accept) {
            break;
        }
    }
    links
}

fn is_candidate(target: &str) -> bool {
    if looks_like_local_path(target) || has_http_scheme(target) {
        return true;
    }
    let authority = target.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.contains('@')
        && !authority.chars().any(|ch| {
            matches!(
                ch,
                '\\' | '(' | ')' | '[' | ']' | '{' | '}' | '（' | '）' | '【' | '】'
            )
        })
        && authority.contains('.')
}

fn has_http_scheme(target: &str) -> bool {
    target
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
        || target
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
}

// A line-leading bare path is indivisible, even if a shorter prefix exists.
// All other text is scanned for Markdown, explicit wrappers and prose in order.
fn scan_line(line: &str, accept: &mut impl FnMut(&str, TargetSource) -> bool) -> bool {
    if has_http_scheme(line) && !line.chars().any(char::is_whitespace) {
        return scan_prose(line, line, accept);
    }
    let mut position = 0;
    while position < line.len() {
        let remaining = &line[position..];
        if remaining.starts_with('[')
            && let Some((target, consumed)) = markdown_destination(remaining)
        {
            if !accept(target, TargetSource::Markdown) {
                return false;
            }
            position += consumed;
            continue;
        }
        let first = remaining.chars().next().unwrap_or_default();
        let quote_start = position == 0
            || line[..position].chars().next_back().is_some_and(|ch| {
                ch.is_whitespace() || matches!(ch, '(' | '[' | '{' | '（' | '【')
            });
        if first == '<' || matches!(first, '\'' | '"') && quote_start {
            let close = if first == '<' { '>' } else { first };
            let content = &remaining[first.len_utf8()..];
            if let Some(end) = closing_wrapper(content, close) {
                let target = &content[..end];
                if is_candidate(target) {
                    if !accept(target, TargetSource::Wrapped) {
                        return false;
                    }
                } else if !scan_prose(target, line, accept) {
                    return false;
                }
                position += first.len_utf8() + end + close.len_utf8();
                continue;
            }
        }
        let next = remaining.char_indices().skip(1).find(|(offset, ch)| {
            if matches!(ch, '"' | '<') {
                return true;
            }
            if *ch == '[' && markdown_destination(&remaining[*offset..]).is_some() {
                let preceding_word = remaining[..*offset]
                    .rsplit(char::is_whitespace)
                    .next()
                    .unwrap_or_default();
                return !preceding_word
                    .char_indices()
                    .any(|(index, _)| has_http_scheme(&preceding_word[index..]));
            }
            *ch == '\''
                && remaining[..*offset]
                    .chars()
                    .next_back()
                    .is_some_and(|prev| prev.is_whitespace() || matches!(prev, '(' | '[' | '{'))
        });
        let end = next.map_or(remaining.len(), |(offset, _)| offset);
        if !scan_prose(&remaining[..end], line, accept) {
            return false;
        }
        position += end;
    }
    true
}

fn closing_wrapper(content: &str, close: char) -> Option<usize> {
    let local_path = looks_like_local_path(content);
    content.char_indices().find_map(|(index, ch)| {
        if ch != close {
            return None;
        }
        if close == '\'' {
            let after = &content[index + 1..];
            if after.chars().next().is_some_and(char::is_alphanumeric) {
                return None;
            }
            let following = after.trim_start_matches(|ch: char| {
                ch.is_whitespace() || matches!(ch, ',' | ';' | '，' | '；')
            });
            let next_target = following.starts_with(['\'', '"', '<'])
                || has_http_scheme(following)
                || looks_like_local_path(following);
            if local_path && !next_target && after.contains('\'') {
                return None;
            }
        }
        Some(index)
    })
}

fn markdown_destination(input: &str) -> Option<(&str, usize)> {
    let label_end = input.find("](")?;
    let rest = &input[label_end + 2..];
    let rest = rest.trim_start();
    let skipped = input.len() - rest.len();
    let (target, tail, consumed) = if let Some(angle) = rest.strip_prefix('<') {
        let end = angle.find('>')?;
        (&angle[..end], &angle[end + 1..], end + 2)
    } else {
        let mut depth = 0;
        let mut end = rest.len();
        for (index, ch) in rest.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    end = index;
                    break;
                }
                ')' => depth -= 1,
                ch if ch.is_whitespace() && depth == 0 => {
                    end = index;
                    break;
                }
                _ => {}
            }
        }
        (&rest[..end], &rest[end..], end)
    };
    if target.is_empty() {
        return None;
    }
    let spaces = tail.len() - tail.trim_start().len();
    let after_spaces = &tail[spaces..];
    let (tail, title_bytes) =
        if spaces > 0 && matches!(after_spaces.chars().next(), Some('"' | '\'' | '(')) {
            let opening = after_spaces.chars().next()?;
            let close = if opening == '(' { ')' } else { opening };
            let title = &after_spaces[opening.len_utf8()..];
            let end = title.find(close)?;
            (
                &title[end + close.len_utf8()..],
                opening.len_utf8() + end + close.len_utf8(),
            )
        } else {
            (after_spaces, 0)
        };
    if !tail.starts_with(')') {
        return None;
    }
    Some((target, skipped + consumed + spaces + title_bytes + 1))
}

fn scan_prose(
    fragment: &str,
    line: &str,
    accept: &mut impl FnMut(&str, TargetSource) -> bool,
) -> bool {
    for word in fragment.split_whitespace() {
        let mut remaining = word;
        loop {
            let unsupported_scheme = remaining.split_once("://").is_some_and(|(scheme, _)| {
                !has_http_scheme(remaining)
                    && !looks_like_drive_path(remaining)
                    && scheme.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.')
                    })
            });
            if unsupported_scheme {
                break;
            }
            let start = if is_candidate(remaining) {
                None
            } else {
                remaining
                    .char_indices()
                    .find(|(index, _)| {
                        let suffix = &remaining[*index..];
                        has_http_scheme(suffix) || looks_like_local_path(suffix)
                    })
                    .map(|(index, _)| index)
            };
            let target = start.map_or(remaining, |index| &remaining[index..]);
            let boundary = prose_boundary(target, target != line);
            let value = &target[..boundary.map_or(target.len(), |(index, _)| index)];
            let source = if value == line && has_http_scheme(value) {
                TargetSource::Standalone
            } else {
                TargetSource::Prose
            };
            if !accept(value, source) {
                return false;
            }
            let Some((index, separator)) = boundary else {
                break;
            };
            remaining = &target[index + separator.len_utf8()..];
        }
    }
    true
}

fn prose_boundary(target: &str, in_prose: bool) -> Option<(usize, char)> {
    let mut balance = [0_usize; 5];
    for (index, ch) in target.char_indices() {
        let opening = match ch {
            '(' => Some(0),
            '[' => Some(1),
            '{' => Some(2),
            '（' => Some(3),
            '【' => Some(4),
            _ => None,
        };
        let closing = match ch {
            ')' => Some(0),
            ']' => Some(1),
            '}' => Some(2),
            '）' => Some(3),
            '】' => Some(4),
            _ => None,
        };
        if let Some(kind) = opening {
            balance[kind] += 1;
        } else if let Some(kind) = closing {
            if in_prose && balance[kind] == 0 {
                return Some((index, ch));
            }
            balance[kind] = balance[kind].saturating_sub(1);
        } else if matches!(ch, '，' | '。' | '；' | '！' | '？')
            && index + ch.len_utf8() < target.len()
        {
            return Some((index, ch));
        }
    }
    None
}

fn classify(
    candidate: &str,
    path_kind: &mut impl FnMut(&str) -> Option<DetectedLinkKind>,
) -> Option<DetectedLink> {
    if looks_like_local_path(candidate) {
        let path = if looks_like_environment_path(candidate) {
            expand_environment_path(candidate)?
        } else {
            candidate.to_owned()
        };
        if !looks_like_drive_path(&path) && !looks_like_unc_path(&path) {
            return None;
        }
        let kind = path_kind(&path)?;
        return Some(DetectedLink {
            display: candidate.to_owned(),
            copy_value: path,
            kind,
        });
    }
    if candidate.len() < 4 {
        return None;
    }
    if has_http_scheme(candidate) {
        parse_http_url(candidate)?;
    } else {
        let authority = candidate.split(['/', '?', '#']).next()?;
        if !authority.contains('.') || authority.contains('@') {
            return None;
        }
        let url = parse_http_url(&format!("https://{candidate}"))?;
        if !looks_like_bare_domain(candidate, authority, &url) {
            return None;
        }
    }
    Some(DetectedLink {
        display: candidate.to_owned(),
        copy_value: candidate.to_owned(),
        kind: DetectedLinkKind::Web,
    })
}

fn trim_target_wrappers(candidate: &str) -> &str {
    let mut candidate = candidate.trim_start_matches(['(', '[', '{', '（', '【']);
    let mut balance = [0_i64; 5];
    for ch in candidate.chars() {
        match ch {
            '(' => balance[0] += 1,
            ')' => balance[0] -= 1,
            '[' => balance[1] += 1,
            ']' => balance[1] -= 1,
            '{' => balance[2] += 1,
            '}' => balance[2] -= 1,
            '（' => balance[3] += 1,
            '）' => balance[3] -= 1,
            '【' => balance[4] += 1,
            '】' => balance[4] -= 1,
            _ => {}
        }
    }
    while let Some(last) = candidate.chars().next_back() {
        let bracket = match last {
            ')' => Some(0),
            ']' => Some(1),
            '}' => Some(2),
            '）' => Some(3),
            '】' => Some(4),
            _ => None,
        };
        if let Some(index) = bracket {
            if balance[index] >= 0 {
                break;
            }
            balance[index] += 1;
        } else if !matches!(
            last,
            '.' | ',' | ';' | '!' | '?' | '。' | '，' | '；' | '！' | '？'
        ) {
            break;
        }
        candidate = &candidate[..candidate.len() - last.len_utf8()];
    }
    candidate
}
fn parse_http_url(candidate: &str) -> Option<url::Url> {
    let (scheme, rest) = candidate.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || rest.split(['/', '?', '#']).next()?.is_empty()
        || candidate
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
    {
        return None;
    }
    let url = url::Url::parse(candidate).ok()?;
    if let url::Host::Domain(host) = url.host()? {
        let valid = host.trim_end_matches('.').split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
        if !valid {
            return None;
        }
    }
    Some(url)
}

const KNOWN_TLDS: &[&str] = &[
    "com", "net", "org", "io", "dev", "app", "cn", "me", "tv", "cc", "xyz", "info", "ai", "rs",
    "co", "so", "gg", "sh", "edu", "gov", "jp", "uk", "de", "fr", "ca", "au", "kr", "hk", "tw",
    "sg", "in", "ru", "nl", "se", "ch", "it", "es", "br", "top", "cloud", "tech", "site",
    "online", "store", "shop", "pro", "pub", "run", "one", "vip", "fun", "art", "blog", "news",
    "wiki", "live", "page", "link", "tools", "codes", "space", "world", "today", "works",
    "studio", "design", "digital", "network", "systems", "software", "finance", "im", "to", "ly",
    "fm", "is", "ac", "id", "be", "cz", "eu", "us", "biz", "name", "mobi", "asia", "club", "icu",
];

const BARE_RS_SOURCE_STEMS: &[&str] = &[
    "main",
    "lib",
    "mod",
    "build",
    "test",
    "tests",
    "bench",
    "benches",
    "foo",
    "bar",
    "baz",
    "app",
    "application",
    "cli",
    "ui",
    "view",
    "views",
    "widget",
    "widgets",
    "window",
    "panel",
    "dialog",
    "menu",
    "theme",
    "style",
    "layout",
    "render",
    "config",
    "settings",
    "state",
    "store",
    "model",
    "models",
    "schema",
    "types",
    "error",
    "errors",
    "result",
    "context",
    "client",
    "server",
    "worker",
    "service",
    "manager",
    "controller",
    "handler",
    "router",
    "engine",
    "runtime",
    "session",
    "driver",
    "adapter",
    "bridge",
    "channel",
    "stream",
    "reader",
    "writer",
    "buffer",
    "queue",
    "pool",
    "cache",
    "db",
    "storage",
    "history",
    "export",
    "import",
    "edit",
    "editor",
    "search",
    "query",
    "filter",
    "parser",
    "lexer",
    "codec",
    "protocol",
    "format",
    "message",
    "messages",
    "event",
    "events",
    "command",
    "commands",
    "action",
    "actions",
    "task",
    "tasks",
    "job",
    "jobs",
    "util",
    "utils",
    "helper",
    "helpers",
    "common",
    "core",
    "base",
    "prelude",
    "macros",
    "ffi",
    "sys",
    "os",
    "fs",
    "io",
    "net",
    "http",
    "ipc",
    "rpc",
    "api",
    "auth",
    "crypto",
    "hash",
    "log",
    "logs",
    "metrics",
    "debug",
    "mock",
    "fake",
    "fixture",
    "fixtures",
    "compat",
    "legacy",
    "init",
    "setup",
    "index",
    "node",
    "nodes",
    "tree",
    "graph",
    "list",
    "table",
    "cell",
    "row",
    "column",
    "item",
    "items",
    "entry",
    "entries",
    "page",
    "pages",
    "tab",
    "tabs",
    "icon",
    "icons",
    "font",
    "color",
    "image",
    "text",
    "markdown",
    "html",
    "css",
    "json",
    "xml",
    "yaml",
    "toml",
    "path",
    "file",
    "files",
    "dir",
    "process",
    "thread",
    "sync",
    "async",
    "lock",
    "timer",
    "clock",
    "time",
    "date",
    "math",
    "num",
    "str",
    "string",
    "bytes",
    "vec",
    "map",
    "set",
    "slice",
    "iter",
    "option",
    "hello",
    "demo",
    "sample",
    "draft",
    "temp",
    "tmp",
];

const BARE_CC_SOURCE_STEMS: &[&str] = &[
    "main", "lib", "mod", "test", "tests", "foo", "bar", "baz", "util", "utils", "app", "core",
    "base", "client", "server", "parser", "lexer", "helper", "common", "init", "config", "types",
    "error", "engine", "worker", "handler", "impl", "hello", "bench", "driver", "module",
    "plugin", "node", "graph", "tree", "list", "map", "set", "hash", "sort", "math", "io", "net",
    "fs", "os", "sys", "win", "linux", "unix",
];

const BARE_SH_SCRIPT_STEMS: &[&str] = &[
    "install",
    "uninstall",
    "build",
    "rebuild",
    "run",
    "start",
    "stop",
    "restart",
    "deploy",
    "setup",
    "init",
    "bootstrap",
    "entrypoint",
    "configure",
    "config",
    "clean",
    "check",
    "test",
    "tests",
    "lint",
    "fmt",
    "format",
    "release",
    "publish",
    "package",
    "pack",
    "backup",
    "restore",
    "migrate",
    "sync",
    "update",
    "upgrade",
    "download",
    "upload",
    "fetch",
    "pull",
    "push",
    "dev",
    "prod",
    "serve",
    "watch",
    "bench",
    "verify",
    "validate",
    "gen",
    "generate",
    "script",
    "scripts",
    "tool",
    "tools",
    "env",
    "export",
    "import",
    "docker",
    "ci",
    "cd",
    "main",
    "lib",
    "mod",
    "common",
    "util",
    "utils",
    "helper",
    "helpers",
    "foo",
    "bar",
    "baz",
];

const BARE_SO_LIBRARY_STEMS: &[&str] = &[
    "foo", "bar", "test", "main", "mod", "plugin", "module", "driver", "native", "core", "app",
];

// TLDs that heavily collide with ordinary code property/method accesses when written as bare
// `identifier.tld` tokens without a URL scheme, port, path, query, or fragment.
const CODE_COLLIDING_BARE_TLDS: &[&str] = &[
    "id", "name", "run", "is", "to", "in", "link", "page", "store",
];

const CODE_OBJECT_PREFIXES: &[&str] = &[
    "std", "user", "file", "rect", "task", "log", "console", "self", "window", "document",
    "config", "state", "item", "node", "data", "app", "err", "res", "req", "ctx", "sys", "os",
    "fs", "net", "io", "this", "super", "cls", "obj", "src", "dst", "doc", "dom", "pkg", "mod",
    "logger", "tracing", "debug", "warn", "error", "view", "panel", "dialog", "box", "margin",
    "padding", "border", "scroll", "offset", "client", "screen", "bounds", "frame", "layout",
    "style", "pos", "elem", "el", "btn", "tab", "row", "col", "key", "val", "map", "list", "tree",
    "form", "auth", "session", "token", "cache", "queue", "pool", "worker", "server", "router",
    "handler", "service", "manager", "engine", "runtime", "driver", "adapter", "stream", "reader",
    "writer", "proc", "buf", "msg", "evt", "cmd", "arg", "args", "opt", "opts", "cfg", "db", "sql",
    "api", "sdk", "cli", "gui", "ui", "env", "dir", "path", "url", "http", "foo", "bar", "baz",
    "test", "demo", "sample", "main", "lib",
];

fn is_bare_code_identifier_or_filename(
    candidate: &str,
    authority: &str,
    tld: &str,
    host: &str,
) -> bool {
    let has_url_context = candidate.contains('/')
        || candidate.contains('?')
        || candidate.contains('#')
        || authority.contains(':');
    if has_url_context {
        return false;
    }

    let raw_host = authority
        .split(':')
        .next()
        .unwrap_or(authority)
        .trim_end_matches('.');
    let raw_labels: Vec<&str> = raw_host.split('.').collect();
    if raw_labels.len() < 2 {
        return true;
    }

    // Reject code namespaces / member accesses like System.Net, System.IO, System.App, Task.Run
    // where the TLD label contains uppercase letters, or any label uses internal camelCase (myVar.top).
    if raw_labels
        .last()
        .is_some_and(|raw_tld| raw_tld.bytes().any(|byte| byte.is_ascii_uppercase()))
    {
        return true;
    }
    if raw_labels.iter().any(|label| {
        label
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
            && label.bytes().any(|byte| byte.is_ascii_uppercase())
    }) {
        return true;
    }

    let is_classic_web_tld = matches!(tld, "com" | "org" | "edu" | "gov");
    if !is_classic_web_tld
        && raw_labels.iter().any(|label| {
            label
                .bytes()
                .next()
                .is_some_and(|first| first.is_ascii_uppercase())
                && label.bytes().any(|byte| byte.is_ascii_lowercase())
        })
    {
        return true;
    }

    if CODE_COLLIDING_BARE_TLDS.contains(&tld) {
        return true;
    }

    // Reject bare 2-label source/script/shared-library filenames colliding with real TLDs (.rs/.cc/.sh/.so)
    // as well as common `self.*` and lowercase code object accesses (e.g. `std.io`, `rect.top`, `log.info`).
    let labels: Vec<&str> = host.trim_end_matches('.').split('.').collect();
    if labels.first().copied() == Some("self") {
        return true;
    }
    if !is_classic_web_tld
        && (labels.first().copied() == Some("std")
            || labels
                .get(labels.len().saturating_sub(2))
                .is_some_and(|obj| CODE_OBJECT_PREFIXES.contains(obj)))
    {
        return true;
    }
    if labels.len() == 2 {
        let stem = labels[0];
        match tld {
            "rs" if BARE_RS_SOURCE_STEMS.contains(&stem) => return true,
            "cc" if BARE_CC_SOURCE_STEMS.contains(&stem) => return true,
            "sh" if BARE_SH_SCRIPT_STEMS.contains(&stem) => return true,
            "so" if stem.starts_with("lib") || BARE_SO_LIBRARY_STEMS.contains(&stem) => {
                return true;
            }
            _ => {}
        }
    }

    false
}

fn looks_like_bare_domain(candidate: &str, authority: &str, url: &url::Url) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.domain() else {
        return false;
    };
    let mut parts = host.trim_end_matches('.').rsplit('.');
    let Some(tld) = parts.next() else {
        return false;
    };
    if !KNOWN_TLDS.contains(&tld)
        || parts
            .next()
            .is_none_or(|label| label.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return false;
    }
    !is_bare_code_identifier_or_filename(candidate, authority, tld, host)
}

fn looks_like_local_path(candidate: &str) -> bool {
    looks_like_drive_path(candidate)
        || looks_like_unc_path(candidate)
        || looks_like_environment_path(candidate)
}

fn looks_like_environment_path(candidate: &str) -> bool {
    candidate
        .strip_prefix('%')
        .and_then(|rest| rest.split_once('%'))
        .is_some_and(|(name, tail)| {
            !name.is_empty() && (tail.is_empty() || tail.starts_with(['\\', '/']))
        })
}

fn expand_environment_path(candidate: &str) -> Option<String> {
    let mut expanded = String::new();
    let mut remaining = candidate;
    while let Some((prefix, rest)) = remaining.split_once('%') {
        expanded.push_str(prefix);
        let (name, tail) = rest.split_once('%')?;
        expanded.push_str(&std::env::var(name).ok()?);
        remaining = tail;
    }
    expanded.push_str(remaining);
    Some(expanded)
}

fn looks_like_drive_path(candidate: &str) -> bool {
    let bytes = candidate.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn looks_like_unc_path(candidate: &str) -> bool {
    candidate.starts_with("\\\\") && candidate.len() > 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_variable_log_path_is_recognized_and_resolved() {
        let source = r"%LOCALAPPDATA%\NxTools\NxTools.Next\logs";
        let root = std::env::var("LOCALAPPDATA").expect("Windows local application data");
        let expected = format!(r"{root}\NxTools\NxTools.Next\logs");
        let mut checked = Vec::new();
        let links = detect_links_with_path_kind(source, |path| {
            checked.push(path.to_owned());
            (path == expected).then_some(DetectedLinkKind::LocalDirectory)
        });
        assert_eq!(links.len(), 1, "environment-variable directory target");
        assert_eq!(checked, vec![expected.clone()]);
        assert_eq!(links[0].display, source);
        assert_eq!(links[0].copy_value, expected);
        assert_eq!(links[0].kind, DetectedLinkKind::LocalDirectory);
    }

    #[test]
    fn environment_paths_preserve_whole_files_directories_and_source_boundaries() {
        let temp = std::env::var("TEMP").expect("Windows temporary directory");
        let root = tempfile::tempdir_in(&temp).expect("environment path fixture");
        let folder = root.path().join("Report (draft) files");
        std::fs::create_dir(&folder).expect("spaced environment directory");
        let file = folder.join("James' report.txt");
        std::fs::write(&file, b"fixture").expect("environment file");
        for (path, kind) in [
            (&folder, DetectedLinkKind::LocalDirectory),
            (&file, DetectedLinkKind::LocalFile),
        ] {
            let relative = path.strip_prefix(&temp).expect("fixture below TEMP");
            let source = format!(r"%TEMP%\{}", relative.display());
            for text in [
                source.clone(),
                format!("\"{source}\""),
                format!("'{source}'"),
                format!("<{source}>"),
                format!("打开 \"{source}\""),
                format!("[日志](<{source}>)"),
            ] {
                let links = detect_links(&text);
                assert_eq!(links.len(), 1, "environment path boundary: {text}");
                assert_eq!(links[0].display, source);
                assert_eq!(links[0].copy_value, path.to_string_lossy());
                assert_eq!(links[0].kind, kind);
            }
        }
        let relative = root.path().strip_prefix(&temp).expect("fixture below TEMP");
        let source = format!(r"%TEMP%\{}", relative.display());
        std::fs::write(root.path().join("report"), b"prefix").expect("existing prefix");
        assert!(detect_links(&format!(r"{source}\report draft.txt")).is_empty());
        assert!(detect_links(&format!(r"{source}\missing")).is_empty());
    }

    #[test]
    fn environment_roots_and_prose_resolve_case_insensitively() {
        let expected = std::env::var("LOCALAPPDATA").expect("Windows local application data");
        for text in [
            "%LOCALAPPDATA%",
            "%localappdata%",
            "日志在%LOCALAPPDATA%\\NxTools\\NxTools.Next\\logs",
        ] {
            let suffix = if text.starts_with('日') {
                r"\NxTools\NxTools.Next\logs"
            } else {
                ""
            };
            let target = format!("{expected}{suffix}");
            let links = detect_links_with_path_kind(text, |path| {
                assert_eq!(path, target);
                Some(DetectedLinkKind::LocalDirectory)
            });
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].copy_value, target);
        }
    }

    #[test]
    fn unresolved_or_non_path_environment_targets_do_not_probe_filesystem() {
        let missing = "NXTOOLS_LINK_DETECTOR_UNDEFINED_VARIABLE";
        assert!(
            std::env::var_os(missing).is_none(),
            "undefined variable fixture"
        );
        for text in [
            format!(r"%{missing}%\logs"),
            format!(r"%TEMP%\%{missing}%\logs"),
            "%LOCALAPPDATA%relative".to_owned(),
            "%LOCALAPPDATA".to_owned(),
            "%%\\logs".to_owned(),
            "%OS%\\logs".to_owned(),
        ] {
            let links = detect_links_with_path_kind(&text, |_| {
                panic!("non-path environment target must not reach metadata")
            });
            assert!(links.is_empty());
        }
    }

    #[test]
    fn environment_markers_in_http_targets_remain_url_data() {
        let target = "https://example.com/%LOCALAPPDATA%/logs?value=%20";
        let links = detect_links(target);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].copy_value, target);
        assert_eq!(links[0].kind, DetectedLinkKind::Web);
    }

    #[test]
    fn extracts_http_urls_and_trims_punctuation() {
        let links = detect_links("看这个 https://example.com/a?b=1。 还有 https://x.test/p,");
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].copy_value, "https://example.com/a?b=1");
        assert_eq!(links[0].kind, DetectedLinkKind::Web);
        assert_eq!(links[1].copy_value, "https://x.test/p");
        assert_eq!(links[1].kind, DetectedLinkKind::Web);
    }

    #[test]
    fn bare_domains_with_a_path_are_recognized_as_web_targets() {
        let links = detect_links("image.routerapi.net");
        let bare = links
            .iter()
            .find(|link| link.copy_value.contains("routerapi.net"))
            .expect("bare domain with a path must be recognized");
        assert_eq!(bare.copy_value, "image.routerapi.net");
        assert_eq!(bare.kind, DetectedLinkKind::Web);
    }

    #[test]
    fn existing_executable_and_directory_paths_keep_distinct_local_kinds() {
        let directory = tempfile::tempdir().expect("local-path fixture directory");
        let executable = directory.path().join("Throne.exe");
        std::fs::write(&executable, b"fixture").expect("local executable fixture");
        let executable_text = executable.to_string_lossy().into_owned();
        let directory_text = directory.path().to_string_lossy().into_owned();
        let links = detect_links(&format!("{executable_text}\n{directory_text}"));

        let file = links
            .iter()
            .find(|link| link.copy_value == executable_text)
            .expect("existing executable must be recognized");
        assert_eq!(file.kind, DetectedLinkKind::LocalFile);
        let folder = links
            .iter()
            .find(|link| link.copy_value == directory_text)
            .expect("existing directory must be recognized");
        assert_eq!(folder.kind, DetectedLinkKind::LocalDirectory);
    }

    #[test]
    fn existing_drive_paths_are_recognized() {
        let manifest = env!("CARGO_MANIFEST_DIR");
        let path = format!("{}\\Cargo.toml", manifest.trim_end_matches('\\'));
        let links = detect_links(&format!("文件在 {}", path));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].copy_value, path);
        assert_eq!(links[0].kind, DetectedLinkKind::LocalFile);
    }

    #[test]
    fn nonexistent_paths_are_ignored() {
        assert!(detect_links("D:\\Down\\不存在的路径\\file.zip").is_empty());
    }

    #[test]
    fn plain_text_yields_nothing_and_all_copied_links_are_retained() {
        assert!(detect_links("普通一句话，没有链接").is_empty());
        let many = (0..32)
            .map(|i| format!("https://host{i}.test/x"))
            .collect::<Vec<_>>()
            .join(" ");
        let links = detect_links(&many);
        assert_eq!(links.len(), 32, "copied links are not truncated to eight");
        assert_eq!(
            links.last().expect("last copied link").copy_value,
            "https://host31.test/x"
        );
    }

    #[test]
    fn existing_paths_with_spaces_and_parentheses_are_kept_whole() {
        let root = tempfile::tempdir().expect("path fixture root");
        let directory = root.path().join("Program Files (x64)");
        std::fs::create_dir(&directory).expect("spaced directory fixture");
        let file = directory.join("My App.exe");
        std::fs::write(&file, b"fixture").expect("spaced file fixture");
        for (path, kind) in [
            (&file, DetectedLinkKind::LocalFile),
            (&directory, DetectedLinkKind::LocalDirectory),
        ] {
            let value = path.to_string_lossy();
            for text in [
                value.to_string(),
                format!("\"{value}\""),
                format!("'{value}'"),
                format!("<{value}>"),
            ] {
                let links = detect_links(&text);
                assert_eq!(links.len(), 1, "whole path: {text}");
                assert_eq!(links[0].copy_value, value);
                assert_eq!(links[0].kind, kind);
            }
        }
        let links = detect_links(&format!(
            "文件 \"{}\" 目录 <{}> https://example.com/download",
            file.display(),
            directory.display()
        ));
        assert_eq!(links.len(), 3);
        assert_eq!(links[0].copy_value, file.to_string_lossy());
        assert_eq!(links[1].copy_value, directory.to_string_lossy());
        assert_eq!(links[2].kind, DetectedLinkKind::Web);
    }

    #[test]
    fn url_parentheses_and_query_are_preserved_inside_prose_wrappers() {
        let url = "https://en.wikipedia.org/wiki/Function_(mathematics)";
        for text in [
            url.to_string(),
            format!("({url})。"),
            format!("[{url}]，"),
            format!("<{url}>"),
        ] {
            let links = detect_links(&text);
            assert_eq!(links.len(), 1, "wrapped URL: {text}");
            assert_eq!(links[0].copy_value, url, "wrapped URL: {text}");
        }
        let url = "https://example.com/search?q=(first)&next=%28second%29#section";
        assert_eq!(detect_links(url)[0].copy_value, url);
    }

    #[test]
    fn incomplete_urls_invalid_hosts_and_email_are_not_web_links() {
        for text in [
            "https://",
            "http://",
            "https:///missing-host",
            "https://?query=test",
            "https://:443/path",
            "https://example.com:bad/path",
            "https://foo..com/path",
            "https://-bad.com/path",
            "user@example.com",
            "not..example.com",
            "bad_.com",
            "ftp://example.com/file",
            "https://bad(host.com)",
        ] {
            assert!(detect_links(text).is_empty(), "not a web target: {text}");
        }
    }

    #[test]
    fn valid_web_hosts_ports_and_bare_domain_queries_keep_original_values() {
        for url in [
            "HTTP://example.com/path",
            "https://localhost:8080/path",
            "http://127.0.0.1:8080/path",
            "http://[::1]/path",
            "https://例子.com/资料",
            "example.com?download=1",
            "example.com:8443/path?download=1",
            "image.routerapi.net/file_(1).zip",
        ] {
            let links = detect_links(url);
            assert_eq!(links.len(), 1, "valid web target: {url}");
            assert_eq!(links[0].copy_value, url);
            assert_eq!(links[0].kind, DetectedLinkKind::Web);
            assert_eq!(links[0].display, url);
            assert_eq!(links[0].kind.label(), "web");
        }
        assert_eq!(
            detect_links("example.com/path),")[0].copy_value,
            "example.com/path"
        );
    }

    #[test]
    fn quoted_paths_preserve_apostrophes_and_do_not_match_a_missing_paths_prefix() {
        let root = tempfile::tempdir().expect("quoted path fixture root");
        let file = root.path().join("O'Brien report.txt");
        std::fs::write(&file, b"fixture").expect("apostrophe file fixture");
        let value = file.to_string_lossy();
        for text in [
            value.to_string(),
            format!("\"{value}\""),
            format!("<{value}>"),
            format!("({value})"),
        ] {
            let links = detect_links(&text);
            assert_eq!(links.len(), 1, "quoted path: {text}");
            assert_eq!(links[0].copy_value, value);
            assert_eq!(links[0].kind, DetectedLinkKind::LocalFile);
        }
        std::fs::write(root.path().join("report"), b"prefix").expect("existing prefix fixture");
        let missing = root.path().join("report draft.txt");
        let links = detect_links(&format!("\"{}\" https://example.com", missing.display()));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].copy_value, "https://example.com");
    }

    #[test]
    fn prose_wrappers_and_url_apostrophes_keep_the_complete_target() {
        let url = "https://example.com/wiki/Function_(math)";
        for text in [
            format!("见({url})"),
            format!("见（{url}）"),
            format!("'{url}'"),
        ] {
            let links = detect_links(&text);
            assert_eq!(links.len(), 1, "prose wrapper: {text}");
            assert_eq!(links[0].copy_value, url);
        }
        let url = "https://example.com/O'Brien?q=it's#part";
        assert_eq!(detect_links(url)[0].copy_value, url);
        let url = "https://example.com/条目（内容）";
        assert_eq!(detect_links(&format!("见（{url}）"))[0].copy_value, url);
    }

    #[test]
    fn duplicate_and_line_limits_apply_after_target_extraction() {
        let url = "https://example.com/path_(1)";
        let links = detect_links(&format!("{url}\n({url})\n<{url}>"));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].copy_value, url);
        assert!(detect_links(&format!("{}{url}", "plain text\n".repeat(64))).is_empty());
        assert_eq!(
            detect_links(&format!("{}{url}", "plain text\n".repeat(63))).len(),
            1
        );
    }
    #[test]
    fn markdown_destinations_replace_labels_and_preserve_balanced_targets() {
        for (text, target) in [
            ("[https://x.test/p](https://x.test/p),", "https://x.test/p"),
            (
                "[下载地址](https://example.com/file.zip)",
                "https://example.com/file.zip",
            ),
            (
                "[https://shown.example/a](https://target.example/b)",
                "https://target.example/b",
            ),
            (
                "[下载](https://example.com/file_(1).zip \"安装包\")",
                "https://example.com/file_(1).zip",
            ),
            (
                "[下载](<https://example.com/file_(1).zip> '安装包')",
                "https://example.com/file_(1).zip",
            ),
        ] {
            let links = detect_links(text);
            assert_eq!(links.len(), 1, "Markdown target: {text}");
            assert_eq!(links[0].copy_value, target);
        }
    }

    #[test]
    fn explicit_and_prose_url_punctuation_have_distinct_boundaries() {
        for (text, target) in [
            ("https://example.com/a!", "https://example.com/a!"),
            ("https://example.com/a;", "https://example.com/a;"),
            ("https://example.com/a?x=1,", "https://example.com/a?x=1,"),
            (
                "https://example.com/?q=你好。",
                "https://example.com/?q=你好。",
            ),
            ("<https://example.com/a!>", "https://example.com/a!"),
            ("\"https://example.com/a;\"", "https://example.com/a;"),
            ("见 https://example.com/a!", "https://example.com/a"),
            (
                "见（https://example.com/a?x=1,）",
                "https://example.com/a?x=1",
            ),
        ] {
            let links = detect_links(text);
            assert_eq!(links.len(), 1, "boundary: {text}");
            assert_eq!(links[0].copy_value, target, "boundary: {text}");
        }
    }

    #[test]
    fn single_quoted_targets_keep_internal_apostrophes() {
        assert_eq!(
            detect_links("'https://example.com/O'Brien'")[0].copy_value,
            "https://example.com/O'Brien"
        );
        let root = tempfile::tempdir().expect("quoted path fixture");
        std::fs::write(root.path().join("O"), b"prefix").expect("prefix fixture");
        let full = root.path().join("O'Brien report.txt");
        std::fs::write(&full, b"full").expect("full fixture");
        let links = detect_links(&format!("'{}'", full.display()));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].copy_value, full.to_string_lossy());
    }

    #[test]
    fn chinese_prose_and_sentence_punctuation_set_url_boundaries() {
        for (text, target) in [
            (
                "下载https://example.com/file.zip",
                "https://example.com/file.zip",
            ),
            (
                "https://example.com/file.zip，下载后解压",
                "https://example.com/file.zip",
            ),
            (
                "<https://example.com/文件，下载>",
                "https://example.com/文件，下载",
            ),
            ("https://example.com/文件，", "https://example.com/文件，"),
        ] {
            let links = detect_links(text);
            assert_eq!(links.len(), 1, "Chinese boundary: {text}");
            assert_eq!(links[0].copy_value, target);
        }
    }

    #[test]
    fn missing_complete_path_never_falls_back_to_existing_prefix() {
        let root = tempfile::tempdir().expect("whole path fixture");
        std::fs::write(root.path().join("report"), b"prefix").expect("prefix fixture");
        let missing = root.path().join("report draft.txt");
        assert!(detect_links(&missing.to_string_lossy()).is_empty());
    }

    #[test]
    fn duplicate_missing_paths_are_checked_once() {
        let mut checks = 0;
        let path = "C:\\missing\\report.txt";
        let links = detect_links_with_path_kind(&format!("{path}\n{path}\n'{path}'"), |_| {
            checks += 1;
            None
        });
        assert!(links.is_empty());
        assert_eq!(checks, 1);
    }

    #[test]
    fn candidate_budget_ignores_plain_words_and_limits_filesystem_checks() {
        let prose = format!("{} https://example.com/late", "word ".repeat(150));
        assert_eq!(
            detect_links(&prose)[0].copy_value,
            "https://example.com/late"
        );
        let paths = (0..130)
            .map(|i| format!("C:\\missing\\{i}.txt"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut checks = 0;
        let links =
            detect_links_with_path_kind(&format!("{paths}\nhttps://example.com/late"), |_| {
                checks += 1;
                None
            });
        assert!(links.is_empty());
        assert_eq!(checks, 64, "line limit also bounds metadata");
        let mut checks = 0;
        let inline = (0..130)
            .map(|i| format!("'C:\\missing\\{i}.txt'"))
            .collect::<Vec<_>>()
            .join(" ");
        let links =
            detect_links_with_path_kind(&format!("{inline} https://example.com/late"), |_| {
                checks += 1;
                None
            });
        assert!(links.is_empty());
        assert_eq!(checks, 128);
        let many = (0..130)
            .map(|i| format!("https://example.com/{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let links = detect_links(&many);
        assert_eq!(links.len(), MAX_CANDIDATES);
        assert_eq!(
            links.last().expect("last admitted candidate").copy_value,
            "https://example.com/127"
        );
    }

    #[test]
    fn literal_url_brackets_and_multiple_prose_targets_keep_their_boundaries() {
        for url in [
            "http://[::1]/path",
            "https://example.com/a[1].zip",
            "https://example.com/[label](https://target.example/a)",
        ] {
            assert_eq!(detect_links(url)[0].copy_value, url);
        }
        let links =
            detect_links("下载https://example.com/one，please另一个https://example.com/two；继续");
        assert_eq!(
            links
                .iter()
                .map(|link| link.copy_value.as_str())
                .collect::<Vec<_>>(),
            vec!["https://example.com/one", "https://example.com/two"]
        );
        let url = "https://example.com/?q=你好。世界";
        assert_eq!(detect_links(&format!("<{url}>"))[0].copy_value, url);
    }

    #[test]
    fn repeated_negative_candidates_do_not_exhaust_the_distinct_budget() {
        let text = format!(
            "{} https://example.com/late",
            "'C:\\missing\\same.txt' ".repeat(200)
        );
        let mut checks = 0;
        let links = detect_links_with_path_kind(&text, |_| {
            checks += 1;
            None
        });
        assert_eq!(checks, 1);
        assert_eq!(links[0].copy_value, "https://example.com/late");
    }

    #[test]
    fn prose_closing_wrappers_end_the_target_without_cutting_balanced_url_brackets() {
        for (text, expected) in [
            (
                "请看（https://example.com/a）然后继续",
                "https://example.com/a",
            ),
            (
                "请看(https://example.com/Function_(math))then",
                "https://example.com/Function_(math)",
            ),
            ("请看[http://[::1]/a]然后继续", "http://[::1]/a"),
        ] {
            let values = detect_links(text)
                .into_iter()
                .map(|link| link.copy_value)
                .collect::<Vec<_>>();
            assert_eq!(values, vec![expected], "prose boundary: {text}");
        }
        let raw = "https://example.com/a)literal";
        assert_eq!(detect_links(raw)[0].copy_value, raw);
    }

    #[test]
    fn single_quoted_possessive_paths_are_complete_and_multiple_paths_stay_separate() {
        let root = tempfile::tempdir().expect("possessive path fixture");
        std::fs::write(root.path().join("James"), b"prefix").expect("existing prefix");
        let full = root.path().join("James' report.txt");
        let other = root.path().join("Other report.txt");
        std::fs::write(&full, b"full").expect("full path");
        std::fs::write(&other, b"other").expect("other path");
        let links = detect_links(&format!("'{}'", full.display()));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].copy_value, full.to_string_lossy());
        let links = detect_links(&format!("'{}' '{}'", full.display(), other.display()));
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].copy_value, full.to_string_lossy());
        assert_eq!(links[1].copy_value, other.to_string_lossy());
    }

    #[test]
    fn bare_url_path_and_query_at_signs_are_not_email_authorities() {
        let target = "example.com/path@part?email=user@example.org";
        let links = detect_links(target);
        assert_eq!(
            links
                .into_iter()
                .map(|link| link.copy_value)
                .collect::<Vec<_>>(),
            vec![target]
        );
        assert!(detect_links("user@example.com").is_empty());
    }

    #[test]
    fn unsupported_url_schemes_never_become_drive_path_probes() {
        let mut checks = 0;
        let links =
            detect_links_with_path_kind("ftp://example.com/file file:///C:/file.txt", |_| {
                checks += 1;
                Some(DetectedLinkKind::LocalFile)
            });
        assert_eq!(
            checks, 0,
            "unsupported schemes must not probe drive suffixes"
        );
        assert!(links.is_empty());
    }

    #[test]
    fn expanded_tlds_match_while_code_identifiers_and_source_filenames_are_excluded() {
        for domain in [
            "openai.ai",
            "docs.rs",
            "example.co",
            "notion.so",
            "discord.gg",
            "brew.sh",
            "mit.edu",
            "nasa.gov",
            "yahoo.co.jp",
            "bbc.co.uk",
            "heise.de",
            "example.top",
            "example.cloud",
            "example.tech",
            "lib.rs/crates/serde",
            "https://lib.rs",
            "https://System.Net/docs",
            "GitHub.com",
        ] {
            let links = detect_links(domain);
            assert_eq!(links.len(), 1, "expected web domain: {domain}");
            assert_eq!(links[0].copy_value, domain);
            assert_eq!(links[0].kind, DetectedLinkKind::Web);
        }

        for non_link in [
            "System.Net",
            "System.IO",
            "System.App",
            "System.Net.Http",
            "Task.Run",
            "myVar.top",
            "main.cc",
            "lib.rs",
            "mod.rs",
            "build.rs",
            "install.sh",
            "libc.so",
            "foo.py",
            "index.js",
            "Cargo.toml",
        ] {
            assert!(
                detect_links(non_link).is_empty(),
                "code identifier or source filename must be excluded: {non_link}"
            );
        }
    }

    #[test]
    fn offline_unc_probe_times_out_within_budget_without_blocking_urls() {
        let started = std::time::Instant::now();
        let links = detect_links_with_unc_probe_budget(
            "\\\\offline-host\\share\\a.txt\n\\\\offline-host\\share\\b.txt\nhttps://example.com/ok",
            std::time::Duration::from_millis(60),
            |path| {
                if path.starts_with(r"\\offline-host") {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                }
                Some(DetectedLinkKind::LocalFile)
            },
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(300),
            "offline UNC probe must time out quickly and short-circuit same host (took {elapsed:?})"
        );
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].copy_value, "https://example.com/ok");

        let fast_unc = detect_links_with_unc_probe_budget(
            r"\\online-host\share\report.txt",
            std::time::Duration::from_millis(200),
            |_| Some(DetectedLinkKind::LocalFile),
        );
        assert_eq!(fast_unc.len(), 1);
        assert_eq!(fast_unc[0].kind, DetectedLinkKind::LocalFile);
    }

    #[test]
    fn bare_code_property_identifiers_are_excluded_while_scheme_and_path_urls_still_match() {
        for non_link in [
            "std.io",
            "std.net",
            "user.id",
            "file.name",
            "rect.top",
            "task.run",
            "log.info",
            "console.info",
            "self.id",
            "self.name",
            "self.io",
            "self.app",
            "self.com",
            "window.top",
            "document.info",
            "config.app",
            "state.is",
            "item.id",
            "node.io",
            "data.store",
            "app.run",
            "err.info",
            "res.to",
            "req.in",
            "ctx.net",
            "sys.io",
            "os.sh",
            "fs.rs",
            "go.to",
            "nav.link",
            "next.page",
            "User.id",
            "File.name",
            "Rect.top",
            "Task.run",
            "Log.info",
            "Console.info",
            "Std.io",
            "System.net",
        ] {
            assert!(
                detect_links(non_link).is_empty(),
                "code identifier must not match as a bare web link: {non_link}"
            );
        }

        for valid_url in [
            "https://std.io/docs",
            "https://user.id/profile",
            "https://rect.top",
            "https://console.info/feed",
            "std.io/docs",
            "user.id/profile",
            "app.store/checkout",
            "my.page?view=1",
            "go.to/target#section",
            "example.top:8443",
            "GitHub.com",
            "example.top",
        ] {
            let links = detect_links(valid_url);
            assert_eq!(links.len(), 1, "valid URL must still match: {valid_url}");
            assert_eq!(links[0].copy_value, valid_url);
            assert_eq!(links[0].kind, DetectedLinkKind::Web);
        }
    }

    #[test]
    fn extended_unc_paths_resolve_server_key_and_isolate_timeouts_per_host() {
        assert_eq!(
            unc_server_key(r"\\?\UNC\Server\Share\file.txt").as_deref(),
            Some("server")
        );
        assert_eq!(
            unc_server_key(r"\\?\unc\OTHER-HOST/Share/file.txt").as_deref(),
            Some("other-host")
        );
        assert_eq!(
            unc_server_key(r"\\PlainServer\Share\file.txt").as_deref(),
            Some("plainserver")
        );

        let started = std::time::Instant::now();
        let links = detect_links_with_unc_probe_budget(
            "\\\\?\\UNC\\offline-host\\share\\a.txt\n\\\\?\\unc\\offline-host\\share\\b.txt\n\\\\offline-host\\share\\c.txt\n\\\\?\\UNC\\online-host\\share\\ok.txt",
            std::time::Duration::from_millis(60),
            |path| {
                if path.to_ascii_lowercase().contains("offline-host") {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    return Some(DetectedLinkKind::LocalFile);
                }
                Some(DetectedLinkKind::LocalFile)
            },
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(300),
            "extended UNC timeout must short-circuit same host without blocking other hosts (took {elapsed:?})"
        );
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].copy_value, r"\\?\UNC\online-host\share\ok.txt");
        assert_eq!(links[0].kind, DetectedLinkKind::LocalFile);
    }
}
