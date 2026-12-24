use base64::Engine as _;

use super::*;

pub(super) struct PendingDownloadClipboard {
    command_id: uuid::Uuid,
    window: AnyWindowHandle,
    view: gpui_kit::WeakEntity<NewDownloadView>,
    started_at: Instant,
}

const MAX_LEGACY_SCHEME_BYTES: usize = 16 * 1024;

pub(crate) fn is_legacy_download_scheme(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed
        .get(..10)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("thunder://"))
        || trimmed
            .get(..11)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("flashget://"))
        || trimmed
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("qqdl://"))
}

fn decode_base64_tolerant_utf8(encoded: &str) -> Option<String> {
    let cleaned: String = encoded
        .chars()
        .filter(|ch| !matches!(ch, ' ' | '\t' | '\r' | '\n'))
        .collect();
    if cleaned.is_empty() || cleaned.len() > MAX_LEGACY_SCHEME_BYTES {
        return None;
    }
    let normalized = cleaned.replace('-', "+").replace('_', "/");
    let stripped = normalized.trim_end_matches('=');
    let pad_len = normalized.len() - stripped.len();
    if pad_len > 2 || stripped.contains('=') {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(stripped)
        .ok()?;
    String::from_utf8(bytes).ok()
}

pub(crate) fn decode_legacy_download_scheme(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_LEGACY_SCHEME_BYTES {
        return None;
    }
    let unpacked = if trimmed
        .get(..10)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("thunder://"))
    {
        let decoded = decode_base64_tolerant_utf8(&trimmed[10..])?;
        decoded
            .strip_prefix("AA")
            .and_then(|rest| rest.strip_suffix("ZZ"))?
            .to_owned()
    } else if trimmed
        .get(..11)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("flashget://"))
    {
        let body = trimmed[11..].split('&').next().unwrap_or_default();
        let decoded = decode_base64_tolerant_utf8(body)?;
        decoded
            .strip_prefix("[FLASHGET]")
            .and_then(|rest| rest.strip_suffix("[FLASHGET]"))?
            .to_owned()
    } else if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("qqdl://"))
    {
        decode_base64_tolerant_utf8(&trimmed[7..])?
    } else {
        return None;
    };

    let candidate = unpacked.trim();
    if !valid_download_url(candidate) {
        return None;
    }
    Some(candidate.to_owned())
}

pub(super) fn valid_download_url(value: &str) -> bool {
    !value.chars().any(char::is_whitespace)
        && url::Url::parse(value)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
}

fn trim_candidate_url_punctuation(value: &str) -> &str {
    let trimmed = value.trim().trim_end_matches(|ch: char| {
        matches!(
            ch,
            '<' | '>'
                | '"'
                | '\''
                | '('
                | '`'
                | '。'
                | '，'
                | '；'
                | '！'
                | '？'
                | '、'
                | '【'
                | '】'
                | '《'
                | '》'
                | '「'
                | '」'
                | '』'
                | '『'
                | '（'
                | '）'
                | '“'
                | '”'
                | '‘'
                | '’'
                | ','
                | ';'
                | '.'
                | '!'
                | '?'
        )
    });
    // Remove surrounding prose delimiters, not balanced filename or IPv6 brackets.
    for (open, close) in [('(', ')'), ('[', ']')] {
        if trimmed.ends_with(close)
            && trimmed.matches(close).count() > trimmed.matches(open).count()
        {
            return &trimmed[..trimmed.len() - 1];
        }
    }
    trimmed
}

fn resolve_candidate_download_url(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if valid_download_url(trimmed) {
        return Some(trimmed.to_owned());
    }
    decode_legacy_download_scheme(trimmed)
}

pub(super) const MAX_BATCH_IMPORT_URLS: usize = 500;
pub(super) const MAX_DOWNLOAD_INTAKE_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn single_download_url(text: &str) -> Option<String> {
    if text.len() > MAX_DOWNLOAD_INTAKE_BYTES {
        return None;
    }
    let mut urls = extract_download_urls(text);
    (urls.len() == 1).then(|| urls.remove(0))
}

// Locate schemes after prose labels without rewriting signed URLs or treating an
// embedded redirect query parameter as a separate download.
fn candidate_start(token: &str) -> Option<usize> {
    token.match_indices("://").find_map(|(end, _)| {
        ["http", "https", "thunder", "flashget", "qqdl"]
            .into_iter()
            .find_map(|scheme| {
                let start = end.checked_sub(scheme.len())?;
                token
                    .get(start..end)?
                    .eq_ignore_ascii_case(scheme)
                    .then_some(start)
            })
    })
}

pub(crate) fn extract_download_urls(text: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    for line in text.lines() {
        if is_legacy_download_scheme(line)
            && line.matches("://").count() == 1
            && let Some(url) = decode_legacy_download_scheme(line)
        {
            if seen.insert(url.clone()) {
                urls.push(url);
            }
            continue;
        }
        for token in line.split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\''
                        | '<'
                        | '>'
                        | '，'
                        | '。'
                        | '；'
                        | '！'
                        | '？'
                        | '）'
                        | '】'
                        | '、'
                        | '`'
                )
        }) {
            let Some(start) = candidate_start(token) else {
                continue;
            };
            let mut rest = &token[start..];
            loop {
                let boundary = rest.match_indices([',', ';']).find_map(|(i, _)| {
                    let next = &rest[i + 1..];
                    (is_legacy_download_scheme(next)
                        || next
                            .get(..7)
                            .is_some_and(|s| s.eq_ignore_ascii_case("http://"))
                        || next
                            .get(..8)
                            .is_some_and(|s| s.eq_ignore_ascii_case("https://")))
                    .then_some(i)
                });
                let raw = &rest[..boundary.unwrap_or(rest.len())];
                let candidate = trim_candidate_url_punctuation(raw);
                if let Some(url) = resolve_candidate_download_url(candidate)
                    && seen.insert(url.clone())
                {
                    urls.push(url);
                }
                let Some(i) = boundary else { break };
                rest = &rest[i + 1..];
            }
        }
    }
    urls
}

impl DownloadApplication {
    pub(super) fn request_new_download_clipboard(
        &mut self,
        window: AnyWindowHandle,
        view: gpui_kit::WeakEntity<NewDownloadView>,
        cx: &mut Context<Self>,
    ) {
        if self.new_download_window != Some(window)
            || !view
                .upgrade()
                .is_some_and(|view| view.read(cx).clipboard_prefill_eligible(cx))
        {
            return;
        }
        self.retire_new_download_clipboard("replaced");
        let command_id = uuid::Uuid::new_v4();
        self.pending_new_download_clipboard = Some(PendingDownloadClipboard {
            command_id,
            window,
            view,
            started_at: Instant::now(),
        });
        info!(event = "download.clipboard_prefill.started", correlation_id = %command_id);
        if self
            .platform
            .send_command_with_id(PlatformCommand::ReadClipboardText, command_id)
            .is_err()
        {
            self.retire_new_download_clipboard("enqueue_failed");
            return;
        }
        cx.spawn(async move |application, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = application.update(cx, |app, _| {
                if app
                    .pending_new_download_clipboard
                    .as_ref()
                    .is_some_and(|pending| pending.command_id == command_id)
                {
                    app.retire_new_download_clipboard("timeout");
                }
            });
        })
        .detach();
    }

    pub(super) fn retire_new_download_clipboard(&mut self, outcome: &'static str) {
        if let Some(pending) = self.pending_new_download_clipboard.take() {
            info!(event = "download.clipboard_prefill.finished", correlation_id = %pending.command_id,
                outcome, elapsed_ms = pending.started_at.elapsed().as_millis());
        }
    }

    pub(super) fn handle_new_download_clipboard(
        &mut self,
        notification: &PlatformNotification,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(notification, PlatformNotification::Disconnected { .. }) {
            self.retire_new_download_clipboard("disconnected");
            return false;
        }
        let PlatformNotification::CommandResult {
            correlation_id,
            result,
        } = notification
        else {
            return false;
        };
        if self
            .pending_new_download_clipboard
            .as_ref()
            .is_none_or(|pending| pending.command_id != *correlation_id)
        {
            return false;
        }
        if !result.success {
            self.retire_new_download_clipboard("native_failure");
            return true;
        }
        if self
            .pending_new_download_clipboard
            .as_ref()
            .map(|pending| pending.window)
            != self.new_download_window
        {
            self.retire_new_download_clipboard("stale_window");
            return true;
        }
        let Some(text) = result.data.as_deref() else {
            self.retire_new_download_clipboard("no_clipboard_text");
            return true;
        };
        if text.len() > MAX_DOWNLOAD_INTAKE_BYTES {
            self.retire_new_download_clipboard("input_too_large");
            return true;
        }
        let mut multi = extract_download_urls(text);
        if multi.len() == 1 {
            let url = multi.remove(0);
            let Some(pending) = self.pending_new_download_clipboard.take() else {
                return true;
            };
            cx.defer(move |cx| {
                let applied = pending.window.update(cx, |_, window, cx| {
                    pending.view.update(cx, |view, cx| view.prefill_clipboard_url(url, window, cx))
                }).ok().and_then(Result::ok).unwrap_or(false);
                info!(event = "download.clipboard_prefill.finished", correlation_id = %pending.command_id,
                    outcome = if applied { "filled" } else { "draft_retired" },
                    elapsed_ms = pending.started_at.elapsed().as_millis());
            });
            return true;
        }
        if multi.len() >= 2 {
            let count = multi.len();
            let Some(pending) = self.pending_new_download_clipboard.take() else {
                return true;
            };
            cx.defer(move |cx| {
                let applied = pending
                    .window
                    .update(cx, |_, window, cx| {
                        pending.view.update(cx, |view, cx| {
                            if !view.clipboard_prefill_eligible(cx) {
                                return false;
                            }
                            view.offer_multi_link_clipboard(multi, window, cx);
                            true
                        })
                    })
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(false);
                info!(
                    event = "download.clipboard_prefill.finished",
                    correlation_id = %pending.command_id,
                    outcome = if applied { "multi_link_offered" } else { "draft_retired" },
                    detected_count = count,
                    elapsed_ms = pending.started_at.elapsed().as_millis()
                );
            });
            return true;
        }
        self.retire_new_download_clipboard("no_single_link");
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_intake_url_selection_preserves_one_link_and_refuses_ambiguity() {
        for text in [
            "HTTP://example.test/file?x=1",
            "https://example.test/file?x=a%2Bb#frag",
            "下载链接： https://example.test/file.zip。",
        ] {
            assert!(single_download_url(text).is_some(), "single supported link");
        }
        for text in [
            "https://",
            "file:///C:/sample",
            "ftp://example.test/a",
            "https://a.test/a https://b.test/b",
            "https://a.test/a\nhttps://b.test/b",
        ] {
            assert!(
                single_download_url(text).is_none(),
                "unsupported or ambiguous input"
            );
        }
    }

    #[test]
    fn p1_decode_legacy_download_schemes_and_reject_unsafe_targets() {
        let b64 = |text: &str| base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        let target = "https://releases.example.test/pack-v2.zip?id=42";
        let thunder = format!("thunder://{}", b64(&format!("AA{target}ZZ")));
        let thunder_no_pad = format!(
            "THUNDER://{}",
            b64(&format!("AA{target}ZZ")).trim_end_matches('=')
        );
        let flashget = format!(
            "flashget://{}&19269",
            b64(&format!("[FLASHGET]{target}[FLASHGET]"))
        );
        let qqdl = format!("qqdl://{}", b64(target));

        assert_eq!(
            decode_legacy_download_scheme(&thunder).as_deref(),
            Some(target)
        );
        assert_eq!(
            decode_legacy_download_scheme(&thunder_no_pad).as_deref(),
            Some(target)
        );
        assert_eq!(
            decode_legacy_download_scheme(&flashget).as_deref(),
            Some(target)
        );
        assert_eq!(
            decode_legacy_download_scheme(&qqdl).as_deref(),
            Some(target)
        );
        assert_eq!(single_download_url(&thunder).as_deref(), Some(target));
        assert_eq!(
            single_download_url(&format!("迅雷链接： {flashget}")).as_deref(),
            Some(target)
        );

        assert_eq!(
            extract_download_urls(&format!("{flashget} 备用: https://example.test/file(2)")),
            [target, "https://example.test/file(2)"]
        );
        assert_eq!(
            single_download_url("https://[::1]").as_deref(),
            Some("https://[::1]")
        );

        let rejected = [
            format!("thunder://{}", b64("AAjavascript:alert(1)ZZ")),
            format!("thunder://{}", b64("AAfile:///C:/Windows/win.iniZZ")),
            format!(
                "flashget://{}&1",
                b64("[FLASHGET]file:///etc/passwd[FLASHGET]")
            ),
            format!("qqdl://{}", b64("ftp://example.test/file.bin")),
            format!("thunder://{}", b64("https://example.test/no-markers")),
            "thunder://***bad-base64***".to_owned(),
            "qqdl://////".to_owned(),
        ];
        for raw in rejected {
            assert_eq!(
                decode_legacy_download_scheme(&raw),
                None,
                "must reject unsafe or malformed legacy link: {raw}"
            );
            assert_eq!(single_download_url(&raw), None);
        }
    }

    #[test]
    fn extract_download_urls_deduplicates_mixed_and_legacy_links_before_paging() {
        let thunder_b64 = base64::engine::general_purpose::STANDARD
            .encode("AAhttps://cdn.example.test/legacy.7zZZ");
        let text = format!(
            "下载列表:\nhttps://example.test/a.zip\nthunder://{thunder_b64}\nhttps://example.test/a.zip\nnot a link\n"
        );
        assert_eq!(
            extract_download_urls(&text),
            vec![
                "https://example.test/a.zip".to_owned(),
                "https://cdn.example.test/legacy.7z".to_owned(),
            ]
        );
        let mixed = format!(
            "https://a.test/main\n备份：HTTPS://b.test/backup，镜像：thunder://{thunder_b64}\nhttps://a.test/main"
        );
        assert_eq!(single_download_url(&mixed), None);
        assert_eq!(
            extract_download_urls(&mixed),
            [
                "https://a.test/main",
                "HTTPS://b.test/backup",
                "https://cdn.example.test/legacy.7z",
            ]
        );
        assert_eq!(
            single_download_url(&format!(
                "thunder://{thunder_b64}\nhttps://cdn.example.test/legacy.7z"
            ))
            .as_deref(),
            Some("https://cdn.example.test/legacy.7z")
        );
        assert_eq!(single_download_url(&text), None);

        let mut many = String::new();
        for index in 0..1001 {
            many.push_str(&format!("https://example.test/file-{index}.bin\n"));
        }
        many.push_str("https://example.test/file-0.bin");
        let urls = extract_download_urls(&many);
        assert_eq!(urls.len(), 1001);
        for index in [0, 499, 500, 1000] {
            assert_eq!(
                urls[index],
                format!("https://example.test/file-{index}.bin")
            );
        }
    }

    #[test]
    fn extract_download_urls_strips_trailing_punctuation_and_deduplicates() {
        let text = concat!(
            "https://example.test/a.zip。\n",
            "https://example.test/a.zip,\n",
            "https://example.test/a.zip\n",
            "(https://example.test/b.zip)\n",
            "[https://example.test/c.zip]；\n",
            "<https://example.test/d.zip>！\n",
            "\"https://example.test/e.zip\"？\n",
            "HTTP://example.test/f.zip。\n"
        );
        assert_eq!(
            extract_download_urls(text),
            vec![
                "https://example.test/a.zip".to_owned(),
                "https://example.test/b.zip".to_owned(),
                "https://example.test/c.zip".to_owned(),
                "https://example.test/d.zip".to_owned(),
                "https://example.test/e.zip".to_owned(),
                "HTTP://example.test/f.zip".to_owned(),
            ]
        );
        assert_eq!(
            single_download_url("下载链接： https://example.test/file.zip。").as_deref(),
            Some("https://example.test/file.zip")
        );
    }
}
