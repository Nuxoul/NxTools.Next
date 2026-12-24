//! Shared offline bounded text intelligence engine used by Selection Dot (`滑动小点`).
//! Reuses `link_detector` for URL/domain/local-path/%ENV%/UNC extraction and `currency`
//! for amount parsing and rate conversion. Zero network calls and zero regex backtracking.

use std::collections::HashSet;

use chrono::{Local, TimeZone as _};
use nxtools_core::{SmartRecognitionToggles, YenSymbolCurrency};

use crate::tools::currency::{self, RateSnapshot};
use crate::tools::link_detector::{self, DetectedLinkKind};

pub(crate) const MAX_SMART_TARGETS: usize = 16;
const MAX_ANALYZE_BYTES: usize = 64 * 1024;
const MAX_ARITHMETIC_DEPTH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SmartTargetKind {
    CloudDrive {
        provider: &'static str,
        url: String,
        passcode: Option<String>,
        auto_append_pwd: bool,
    },
    DownloadUri {
        scheme: &'static str,
        uri: String,
    },
    LocalDirectory {
        path: String,
    },
    LocalFile {
        path: String,
    },
    WebUrl {
        url: String,
    },
    BilibiliVideo {
        id: String,
        url: String,
    },
    Doi {
        doi: String,
        url: String,
    },
    RegistryPath {
        path: String,
    },
    IpAddress {
        url: String,
    },
    Email {
        email: String,
    },
    Courier {
        tracking_number: String,
        url: String,
    },
    QqNumber {
        uin: String,
        uri: String,
    },
    SafeCommand {
        command: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SmartTarget {
    pub kind: SmartTargetKind,
    pub action_label: String,
    pub display: String,
    pub copy_value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InlineResultKind {
    Arithmetic {
        formatted: String,
    },
    Currency {
        formatted: String,
    },
    Color {
        rgba: [u8; 4],
        alternate: String,
    },
    Timestamp {
        formatted_local: String,
    },
    Decoded {
        encoding: &'static str,
        decoded: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InlineResult {
    pub kind: InlineResultKind,
    pub pill_label: String,
    pub copy_value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TextIntelligenceResult {
    pub targets: Vec<SmartTarget>,
    pub download_urls: Vec<String>,
    pub markdown_paths: Vec<String>,
    pub inline_results: Vec<InlineResult>,
}

#[derive(Debug, Clone)]
pub(crate) struct CurrencyContext {
    pub rates: Option<RateSnapshot>,
    pub target_currency: String,
    pub yen_symbol_currency: YenSymbolCurrency,
}

impl Default for CurrencyContext {
    fn default() -> Self {
        Self {
            rates: None,
            target_currency: "CNY".into(),
            yen_symbol_currency: YenSymbolCurrency::Cny,
        }
    }
}

pub(crate) fn analyze_text(
    raw_text: &str,
    toggles: &SmartRecognitionToggles,
    currency_ctx: &CurrencyContext,
) -> TextIntelligenceResult {
    analyze_text_with_path_probe(raw_text, toggles, currency_ctx, probe_local_path)
}

pub(crate) fn analyze_text_with_path_probe(
    raw_text: &str,
    toggles: &SmartRecognitionToggles,
    currency_ctx: &CurrencyContext,
    path_probe: impl Fn(&str) -> Option<DetectedLinkKind> + Send + Sync + Clone + 'static,
) -> TextIntelligenceResult {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ANALYZE_BYTES {
        return TextIntelligenceResult::default();
    }

    let mut result = TextIntelligenceResult::default();
    let mut seen_targets = HashSet::new();
    let mut seen_downloads = HashSet::new();
    fn push_target(
        result: &mut TextIntelligenceResult,
        seen_targets: &mut HashSet<String>,
        target: SmartTarget,
    ) {
        if result.targets.len() >= MAX_SMART_TARGETS {
            return;
        }
        let key = format!("{}:{}", target.action_label, target.copy_value);
        if seen_targets.insert(key) {
            result.targets.push(target);
        }
    }
    fn push_download(
        result: &mut TextIntelligenceResult,
        seen_downloads: &mut HashSet<String>,
        url: String,
    ) {
        if seen_downloads.insert(url.clone()) {
            result.download_urls.push(url);
        }
    }

    fn push_markdown_path(result: &mut TextIntelligenceResult, path: &str) {
        if is_markdown_file_path(path) && !result.markdown_paths.iter().any(|p| p == path) {
            result.markdown_paths.push(path.to_owned());
        }
    }

    // 1. Cloud-drive share links + passcode extraction (highest priority, supersedes plain Web URL).
    let mut cloud_urls = HashSet::new();
    if toggles.cloud_drive
        && let Some(cloud) = detect_cloud_drive(trimmed)
    {
        if let SmartTargetKind::CloudDrive { ref url, .. } = cloud.kind {
            cloud_urls.insert(strip_scheme_and_query(url));
        }
        push_target(&mut result, &mut seen_targets, cloud);
    }

    // 2. Download-protocol URIs (magnet:, ed2k://, ftp://, thunder://).
    if toggles.download_uri {
        for (scheme, uri) in extract_download_uris(trimmed) {
            push_download(&mut result, &mut seen_downloads, uri.clone());
            push_target(
                &mut result,
                &mut seen_targets,
                SmartTarget {
                    kind: SmartTargetKind::DownloadUri {
                        scheme,
                        uri: uri.clone(),
                    },
                    action_label: "打开链接".into(),
                    display: uri.clone(),
                    copy_value: uri,
                },
            );
        }
    }

    // 3. file:/// URIs with UTF-8 percent-decoding for Chinese paths.
    if toggles.local_path
        && let Some(decoded) = decode_file_uri(trimmed)
        && let Some(kind) = path_probe(&decoded)
    {
        let (target_kind, label) = match kind {
            DetectedLinkKind::LocalDirectory => (
                SmartTargetKind::LocalDirectory {
                    path: decoded.clone(),
                },
                "打开文件夹",
            ),
            _ => {
                push_markdown_path(&mut result, &decoded);
                (
                    SmartTargetKind::LocalFile {
                        path: decoded.clone(),
                    },
                    "定位文件",
                )
            }
        };
        push_target(
            &mut result,
            &mut seen_targets,
            SmartTarget {
                kind: target_kind,
                action_label: label.into(),
                display: decoded.clone(),
                copy_value: decoded,
            },
        );
    }

    // 4. Shared link_detector for Web URLs, bare domains, drive/%ENV%/UNC paths.
    if toggles.web_url || toggles.local_path {
        let detected = link_detector::detect_links_with_unc_probe_budget(
            trimmed,
            std::time::Duration::from_millis(600),
            path_probe.clone(),
        );
        for item in detected {
            match item.kind {
                DetectedLinkKind::Web if toggles.web_url => {
                    let full_url = if item.copy_value.contains("://") {
                        item.copy_value.clone()
                    } else {
                        format!("https://{}", item.copy_value)
                    };
                    if cloud_urls.contains(&strip_scheme_and_query(&full_url)) {
                        continue;
                    }
                    if crate::downloads::DownloadApplication::admits_link_download(&full_url) {
                        push_download(&mut result, &mut seen_downloads, full_url.clone());
                    }
                    push_target(
                        &mut result,
                        &mut seen_targets,
                        SmartTarget {
                            kind: SmartTargetKind::WebUrl {
                                url: full_url.clone(),
                            },
                            action_label: "打开网页".into(),
                            display: item.display,
                            copy_value: full_url,
                        },
                    );
                }
                DetectedLinkKind::LocalDirectory if toggles.local_path => {
                    push_target(
                        &mut result,
                        &mut seen_targets,
                        SmartTarget {
                            kind: SmartTargetKind::LocalDirectory {
                                path: item.copy_value.clone(),
                            },
                            action_label: "打开文件夹".into(),
                            display: item.display,
                            copy_value: item.copy_value,
                        },
                    );
                }
                DetectedLinkKind::LocalFile if toggles.local_path => {
                    push_markdown_path(&mut result, &item.copy_value);
                    push_target(
                        &mut result,
                        &mut seen_targets,
                        SmartTarget {
                            kind: SmartTargetKind::LocalFile {
                                path: item.copy_value.clone(),
                            },
                            action_label: "定位文件".into(),
                            display: item.display,
                            copy_value: item.copy_value,
                        },
                    );
                }
                _ => {}
            }
        }
    }

    // Single-line token recognizers (run on trimmed single-line selections).
    let single_line = !trimmed.contains('\n') && !trimmed.contains('\r');
    let mut matched_doi = false;

    if single_line {
        // 5. Bilibili BV / av IDs.
        if toggles.bilibili_id
            && let Some(id) = parse_bilibili_id(trimmed)
        {
            let url = format!("https://www.bilibili.com/video/{id}");
            push_target(
                &mut result,
                &mut seen_targets,
                SmartTarget {
                    kind: SmartTargetKind::BilibiliVideo {
                        id: id.clone(),
                        url: url.clone(),
                    },
                    action_label: "打开 B站".into(),
                    display: id,
                    copy_value: url,
                },
            );
        }

        // 6. Academic DOI (evaluated BEFORE arithmetic so numeric DOIs never divide).
        if toggles.doi
            && let Some(doi) = parse_doi(trimmed)
        {
            matched_doi = true;
            let url = format!("https://doi.org/{doi}");
            push_target(
                &mut result,
                &mut seen_targets,
                SmartTarget {
                    kind: SmartTargetKind::Doi {
                        doi: doi.clone(),
                        url: url.clone(),
                    },
                    action_label: "打开 DOI".into(),
                    display: doi,
                    copy_value: url,
                },
            );
        }

        // 7. Windows Registry path.
        if toggles.registry_path
            && let Some(reg) = parse_registry_path(trimmed)
        {
            push_target(
                &mut result,
                &mut seen_targets,
                SmartTarget {
                    kind: SmartTargetKind::RegistryPath { path: reg.clone() },
                    action_label: "定位注册表".into(),
                    display: reg.clone(),
                    copy_value: reg,
                },
            );
        }

        // 8. IPv4[:port] (only if not already matched as a full http URL).
        if toggles.ipv4
            && result.targets.is_empty()
            && let Some(ip_url) = parse_ipv4_url(trimmed)
        {
            push_target(
                &mut result,
                &mut seen_targets,
                SmartTarget {
                    kind: SmartTargetKind::IpAddress {
                        url: ip_url.clone(),
                    },
                    action_label: "打开网页".into(),
                    display: trimmed.to_owned(),
                    copy_value: ip_url,
                },
            );
        }

        // 9. Email address.
        if toggles.email
            && let Some(email) = parse_email(trimmed)
        {
            push_target(
                &mut result,
                &mut seen_targets,
                SmartTarget {
                    kind: SmartTargetKind::Email {
                        email: email.clone(),
                    },
                    action_label: "发送邮件".into(),
                    display: email.clone(),
                    copy_value: email,
                },
            );
        }

        // 10. Safe arithmetic evaluation (skip if matched as DOI or URL/path).
        if toggles.arithmetic
            && !matched_doi
            && result.targets.is_empty()
            && let Some(formatted) = evaluate_arithmetic(trimmed)
        {
            result.inline_results.push(InlineResult {
                kind: InlineResultKind::Arithmetic {
                    formatted: formatted.clone(),
                },
                pill_label: format!("= {formatted}"),
                copy_value: formatted.clone(),
            });
        }

        // 11. Currency conversion reusing tools/currency.rs.
        if toggles.currency
            && let Some(converted) = evaluate_currency(trimmed, currency_ctx)
        {
            result.inline_results.push(converted);
        }

        // 12. Color literals (HEX / RGB).
        if toggles.color
            && let Some(color) = parse_color(trimmed)
        {
            result.inline_results.push(color);
        }

        // 13. Unix timestamp (10-digit seconds or 13-digit milliseconds).
        if toggles.timestamp
            && let Some(ts) = parse_unix_timestamp(trimmed)
        {
            result.inline_results.push(ts);
        }

        // 13b. Offline encoding auto-decode (URL percent / Unicode escape / readable Base64).
        if toggles.encoding_decode
            && let Some(decoded) = try_decode_encoded_text(trimmed)
        {
            result.inline_results.push(decoded);
        }

        // Opt-in 14: Courier tracking number.
        if toggles.courier && result.targets.is_empty() && is_courier_number(trimmed) {
            let url = format!("https://www.kuaidi100.com/?nu={trimmed}");
            push_target(
                &mut result,
                &mut seen_targets,
                SmartTarget {
                    kind: SmartTargetKind::Courier {
                        tracking_number: trimmed.to_owned(),
                        url: url.clone(),
                    },
                    action_label: "查快递".into(),
                    display: trimmed.to_owned(),
                    copy_value: url,
                },
            );
        }

        // Opt-in 15: QQ number (excluding 11-digit PRC mobile numbers).
        if toggles.qq_number && is_qq_number(trimmed) {
            let uri = format!("tencent://message/?uin={trimmed}&Site=&Menu=yes");
            push_target(
                &mut result,
                &mut seen_targets,
                SmartTarget {
                    kind: SmartTargetKind::QqNumber {
                        uin: trimmed.to_owned(),
                        uri: uri.clone(),
                    },
                    action_label: "打开 QQ".into(),
                    display: trimmed.to_owned(),
                    copy_value: trimmed.to_owned(),
                },
            );
        }

        // Opt-in 16: Whitelisted safe system commands / ms-settings: URIs.
        if toggles.safe_commands
            && result.targets.is_empty()
            && let Some(cmd) = parse_whitelisted_command(trimmed)
        {
            push_target(
                &mut result,
                &mut seen_targets,
                SmartTarget {
                    kind: SmartTargetKind::SafeCommand {
                        command: cmd.clone(),
                    },
                    action_label: "运行命令".into(),
                    display: cmd.clone(),
                    copy_value: cmd,
                },
            );
        }
    }

    result
}

fn probe_local_path(path: &str) -> Option<DetectedLinkKind> {
    let meta = std::path::Path::new(path).metadata().ok()?;
    Some(if meta.is_dir() {
        DetectedLinkKind::LocalDirectory
    } else {
        DetectedLinkKind::LocalFile
    })
}

fn is_markdown_file_path(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

fn format_decode_pill(encoding: &str, decoded: &str) -> String {
    let compact: String = decoded
        .chars()
        .map(|c| {
            if matches!(c, '\r' | '\n' | '\t') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = compact.trim();
    let mut preview = String::new();
    for (count, ch) in trimmed.chars().enumerate() {
        if count >= 14 {
            preview.push('…');
            break;
        }
        preview.push(ch);
    }
    format!("{encoding}: {preview}")
}

fn is_readable_decoded_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut total = 0usize;
    let mut printable = 0usize;
    for ch in trimmed.chars() {
        if ch == '\0' || ch == '\u{FFFD}' {
            return false;
        }
        total += 1;
        if !ch.is_control() || matches!(ch, '\n' | '\r' | '\t') {
            printable += 1;
        }
    }
    total > 0 && printable * 100 >= total * 95
}

fn try_decode_encoded_text(input: &str) -> Option<InlineResult> {
    if let Some(decoded) = try_decode_url_percent(input) {
        return Some(InlineResult {
            pill_label: format_decode_pill("URL", &decoded),
            kind: InlineResultKind::Decoded {
                encoding: "URL",
                decoded: decoded.clone(),
            },
            copy_value: decoded,
        });
    }
    if let Some(decoded) = try_decode_unicode_escapes(input) {
        return Some(InlineResult {
            pill_label: format_decode_pill("Unicode", &decoded),
            kind: InlineResultKind::Decoded {
                encoding: "Unicode",
                decoded: decoded.clone(),
            },
            copy_value: decoded,
        });
    }
    if let Some(decoded) = try_decode_base64(input) {
        return Some(InlineResult {
            pill_label: format_decode_pill("Base64", &decoded),
            kind: InlineResultKind::Decoded {
                encoding: "Base64",
                decoded: decoded.clone(),
            },
            copy_value: decoded,
        });
    }
    None
}

fn try_decode_url_percent(input: &str) -> Option<String> {
    if !input.contains('%') || input.len() > 4096 {
        return None;
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let mut decoded_sequences = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            decoded_sequences += 1;
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    if decoded_sequences == 0 {
        return None;
    }
    let decoded = String::from_utf8(out).ok()?;
    if decoded == input || !is_readable_decoded_text(&decoded) {
        return None;
    }
    Some(decoded)
}

fn try_decode_unicode_escapes(input: &str) -> Option<String> {
    if (!input.contains("\\u") && !input.contains("\\U")) || input.len() > 4096 {
        return None;
    }
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut decoded_count = 0usize;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1] == 'u' {
            // \u{1F600} form
            if i + 2 < chars.len() && chars[i + 2] == '{' {
                if let Some(end_rel) = chars[i + 3..].iter().position(|&c| c == '}') {
                    let hex_slice: String = chars[i + 3..i + 3 + end_rel].iter().collect();
                    if (1..=6).contains(&hex_slice.len())
                        && let Ok(cp) = u32::from_str_radix(&hex_slice, 16)
                        && let Some(ch) = char::from_u32(cp)
                    {
                        out.push(ch);
                        decoded_count += 1;
                        i = i + 3 + end_rel + 1;
                        continue;
                    }
                }
            } else if i + 6 <= chars.len() {
                let hex4: String = chars[i + 2..i + 6].iter().collect();
                if let Ok(unit1) = u16::from_str_radix(&hex4, 16) {
                    if (0xD800..=0xDBFF).contains(&unit1)
                        && i + 12 <= chars.len()
                        && chars[i + 6] == '\\'
                        && chars[i + 7] == 'u'
                    {
                        let hex4_low: String = chars[i + 8..i + 12].iter().collect();
                        if let Ok(unit2) = u16::from_str_radix(&hex4_low, 16)
                            && (0xDC00..=0xDFFF).contains(&unit2)
                        {
                            let cp = 0x10000
                                + (((unit1 as u32) - 0xD800) << 10)
                                + ((unit2 as u32) - 0xDC00);
                            if let Some(ch) = char::from_u32(cp) {
                                out.push(ch);
                                decoded_count += 1;
                                i += 12;
                                continue;
                            }
                        }
                    } else if let Some(ch) = char::from_u32(unit1 as u32) {
                        out.push(ch);
                        decoded_count += 1;
                        i += 6;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    if decoded_count == 0 || out == input || !is_readable_decoded_text(&out) {
        return None;
    }
    Some(out)
}

fn try_decode_base64(input: &str) -> Option<String> {
    use base64::Engine as _;
    let len = input.len();
    if !(8..=4096).contains(&len) || input.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    // Reject obvious URLs, paths, hex strings, or plain words/identifiers without padding/structure.
    if input.contains("://") || input.contains('\\') || input.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let has_padding = input.ends_with('=');
    let is_standard = input
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    let is_urlsafe = !is_standard
        && input
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'='));
    if !is_standard && !is_urlsafe {
        return None;
    }
    let has_upper = input.bytes().any(|b| b.is_ascii_uppercase());
    let has_lower = input.bytes().any(|b| b.is_ascii_lowercase());
    let has_digit_or_sym = input
        .bytes()
        .any(|b| b.is_ascii_digit() || matches!(b, b'+' | b'/' | b'-' | b'_'));
    // Without '=' padding, require strong Base64 entropy (length % 4 == 0, >= 12 chars, mixed classes).
    if !has_padding {
        let mixed_classes = has_upper && has_lower && has_digit_or_sym;
        if len < 12 || !len.is_multiple_of(4) || !mixed_classes {
            return None;
        }
    }
    let bytes = if is_standard {
        base64::engine::general_purpose::STANDARD
            .decode(input)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(input))
            .ok()?
    } else {
        base64::engine::general_purpose::URL_SAFE
            .decode(input)
            .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(input))
            .ok()?
    };
    if bytes.len() < 3 {
        return None;
    }
    let decoded = String::from_utf8(bytes).ok()?;
    if decoded == input || !is_readable_decoded_text(&decoded) {
        return None;
    }
    // Without '=' padding, also require decoded text to look meaningfully structured (space, CJK, or punctuation)
    // so arbitrary CamelCase identifiers like "MyService1234" never falsely decode to gibberish.
    if !has_padding
        && !decoded.chars().any(|c| {
            c.is_whitespace()
                || ('\u{4E00}'..='\u{9FFF}').contains(&c)
                || matches!(c, ':' | '/' | '{' | '[' | '=' | '@' | '.' | ',' | '!' | '?')
        })
    {
        return None;
    }
    Some(decoded)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn strip_scheme_and_query(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let without_scheme = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme)
        .trim_end_matches('/')
        .to_owned()
}

// ---------------------------------------------------------------------------
// 1. Cloud-drive share link + passcode extractor (8 providers from EVER智识)
// ---------------------------------------------------------------------------

struct CloudRule {
    provider: &'static str,
    host_markers: &'static [&'static str],
    auto_append_pwd: bool,
}

const CLOUD_RULES: &[CloudRule] = &[
    CloudRule {
        provider: "百度网盘",
        host_markers: &["pan.baidu.com/", "eyun.baidu.com/", "yun.baidu.com/"],
        auto_append_pwd: true,
    },
    CloudRule {
        provider: "阿里云盘",
        host_markers: &["aliyundrive.com/s/", "alipan.com/s/", "alywp.net/"],
        auto_append_pwd: false,
    },
    CloudRule {
        provider: "夸克网盘",
        host_markers: &["pan.quark.cn/s/"],
        auto_append_pwd: false,
    },
    CloudRule {
        provider: "蓝奏云",
        host_markers: &[".lanzou", ".lanzn.com/"],
        auto_append_pwd: false,
    },
    CloudRule {
        provider: "微云",
        host_markers: &["share.weiyun.com/"],
        auto_append_pwd: false,
    },
    CloudRule {
        provider: "天翼云盘",
        host_markers: &["cloud.189.cn/"],
        auto_append_pwd: false,
    },
    CloudRule {
        provider: "移动云盘",
        host_markers: &["caiyun.139.com/"],
        auto_append_pwd: false,
    },
    CloudRule {
        provider: "迅雷云盘",
        host_markers: &["pan.xunlei.com/s/"],
        auto_append_pwd: false,
    },
];

fn detect_cloud_drive(text: &str) -> Option<SmartTarget> {
    // Strip zero-width spaces and scan ASCII URL-like runs.
    let cleaned = text.replace('\u{200B}', "");
    for token in split_ascii_url_candidates(&cleaned) {
        let lower = token.to_ascii_lowercase();
        for rule in CLOUD_RULES {
            if !rule.host_markers.iter().any(|m| lower.contains(m)) {
                continue;
            }
            if rule.provider == "蓝奏云" && !lower.contains(".com/") {
                continue;
            }
            let mut url = if lower.starts_with("http://") || lower.starts_with("https://") {
                token.to_owned()
            } else {
                format!("https://{token}")
            };
            if rule.provider == "蓝奏云" {
                url = url.replace("lanzous.com", "lanzoui.com");
            }
            let passcode = extract_cloud_passcode(&cleaned);
            if rule.auto_append_pwd
                && let Some(ref code) = passcode
                && !url.to_ascii_lowercase().contains("pwd=")
            {
                let sep = if url.contains('?') { '&' } else { '?' };
                url.push(sep);
                url.push_str("pwd=");
                url.push_str(code);
            }
            let label = if passcode.is_some() {
                format!("打开{}（含码）", rule.provider)
            } else {
                format!("打开{}", rule.provider)
            };
            return Some(SmartTarget {
                kind: SmartTargetKind::CloudDrive {
                    provider: rule.provider,
                    url: url.clone(),
                    passcode,
                    auto_append_pwd: rule.auto_append_pwd,
                },
                action_label: label,
                display: url.clone(),
                copy_value: url,
            });
        }
    }
    None
}

fn split_ascii_url_candidates(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && !is_url_char(bytes[i]) {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && is_url_char(bytes[i]) {
            i += 1;
        }
        if i > start {
            let candidate = text[start..i]
                .trim_matches(|c| matches!(c, '.' | ',' | ';' | ')' | ']' | '>' | '"' | '\''));
            if candidate.contains('.') && candidate.contains('/') {
                out.push(candidate);
            }
        }
    }
    out
}

fn is_url_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b':' | b'/' | b'.' | b'-' | b'_' | b'~' | b'?' | b'&' | b'=' | b'%' | b'#' | b'+'
        )
}

fn extract_cloud_passcode(text: &str) -> Option<String> {
    const MARKERS: &[&str] = &[
        "提取码",
        "提取碼",
        "访问码",
        "訪問碼",
        "密码",
        "密碼",
        "解压码",
        "password",
        "pwd",
        "key",
        "码",
        "碼",
    ];
    let lower = text.to_ascii_lowercase();
    for marker in MARKERS {
        let mut search_from = 0;
        while let Some(offset) = lower[search_from..].find(marker) {
            let after_start = search_from + offset + marker.len();
            let rest = &text[after_start..];
            // Skip optional colon/equals/whitespace separators.
            let stripped = rest.trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, ':' | '：' | '=' | '[' | '【' | '(' | '（')
            });
            let code: String = stripped
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            if (3..=8).contains(&code.len())
                && !code.eq_ignore_ascii_case("http")
                && !code.eq_ignore_ascii_case("https")
            {
                return Some(code);
            }
            search_from = after_start;
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 2. Download URIs & 3. file:/// decoding
// ---------------------------------------------------------------------------

fn extract_download_uris(text: &str) -> Vec<(&'static str, String)> {
    const SCHEMES: &[(&str, &str)] = &[
        ("magnet:", "magnet"),
        ("ed2k://", "ed2k"),
        ("ftp://", "ftp"),
        ("thunder://", "thunder"),
    ];
    let mut results = Vec::new();
    for token in text.split_whitespace() {
        let cleaned =
            token.trim_matches(|c| matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | ',' | ';'));
        let lower = cleaned.to_ascii_lowercase();
        for (prefix, scheme) in SCHEMES {
            if lower.starts_with(prefix) && cleaned.len() > prefix.len() + 3 {
                results.push((*scheme, cleaned.to_owned()));
                break;
            }
        }
    }
    results
}

fn decode_file_uri(text: &str) -> Option<String> {
    let cleaned = text
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '<' | '>'));
    let rest = cleaned
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("file://"))
        .map(|_| &cleaned[7..])?;
    let raw_path = if let Some(after_slash) = rest.strip_prefix('/') {
        // file:///C:/... -> C:/...
        if after_slash.len() >= 2 && after_slash.as_bytes()[1] == b':' {
            after_slash.to_owned()
        } else {
            return None;
        }
    } else if !rest.is_empty() {
        // file://server/share/... -> \\server\share\...
        format!("\\\\{rest}")
    } else {
        return None;
    };
    let decoded = percent_decode_utf8(&raw_path)?;
    Some(decoded.replace('/', "\\"))
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 5..9. Bilibili, DOI, Registry, IPv4, Email
// ---------------------------------------------------------------------------

fn parse_bilibili_id(text: &str) -> Option<String> {
    if !text.is_ascii() {
        return None;
    }
    if let Some(rest) = text.strip_prefix("BV")
        && (9..=12).contains(&rest.len())
        && rest.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Some(text.to_owned());
    }
    if text.len() >= 4
        && text[..2].eq_ignore_ascii_case("av")
        && (2..=12).contains(&(text.len() - 2))
        && text[2..].bytes().all(|b| b.is_ascii_digit())
    {
        return Some(format!("av{}", &text[2..]));
    }
    None
}

fn parse_doi(text: &str) -> Option<String> {
    let rest = text.strip_prefix("10.")?;
    let (registrant, suffix) = rest.split_once('/')?;
    if !(3..=6).contains(&registrant.len())
        || !registrant.bytes().all(|b| b.is_ascii_digit())
        || suffix.is_empty()
        || suffix.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(text.to_owned())
}

fn parse_registry_path(text: &str) -> Option<String> {
    let stripped = text
        .strip_prefix("计算机\\")
        .or_else(|| text.strip_prefix("Computer\\"))
        .or_else(|| text.strip_prefix("COMPUTER\\"))
        .unwrap_or(text);
    let (hive, rest) = stripped.split_once('\\')?;
    if rest.trim().is_empty() {
        return None;
    }
    let valid_hive = matches!(
        hive.to_ascii_uppercase().as_str(),
        "HKCR"
            | "HKCU"
            | "HKLM"
            | "HKU"
            | "HKCC"
            | "HKEY_CLASSES_ROOT"
            | "HKEY_CURRENT_USER"
            | "HKEY_LOCAL_MACHINE"
            | "HKEY_USERS"
            | "HKEY_CURRENT_CONFIG"
    );
    valid_hive.then(|| text.to_owned())
}

fn parse_ipv4_url(text: &str) -> Option<String> {
    let (host, port) = match text.split_once(':') {
        Some((h, p)) => {
            let parsed_port: u16 = p.parse().ok()?;
            if parsed_port == 0 {
                return None;
            }
            (h, Some(parsed_port))
        }
        None => (text, None),
    };
    let octets: Vec<&str> = host.split('.').collect();
    if octets.len() != 4 {
        return None;
    }
    for octet in octets {
        if octet.is_empty() || (octet.len() > 1 && octet.starts_with('0')) {
            return None;
        }
        let _: u8 = octet.parse().ok()?;
    }
    Some(match port {
        Some(p) => format!("http://{host}:{p}"),
        None => format!("http://{host}"),
    })
}

fn parse_email(text: &str) -> Option<String> {
    if text.len() > 254 || text.chars().any(char::is_whitespace) {
        return None;
    }
    let (local, domain) = text.split_once('@')?;
    if local.is_empty() || domain.is_empty() || domain.contains('@') || !domain.contains('.') {
        return None;
    }
    let local_ok = local
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'));
    let labels: Vec<&str> = domain.split('.').collect();
    let domain_ok = labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && labels
            .last()
            .is_some_and(|tld| tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic()));
    (local_ok && domain_ok).then(|| text.to_owned())
}

// ---------------------------------------------------------------------------
// 10. Safe recursive-descent arithmetic evaluator
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum MathToken {
    Num(f64),
    Plus,
    Minus,
    Mul,
    Div,
    LParen,
    RParen,
}

pub(crate) fn evaluate_arithmetic(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.len() > 200 {
        return None;
    }
    let normalized = trimmed
        .replace('（', "(")
        .replace('）', ")")
        .replace(['×', '✕'], "*")
        .replace('÷', "/");
    let body = normalized
        .trim_end()
        .strip_suffix('=')
        .unwrap_or(&normalized)
        .trim();
    if body.is_empty() {
        return None;
    }

    let mut tokens = Vec::new();
    let mut binary_ops = 0usize;
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b.is_ascii_digit() || b == b'.' {
            let start = i;
            let mut dots = 0usize;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                if bytes[i] == b'.' {
                    dots += 1;
                    if dots > 1 {
                        return None;
                    }
                }
                i += 1;
            }
            let num: f64 = body[start..i].parse().ok()?;
            if !num.is_finite() {
                return None;
            }
            tokens.push(MathToken::Num(num));
            continue;
        }
        let tok = match b {
            b'+' => MathToken::Plus,
            b'-' => MathToken::Minus,
            b'*' => MathToken::Mul,
            b'/' => MathToken::Div,
            b'(' => MathToken::LParen,
            b')' => MathToken::RParen,
            _ => return None,
        };
        // Count genuine binary operators (exclude leading unary +/-).
        let prev_is_value = matches!(tokens.last(), Some(MathToken::Num(_) | MathToken::RParen));
        if prev_is_value
            && matches!(
                tok,
                MathToken::Plus | MathToken::Minus | MathToken::Mul | MathToken::Div
            )
        {
            binary_ops += 1;
        }
        tokens.push(tok);
        i += 1;
    }

    if binary_ops == 0 {
        return None;
    }

    struct Parser<'a> {
        tokens: &'a [MathToken],
        pos: usize,
        depth: usize,
    }
    impl<'a> Parser<'a> {
        fn parse_expr(&mut self) -> Option<f64> {
            let mut lhs = self.parse_term()?;
            while let Some(op @ (MathToken::Plus | MathToken::Minus)) =
                self.tokens.get(self.pos).copied()
            {
                self.pos += 1;
                let rhs = self.parse_term()?;
                lhs = if op == MathToken::Plus {
                    lhs + rhs
                } else {
                    lhs - rhs
                };
                if !lhs.is_finite() {
                    return None;
                }
            }
            Some(lhs)
        }
        fn parse_term(&mut self) -> Option<f64> {
            let mut lhs = self.parse_unary()?;
            while let Some(op @ (MathToken::Mul | MathToken::Div)) =
                self.tokens.get(self.pos).copied()
            {
                self.pos += 1;
                let rhs = self.parse_unary()?;
                lhs = if op == MathToken::Mul {
                    lhs * rhs
                } else {
                    if rhs.abs() < 1e-15 {
                        return None;
                    }
                    lhs / rhs
                };
                if !lhs.is_finite() {
                    return None;
                }
            }
            Some(lhs)
        }
        fn parse_unary(&mut self) -> Option<f64> {
            match self.tokens.get(self.pos).copied()? {
                MathToken::Plus => {
                    self.pos += 1;
                    self.parse_unary()
                }
                MathToken::Minus => {
                    self.pos += 1;
                    Some(-self.parse_unary()?)
                }
                _ => self.parse_primary(),
            }
        }
        fn parse_primary(&mut self) -> Option<f64> {
            match self.tokens.get(self.pos).copied()? {
                MathToken::Num(v) => {
                    self.pos += 1;
                    Some(v)
                }
                MathToken::LParen => {
                    self.depth += 1;
                    if self.depth > MAX_ARITHMETIC_DEPTH {
                        return None;
                    }
                    self.pos += 1;
                    let val = self.parse_expr()?;
                    if self.tokens.get(self.pos) != Some(&MathToken::RParen) {
                        return None;
                    }
                    self.pos += 1;
                    self.depth -= 1;
                    Some(val)
                }
                _ => None,
            }
        }
    }

    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        depth: 0,
    };
    let value = parser.parse_expr()?;
    if parser.pos != tokens.len() || !value.is_finite() || value.abs() > 1e15 {
        return None;
    }
    Some(format_clean_number(value))
}

fn format_clean_number(value: f64) -> String {
    let rounded = (value * 1_000_000.0).round() / 1_000_000.0;
    let normalized = if rounded.abs() < 1e-12 { 0.0 } else { rounded };
    let text = format!("{normalized:.6}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

// ---------------------------------------------------------------------------
// 11..13. Currency, Color, Timestamp
// ---------------------------------------------------------------------------

fn evaluate_currency(text: &str, ctx: &CurrencyContext) -> Option<InlineResult> {
    let rates = ctx.rates.as_ref()?;
    let amounts = currency::parse_amounts_with_yen(text, rates.catalog(), ctx.yen_symbol_currency)?;
    let amount = amounts.first()?;
    if amount.currency.eq_ignore_ascii_case(&ctx.target_currency) {
        return None;
    }
    let converted = rates.convert(amount, &ctx.target_currency)?;
    let symbol = match ctx.target_currency.as_str() {
        "CNY" => "¥",
        "USD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        "JPY" => "JP¥",
        _ => "",
    };
    let formatted = if symbol.is_empty() {
        format!("{converted:.2} {}", ctx.target_currency)
    } else {
        format!("{symbol}{converted:.2}")
    };
    let copy_value = format!("{converted:.2} {}", ctx.target_currency);
    Some(InlineResult {
        kind: InlineResultKind::Currency {
            formatted: formatted.clone(),
        },
        pill_label: format!("≈ {formatted}"),
        copy_value,
    })
}

fn parse_color(text: &str) -> Option<InlineResult> {
    if let Some(hex) = text.strip_prefix('#') {
        let bytes = hex.as_bytes();
        let (r, g, b, a) = match bytes.len() {
            3 => {
                let r = hex_nibble(bytes[0])?;
                let g = hex_nibble(bytes[1])?;
                let b = hex_nibble(bytes[2])?;
                (r * 17, g * 17, b * 17, 255)
            }
            6 => (
                (hex_nibble(bytes[0])? << 4) | hex_nibble(bytes[1])?,
                (hex_nibble(bytes[2])? << 4) | hex_nibble(bytes[3])?,
                (hex_nibble(bytes[4])? << 4) | hex_nibble(bytes[5])?,
                255,
            ),
            8 => (
                (hex_nibble(bytes[0])? << 4) | hex_nibble(bytes[1])?,
                (hex_nibble(bytes[2])? << 4) | hex_nibble(bytes[3])?,
                (hex_nibble(bytes[4])? << 4) | hex_nibble(bytes[5])?,
                (hex_nibble(bytes[6])? << 4) | hex_nibble(bytes[7])?,
            ),
            _ => return None,
        };
        let alt = if a == 255 {
            format!("rgb({r}, {g}, {b})")
        } else {
            format!("rgba({r}, {g}, {b}, {:.2})", a as f32 / 255.0)
        };
        return Some(InlineResult {
            kind: InlineResultKind::Color {
                rgba: [r, g, b, a],
                alternate: alt.clone(),
            },
            pill_label: alt.clone(),
            copy_value: alt.clone(),
        });
    }

    let lower = text.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() == 3 {
            let r: u8 = parts[0].parse().ok()?;
            let g: u8 = parts[1].parse().ok()?;
            let b: u8 = parts[2].parse().ok()?;
            let hex = format!("#{r:02X}{g:02X}{b:02X}");
            return Some(InlineResult {
                kind: InlineResultKind::Color {
                    rgba: [r, g, b, 255],
                    alternate: hex.clone(),
                },
                pill_label: hex.clone(),
                copy_value: hex.clone(),
            });
        }
    }
    None
}

fn parse_unix_timestamp(text: &str) -> Option<InlineResult> {
    if !matches!(text.len(), 10 | 13) || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let raw: i64 = text.parse().ok()?;
    let (secs, nanos) = if text.len() == 10 {
        // Require >= 2001-09-09 (1_000_000_000) to avoid matching arbitrary 10-digit IDs/QQ numbers.
        if !(1_000_000_000..=4_102_444_800).contains(&raw) {
            return None;
        }
        (raw, 0u32)
    } else {
        if !(1_000_000_000_000..=4_102_444_800_000).contains(&raw) {
            return None;
        }
        (raw / 1000, ((raw % 1000) * 1_000_000) as u32)
    };
    let dt = Local.timestamp_opt(secs, nanos).single()?;
    let formatted = dt.format("%Y-%m-%d %H:%M:%S").to_string();
    Some(InlineResult {
        kind: InlineResultKind::Timestamp {
            formatted_local: formatted.clone(),
        },
        pill_label: formatted.clone(),
        copy_value: formatted.clone(),
    })
}

// ---------------------------------------------------------------------------
// Opt-in 14..16. Courier, QQ, Safe system command whitelist
// ---------------------------------------------------------------------------

fn is_courier_number(text: &str) -> bool {
    if !(10..=20).contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    const PREFIXES: &[&str] = &["SF", "YT", "YD", "ZT", "ST", "JT", "JD", "DP", "EMS", "YZ"];
    let upper = text.to_ascii_uppercase();
    if let Some(prefix) = PREFIXES.iter().find(|p| upper.starts_with(**p))
        && text[prefix.len()..].bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    // International UPU S10 format: 2 letters + 9 digits + 2 letters (e.g. EA123456789CN)
    text.len() == 13
        && text.as_bytes()[0..2].iter().all(u8::is_ascii_alphabetic)
        && text.as_bytes()[2..11].iter().all(u8::is_ascii_digit)
        && text.as_bytes()[11..13].iter().all(u8::is_ascii_alphabetic)
}

fn is_qq_number(text: &str) -> bool {
    if !(5..=11).contains(&text.len())
        || !text.bytes().all(|b| b.is_ascii_digit())
        || text.starts_with('0')
    {
        return false;
    }
    // Explicitly exclude 11-digit PRC mobile phone numbers (`1[3-9]\d{9}`).
    if text.len() == 11 && text.starts_with('1') && matches!(text.as_bytes()[1], b'3'..=b'9') {
        return false;
    }
    true
}

fn parse_whitelisted_command(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    const ALLOWED_EXACT: &[&str] = &[
        "calc",
        "notepad",
        "mspaint",
        "taskmgr",
        "control",
        "wt",
        "cmd",
        "powershell",
    ];
    if ALLOWED_EXACT.contains(&lower.as_str()) {
        return Some(lower);
    }
    if let Some(rest) = lower.strip_prefix("ms-settings:")
        && !rest.is_empty()
        && rest.len() <= 64
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Some(lower);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn no_fs_probe(_: &str) -> Option<DetectedLinkKind> {
        None
    }

    #[test]
    fn cloud_drive_extracts_baidu_and_aliyun_passcode_and_supersedes_plain_url() {
        let toggles = SmartRecognitionToggles::default();
        let baidu = analyze_text_with_path_probe(
            "链接：https://pan.baidu.com/s/1abcDEF234 提取码：8k9p 复制这段内容",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert_eq!(baidu.targets.len(), 1);
        match &baidu.targets[0].kind {
            SmartTargetKind::CloudDrive {
                provider,
                url,
                passcode,
                auto_append_pwd,
            } => {
                assert_eq!(*provider, "百度网盘");
                assert_eq!(passcode.as_deref(), Some("8k9p"));
                assert!(*auto_append_pwd);
                assert_eq!(url, "https://pan.baidu.com/s/1abcDEF234?pwd=8k9p");
            }
            other => panic!("expected CloudDrive, got {other:?}"),
        }

        let quark = analyze_text_with_path_probe(
            "https://pan.quark.cn/s/abcdef1234 密码: 9x8y",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert_eq!(quark.targets.len(), 1);
        match &quark.targets[0].kind {
            SmartTargetKind::CloudDrive {
                provider,
                passcode,
                auto_append_pwd,
                ..
            } => {
                assert_eq!(*provider, "夸克网盘");
                assert_eq!(passcode.as_deref(), Some("9x8y"));
                assert!(!*auto_append_pwd);
            }
            other => panic!("expected CloudDrive, got {other:?}"),
        }
    }

    #[test]
    fn doi_precedes_arithmetic_and_arithmetic_evaluates_safely() {
        let toggles = SmartRecognitionToggles::default();
        let doi = analyze_text_with_path_probe(
            "10.1109/2018.2810199",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(matches!(
            doi.targets.first().map(|t| &t.kind),
            Some(SmartTargetKind::Doi { .. })
        ));
        assert!(doi.inline_results.is_empty());

        let math = analyze_text_with_path_probe(
            "32-68×（50÷5-3）+5=",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert_eq!(math.inline_results.len(), 1);
        assert_eq!(math.inline_results[0].copy_value, "-439");
        assert_eq!(math.inline_results[0].pill_label, "= -439");

        // Plain number without binary operator does not evaluate.
        assert!(evaluate_arithmetic("12345").is_none());
        // Division by zero rejected cleanly.
        assert!(evaluate_arithmetic("10 / (5 - 5)").is_none());
    }

    #[test]
    fn file_uri_decodes_chinese_and_local_paths_distinguish_file_vs_dir() {
        let toggles = SmartRecognitionToggles::default();
        let res = analyze_text_with_path_probe(
            "file:///C:/Users/%E6%B5%8B%E8%AF%95/doc.txt",
            &toggles,
            &CurrencyContext::default(),
            |p| (p == r"C:\Users\测试\doc.txt").then_some(DetectedLinkKind::LocalFile),
        );
        assert!(matches!(
            res.targets.first().map(|t| &t.kind),
            Some(SmartTargetKind::LocalFile { path }) if path == r"C:\Users\测试\doc.txt"
        ));
    }

    #[test]
    fn bilibili_registry_ipv4_email_download_uri_color_timestamp_and_currency() {
        let toggles = SmartRecognitionToggles::default();

        let bv = analyze_text_with_path_probe(
            "BV1Et41137T6",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(matches!(
            bv.targets.first().map(|t| &t.kind),
            Some(SmartTargetKind::BilibiliVideo { .. })
        ));

        let reg = analyze_text_with_path_probe(
            r"HKCU\Software\Microsoft",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(matches!(
            reg.targets.first().map(|t| &t.kind),
            Some(SmartTargetKind::RegistryPath { .. })
        ));

        let ip = analyze_text_with_path_probe(
            "192.168.1.1:8080",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(
            matches!(ip.targets.first().map(|t| &t.kind), Some(SmartTargetKind::IpAddress { url }) if url == "http://192.168.1.1:8080")
        );

        let mail = analyze_text_with_path_probe(
            "dev@example.com",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(matches!(
            mail.targets.first().map(|t| &t.kind),
            Some(SmartTargetKind::Email { .. })
        ));

        let mag = analyze_text_with_path_probe(
            "magnet:?xt=urn:btih:abcdef1234567890",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert_eq!(mag.download_urls.len(), 1);

        let color = analyze_text_with_path_probe(
            "#3B82F6",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(matches!(
            color.inline_results.first().map(|r| &r.kind),
            Some(InlineResultKind::Color { rgba: [0x3B, 0x82, 0xF6, 255], alternate }) if alternate == "rgb(59, 130, 246)"
        ));

        let ts = analyze_text_with_path_probe(
            "1734931200",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(matches!(
            ts.inline_results.first().map(|r| &r.kind),
            Some(InlineResultKind::Timestamp { .. })
        ));

        let mut rates_map = BTreeMap::new();
        rates_map.insert("CNY".into(), 1.0);
        rates_map.insert("USD".into(), 0.14);
        let ctx = CurrencyContext {
            rates: Some(RateSnapshot {
                version: 1,
                provider: "test".into(),
                date: "2026-12-23".into(),
                fetched_at: 1_700_000_000_000,
                rates: rates_map,
                names: BTreeMap::new(),
            }),
            target_currency: "CNY".into(),
            yen_symbol_currency: YenSymbolCurrency::Cny,
        };
        let cur = analyze_text_with_path_probe("$14", &toggles, &ctx, no_fs_probe);
        assert!(matches!(
            cur.inline_results.first().map(|r| &r.kind),
            Some(InlineResultKind::Currency { formatted }) if formatted == "¥100.00"
        ));
    }

    #[test]
    fn opt_in_qq_excludes_mobile_and_safe_commands_reject_arbitrary_exec() {
        let mut toggles = SmartRecognitionToggles {
            qq_number: true,
            courier: true,
            safe_commands: true,
            ..Default::default()
        };
        let mobile = analyze_text_with_path_probe(
            "13812345678",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(mobile.targets.is_empty());

        let qq = analyze_text_with_path_probe(
            "794781196",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(matches!(
            qq.targets.first().map(|t| &t.kind),
            Some(SmartTargetKind::QqNumber { .. })
        ));

        let sf = analyze_text_with_path_probe(
            "SF1234567890123",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(matches!(
            sf.targets.first().map(|t| &t.kind),
            Some(SmartTargetKind::Courier { .. })
        ));

        let calc = analyze_text_with_path_probe(
            "calc",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(
            matches!(calc.targets.first().map(|t| &t.kind), Some(SmartTargetKind::SafeCommand { command }) if command == "calc")
        );

        let settings = analyze_text_with_path_probe(
            "ms-settings:display",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(matches!(
            settings.targets.first().map(|t| &t.kind),
            Some(SmartTargetKind::SafeCommand { .. })
        ));

        // Arbitrary shell command must NEVER be recognized.
        let unsafe_cmd = analyze_text_with_path_probe(
            "rm -rf /",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(unsafe_cmd.targets.is_empty());

        toggles.safe_commands = false;
        let disabled_calc = analyze_text_with_path_probe(
            "calc",
            &toggles,
            &CurrencyContext::default(),
            no_fs_probe,
        );
        assert!(disabled_calc.targets.is_empty());
    }

    #[test]
    fn offline_encoding_decoders_and_markdown_file_detection() {
        let toggles = SmartRecognitionToggles::default();
        let currency = CurrencyContext::default();

        // URL percent decoding
        let url_dec = analyze_text_with_path_probe(
            "%E4%BD%A0%E5%A5%BD%E4%B8%96%E7%95%8C",
            &toggles,
            &currency,
            no_fs_probe,
        );
        assert!(url_dec.inline_results.iter().any(|r| {
            matches!(&r.kind, InlineResultKind::Decoded { encoding: "URL", decoded } if decoded == "你好世界")
        }));

        // Unicode escapes (including surrogate pair emoji)
        let uni_dec = analyze_text_with_path_probe(
            r"\u4f60\u597d\uD83D\uDE00",
            &toggles,
            &currency,
            no_fs_probe,
        );
        assert!(uni_dec.inline_results.iter().any(|r| {
            matches!(&r.kind, InlineResultKind::Decoded { encoding: "Unicode", decoded } if decoded == "你好😀")
        }));

        // Base64 padded & unpadded readable UTF-8
        let b64_dec =
            analyze_text_with_path_probe("SGVsbG8gTnhUb29scyE=", &toggles, &currency, no_fs_probe);
        assert!(b64_dec.inline_results.iter().any(|r| {
            matches!(&r.kind, InlineResultKind::Decoded { encoding: "Base64", decoded } if decoded == "Hello NxTools!")
        }));

        // False-positive guard: ordinary CamelCase word / hex must NOT decode as Base64
        let plain_word =
            analyze_text_with_path_probe("SelectionDotSettings", &toggles, &currency, no_fs_probe);
        assert!(
            plain_word
                .inline_results
                .iter()
                .all(|r| !matches!(r.kind, InlineResultKind::Decoded { .. }))
        );

        // Local .md file populates markdown_paths alongside LocalFile target
        let md_res = analyze_text_with_path_probe(r"D:\Docs\README.md", &toggles, &currency, |p| {
            p.ends_with(".md").then_some(DetectedLinkKind::LocalFile)
        });
        assert_eq!(md_res.markdown_paths, vec![r"D:\Docs\README.md"]);
        assert!(matches!(
            md_res.targets.first().map(|t| &t.kind),
            Some(SmartTargetKind::LocalFile { path }) if path == r"D:\Docs\README.md"
        ));
    }
}
