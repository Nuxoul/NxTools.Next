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

fn resolve_candidate_download_url(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if valid_download_url(trimmed) {
        return Some(trimmed.to_owned());
    }
    decode_legacy_download_scheme(trimmed)
}

fn extract_inline_legacy_urls(text: &str) -> Vec<String> {
    text.split_whitespace()
        .filter_map(|token| {
            let trimmed = token.trim_matches(|ch: char| {
                matches!(
                    ch,
                    '<' | '>' | '"' | '\'' | '(' | ')' | '[' | ']' | '。' | '，' | '；' | '！'
                        | '？' | '、' | '】' | '》' | '」' | '』' | '）' | ',' | ';' | '.'
                )
            });
            decode_legacy_download_scheme(trimmed)
        })
        .collect()
}

pub(super) fn single_download_url(text: &str) -> Option<String> {
    let lines: Vec<_> = text
        .lines()
        .filter_map(resolve_candidate_download_url)
        .collect();
    let candidates = if lines.is_empty() {
        let mut extracted = nxtools_clipboard::extract_web_urls(text);
        extracted.extend(extract_inline_legacy_urls(text));
        extracted
    } else {
        lines
    };
    let mut links = candidates
        .into_iter()
        .filter(|value| valid_download_url(value));
    let first = links.next()?;
    links.next().is_none().then_some(first)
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
        let Some(url) = result.data.as_deref().and_then(single_download_url) else {
            self.retire_new_download_clipboard("no_single_link");
            return true;
        };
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
        let flashget = format!("flashget://{}&19269", b64(&format!("[FLASHGET]{target}[FLASHGET]")));
        let qqdl = format!("qqdl://{}", b64(target));

        assert_eq!(decode_legacy_download_scheme(&thunder).as_deref(), Some(target));
        assert_eq!(
            decode_legacy_download_scheme(&thunder_no_pad).as_deref(),
            Some(target)
        );
        assert_eq!(
            decode_legacy_download_scheme(&flashget).as_deref(),
            Some(target)
        );
        assert_eq!(decode_legacy_download_scheme(&qqdl).as_deref(), Some(target));
        assert_eq!(single_download_url(&thunder).as_deref(), Some(target));
        assert_eq!(
            single_download_url(&format!("迅雷链接： {flashget}")).as_deref(),
            Some(target)
        );

        let rejected = [
            format!("thunder://{}", b64("AAjavascript:alert(1)ZZ")),
            format!("thunder://{}", b64("AAfile:///C:/Windows/win.iniZZ")),
            format!("flashget://{}&1", b64("[FLASHGET]file:///etc/passwd[FLASHGET]")),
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
}
