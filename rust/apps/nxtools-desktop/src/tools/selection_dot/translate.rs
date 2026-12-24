//! Free zero-API-key multi-engine translator for Selection Dot (`滑动小点`).
//! Uses NxTools' configured `NetworkOperationSnapshot` so user proxy rules apply.
//! Provider failover order in `Auto` mode: Microsoft Edge -> Google `clients5` -> MyMemory.

use std::time::Duration;

use nxtools_core::{
    SelectionDotTranslateEngine, SelectionDotTranslateTarget, selection_dot_percent_encode_query,
};
use serde_json::Value;
use uuid::Uuid;

const MAX_INPUT_CHARS: usize = 3500;
const MAX_REPLY_BYTES: usize = 64 * 1024;
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(7);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(16);
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranslationOutcome {
    pub translated_text: String,
    pub provider_label: &'static str,
    pub direction_badge: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResolvedLanguages {
    mymemory_from: &'static str,
    edge_to: &'static str,
    google_to: &'static str,
    mymemory_to: &'static str,
    target_label: &'static str,
}

pub(crate) fn is_predominantly_chinese(text: &str) -> bool {
    let mut cjk = 0usize;
    let mut latin = 0usize;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{3400}'..='\u{4DBF}').contains(&ch)
            || ('\u{F900}'..='\u{FAFF}').contains(&ch)
        {
            cjk += 1;
        } else if ch.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    cjk > 0 && cjk * 4 >= latin
}

fn resolve_languages(text: &str, target: SelectionDotTranslateTarget) -> ResolvedLanguages {
    match target {
        SelectionDotTranslateTarget::AutoZhEn => {
            if is_predominantly_chinese(text) {
                ResolvedLanguages {
                    mymemory_from: "zh-CN",
                    edge_to: "en",
                    google_to: "en",
                    mymemory_to: "en",
                    target_label: "EN",
                }
            } else {
                ResolvedLanguages {
                    mymemory_from: "en",
                    edge_to: "zh-Hans",
                    google_to: "zh-CN",
                    mymemory_to: "zh-CN",
                    target_label: "中文",
                }
            }
        }
        SelectionDotTranslateTarget::ZhHans => ResolvedLanguages {
            mymemory_from: "en",
            edge_to: "zh-Hans",
            google_to: "zh-CN",
            mymemory_to: "zh-CN",
            target_label: "中文",
        },
        SelectionDotTranslateTarget::En => ResolvedLanguages {
            mymemory_from: "zh-CN",
            edge_to: "en",
            google_to: "en",
            mymemory_to: "en",
            target_label: "EN",
        },
        SelectionDotTranslateTarget::Ja => ResolvedLanguages {
            mymemory_from: if is_predominantly_chinese(text) {
                "zh-CN"
            } else {
                "en"
            },
            edge_to: "ja",
            google_to: "ja",
            mymemory_to: "ja",
            target_label: "日本語",
        },
        SelectionDotTranslateTarget::Ko => ResolvedLanguages {
            mymemory_from: if is_predominantly_chinese(text) {
                "zh-CN"
            } else {
                "en"
            },
            edge_to: "ko",
            google_to: "ko",
            mymemory_to: "ko",
            target_label: "한국어",
        },
    }
}

pub(crate) fn build_web_translate_url(text: &str, target: SelectionDotTranslateTarget) -> String {
    let trimmed = truncate_chars(text.trim(), 1200);
    let langs = resolve_languages(&trimmed, target);
    let encoded = selection_dot_percent_encode_query(&trimmed);
    format!(
        "https://www.bing.com/translator?from=auto&to={}&text={encoded}",
        langs.edge_to
    )
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    text.chars().take(max_chars).collect()
}

pub(crate) fn translate_text_blocking(
    raw_text: &str,
    engine: SelectionDotTranslateEngine,
    target: SelectionDotTranslateTarget,
    route: nxtools_network::NetworkOperationSnapshot,
    correlation_id: Uuid,
) -> Result<TranslationOutcome, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "无法启动翻译网络运行时".to_owned())?;
    runtime.block_on(translate_text(
        raw_text,
        engine,
        target,
        route,
        correlation_id,
    ))
}

pub(crate) async fn translate_text(
    raw_text: &str,
    engine: SelectionDotTranslateEngine,
    target: SelectionDotTranslateTarget,
    route: nxtools_network::NetworkOperationSnapshot,
    correlation_id: Uuid,
) -> Result<TranslationOutcome, String> {
    let text = truncate_chars(raw_text.trim(), MAX_INPUT_CHARS);
    if text.is_empty() {
        return Err("选中文本为空".into());
    }
    let langs = resolve_languages(&text, target);
    let client = route
        .build_client(
            reqwest::Client::builder()
                .timeout(PROVIDER_TIMEOUT)
                .connect_timeout(Duration::from_secs(4))
                .user_agent(USER_AGENT),
        )
        .map_err(|_| "无法创建网络请求客户端".to_owned())?;

    let providers: &[SelectionDotTranslateEngine] = match engine {
        SelectionDotTranslateEngine::Auto => &[
            SelectionDotTranslateEngine::Edge,
            SelectionDotTranslateEngine::Google,
            SelectionDotTranslateEngine::MyMemory,
        ],
        SelectionDotTranslateEngine::Edge => &[SelectionDotTranslateEngine::Edge],
        SelectionDotTranslateEngine::Google => &[SelectionDotTranslateEngine::Google],
        SelectionDotTranslateEngine::MyMemory => &[SelectionDotTranslateEngine::MyMemory],
    };

    tokio::time::timeout(TOTAL_TIMEOUT, async {
        let mut last_error: &'static str = "unavailable";
        for &provider in providers {
            let started = std::time::Instant::now();
            let attempt = tokio::time::timeout(
                PROVIDER_TIMEOUT,
                call_provider(&client, provider, &text, langs),
            )
            .await
            .map_err(|_| "timeout")
            .and_then(|res| res);
            tracing::info!(
                event = "tools.selection_dot.translate.provider_completed",
                %correlation_id,
                provider = provider_code(provider),
                target_lang = langs.edge_to,
                success = attempt.is_ok(),
                failure_kind = attempt.as_ref().err().copied().unwrap_or("none"),
                elapsed_ms = started.elapsed().as_millis() as u64,
            );
            match attempt {
                Ok(outcome) => return Ok(outcome),
                Err(code) => last_error = code,
            }
        }
        Err(format!(
            "翻译服务暂时不可用（{last_error}），可点击「网页翻译」打开。"
        ))
    })
    .await
    .unwrap_or_else(|_| Err("翻译请求超时，可点击「网页翻译」打开。".into()))
}

const fn provider_code(provider: SelectionDotTranslateEngine) -> &'static str {
    match provider {
        SelectionDotTranslateEngine::Auto => "auto",
        SelectionDotTranslateEngine::Edge => "edge",
        SelectionDotTranslateEngine::Google => "google",
        SelectionDotTranslateEngine::MyMemory => "mymemory",
    }
}

async fn call_provider(
    client: &reqwest::Client,
    provider: SelectionDotTranslateEngine,
    text: &str,
    langs: ResolvedLanguages,
) -> Result<TranslationOutcome, &'static str> {
    match provider {
        SelectionDotTranslateEngine::Edge | SelectionDotTranslateEngine::Auto => {
            let url = format!(
                "https://edge.microsoft.com/translate/translatetext?to={}&isEnterpriseClient=false",
                langs.edge_to
            );
            let body = serde_json::to_vec(&[text]).map_err(|_| "encode")?;
            let response = client
                .post(&url)
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/json; charset=utf-8",
                )
                .body(body)
                .send()
                .await
                .map_err(|_| "request")?;
            let bytes = read_bounded_body(response).await?;
            let (translated, detected) = parse_edge_response(&bytes)?;
            Ok(TranslationOutcome {
                translated_text: translated,
                provider_label: "Edge",
                direction_badge: format_direction_badge(detected.as_deref(), langs.target_label),
            })
        }
        SelectionDotTranslateEngine::Google => {
            let encoded = selection_dot_percent_encode_query(text);
            let url = format!(
                "https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl=auto&tl={}&q={encoded}",
                langs.google_to
            );
            let response = client.get(&url).send().await.map_err(|_| "request")?;
            let bytes = read_bounded_body(response).await?;
            let (translated, detected) = parse_google_clients5_response(&bytes)?;
            Ok(TranslationOutcome {
                translated_text: translated,
                provider_label: "Google",
                direction_badge: format_direction_badge(detected.as_deref(), langs.target_label),
            })
        }
        SelectionDotTranslateEngine::MyMemory => {
            let encoded = selection_dot_percent_encode_query(text);
            let url = format!(
                "https://api.mymemory.translated.net/get?q={encoded}&langpair={}%7C{}",
                langs.mymemory_from, langs.mymemory_to
            );
            let response = client.get(&url).send().await.map_err(|_| "request")?;
            let bytes = read_bounded_body(response).await?;
            let translated = parse_mymemory_response(&bytes)?;
            Ok(TranslationOutcome {
                translated_text: translated,
                provider_label: "MyMemory",
                direction_badge: format_direction_badge(
                    Some(langs.mymemory_from),
                    langs.target_label,
                ),
            })
        }
    }
}

async fn read_bounded_body(mut response: reqwest::Response) -> Result<Vec<u8>, &'static str> {
    if !response.status().is_success() {
        return Err("http_status");
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_REPLY_BYTES as u64)
    {
        return Err("reply_budget");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "body")? {
        if bytes.len() + chunk.len() > MAX_REPLY_BYTES {
            return Err("reply_budget");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn format_direction_badge(detected: Option<&str>, target_label: &str) -> String {
    let src = match detected.map(|s| s.to_ascii_lowercase()) {
        Some(code) if code.starts_with("zh") => "中文",
        Some(code) if code.starts_with("en") => "EN",
        Some(code) if code.starts_with("ja") => "日语",
        Some(code) if code.starts_with("ko") => "韩语",
        Some(code) if !code.is_empty() => {
            return format!("{} → {target_label}", code.to_ascii_uppercase());
        }
        _ => "自动",
    };
    format!("{src} → {target_label}")
}

pub(crate) fn parse_edge_response(bytes: &[u8]) -> Result<(String, Option<String>), &'static str> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| "json")?;
    let first = value
        .as_array()
        .and_then(|arr| arr.first())
        .ok_or("shape")?;
    let detected = first
        .get("detectedLanguage")
        .and_then(|d| d.get("language"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let translated = first
        .get("translations")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|t| t.get("text"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("empty")?
        .to_owned();
    Ok((translated, detected))
}

pub(crate) fn parse_google_clients5_response(
    bytes: &[u8],
) -> Result<(String, Option<String>), &'static str> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| "json")?;
    let arr = value.as_array().ok_or("shape")?;
    if let Some(first) = arr.first() {
        // Standard shape: [["translated text", "en"]]
        if let Some(inner) = first.as_array() {
            let text = inner
                .first()
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("empty")?
                .to_owned();
            let detected = inner.get(1).and_then(Value::as_str).map(str::to_owned);
            return Ok((text, detected));
        }
        // Flat shape: ["translated text", "en"]
        if let Some(text) = first.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let detected = arr.get(1).and_then(Value::as_str).map(str::to_owned);
            return Ok((text.to_owned(), detected));
        }
    }
    Err("shape")
}

pub(crate) fn parse_mymemory_response(bytes: &[u8]) -> Result<String, &'static str> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| "json")?;
    if let Some(status) = value.get("responseStatus").and_then(Value::as_i64)
        && status != 200
    {
        return Err("api_status");
    }
    let text = value
        .get("responseData")
        .and_then(|d| d.get("translatedText"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("empty")?;
    let upper = text.to_ascii_uppercase();
    if upper.starts_with("MYMEMORY WARNING") || upper.starts_with("INVALID LANGUAGE") {
        return Err("quota_or_lang");
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_auto_direction_switches_zh_and_en() {
        assert!(is_predominantly_chinese("你好世界"));
        assert!(!is_predominantly_chinese("Hello Rust world"));
        assert_eq!(
            resolve_languages("你好世界", SelectionDotTranslateTarget::AutoZhEn).edge_to,
            "en"
        );
        assert_eq!(
            resolve_languages("Hello world", SelectionDotTranslateTarget::AutoZhEn).edge_to,
            "zh-Hans"
        );
    }

    #[test]
    fn parses_edge_google_and_mymemory_payloads_and_rejects_warnings() {
        let edge_raw = r#"[{"detectedLanguage":{"language":"en","score":0.9},"translations":[{"text":"你好，世界","to":"zh-Hans"}]}]"#.as_bytes();
        let (edge_text, edge_lang) = parse_edge_response(edge_raw).expect("parse edge");
        assert_eq!(edge_text, "你好，世界");
        assert_eq!(edge_lang.as_deref(), Some("en"));

        let google_nested = r#"[["Hello World.\nNice day.","zh-CN"]]"#.as_bytes();
        let (g_text, g_lang) = parse_google_clients5_response(google_nested).expect("parse google");
        assert_eq!(g_text, "Hello World.\nNice day.");
        assert_eq!(g_lang.as_deref(), Some("zh-CN"));

        let mm_ok =
            r#"{"responseStatus":200,"responseData":{"translatedText":"你好世界"}}"#.as_bytes();
        assert_eq!(
            parse_mymemory_response(mm_ok).expect("parse mymemory"),
            "你好世界"
        );

        let mm_warn = r#"{"responseStatus":200,"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS"}}"#.as_bytes();
        assert!(parse_mymemory_response(mm_warn).is_err());

        assert!(
            build_web_translate_url("Hello world", SelectionDotTranslateTarget::AutoZhEn)
                .contains("to=zh-Hans")
        );
    }
}
