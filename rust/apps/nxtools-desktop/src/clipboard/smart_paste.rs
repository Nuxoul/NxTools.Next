use super::*;
use crate::clipboard_ocr::OcrWorkerOutcome;
use markdown::{ParseOptions, mdast::Node};
use nxtools_clipboard::quick_actions::smart_paste::{Choice, text_choices, usable};
use uuid::Uuid;

pub(crate) fn choices(item: &ClipboardItem) -> Vec<Choice> {
    if item.kind == ClipboardKind::Text {
        let mut choices = text_choices(&item.text);
        if !choices.is_empty()
            && let Some(text) = markdown_text(&item.text)
        {
            choices.insert(
                choices.len() - 1,
                Choice {
                    label: "Markdown 转纯文本",
                    text,
                },
            );
        }
        return choices;
    }
    let Some(text) = action_text_payload(item, ClipboardAction::PlainText).filter(|s| usable(s))
    else {
        return Vec::new();
    };
    let mut choices = vec![Choice {
        label: "文件路径",
        text,
    }];
    if item.kind == ClipboardKind::Files {
        let text = item
            .file_paths
            .iter()
            .map(|path| format!("\"{path}\""))
            .collect::<Vec<_>>()
            .join(" ");
        if usable(&text) {
            choices.push(Choice {
                label: "带引号的路径（空格分隔）",
                text,
            });
        }
    }
    choices
}

fn markdown_text(source: &str) -> Option<String> {
    // Keep literal code and alt text. Never render HTML or resolve a URL.
    if source.len() > 256 * 1024
        || source.lines().any(|line| {
            line.chars()
                .take_while(|c| matches!(c, '>' | ' ' | '\t'))
                .filter(|c| *c == '>')
                .count()
                > 64
        })
    {
        return None;
    }
    let root = markdown::to_mdast(source, &ParseOptions::gfm()).ok()?;
    let mut output = String::new();
    let mut formatted = false;
    let mut stack = vec![(&root, 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth > 64 {
            return None;
        }
        formatted |= !matches!(node, Node::Root(_) | Node::Paragraph(_) | Node::Text(_));
        match node {
            Node::Text(text) => output.push_str(&text.value),
            Node::InlineCode(code) => output.push_str(&code.value),
            Node::Image(image) => output.push_str(&image.alt),
            Node::ImageReference(image) => output.push_str(&image.alt),
            Node::Break(_) => output.push_str("\r\n"),
            Node::Html(html) => output.push_str(&html.value),
            Node::Code(code) => {
                if !output.is_empty() {
                    output.push_str("\r\n");
                }
                output.push_str(&code.value);
            }
            _ => {
                if !output.is_empty() && !output.ends_with('\n') {
                    match node {
                        Node::Heading(_) | Node::Paragraph(_) | Node::TableRow(_) => {
                            output.push_str("\r\n")
                        }
                        Node::TableCell(_) => output.push('\t'),
                        _ => {}
                    }
                }
                if let Some(children) = node.children() {
                    stack.extend(children.iter().rev().map(|child| (child, depth + 1)));
                }
            }
        }
    }
    (formatted && output != source && usable(&output)).then_some(output)
}

impl ClipboardApplication {
    pub(crate) fn validate_smart_paste(
        &self,
        session: Uuid,
        queue: &[i64],
        ocr: bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.popup
                .lifecycle
                .current()
                .is_some_and(|popup| popup.session_id == session)
                && self.config.clipboard.enabled,
            "剪贴板面板已关闭或更换"
        );
        anyhow::ensure!(
            self.pending_queue_paste.is_none(),
            "正在顺序粘贴，请稍后重试"
        );
        if !queue.is_empty() {
            let snapshot = self.paste_queue_snapshot();
            anyhow::ensure!(
                snapshot.len == queue.len()
                    && queue
                        .iter()
                        .enumerate()
                        .all(|(i, id)| snapshot.positions.get(id) == Some(&(i + 1))),
                "粘贴队列已改变"
            );
        }
        anyhow::ensure!(!ocr || self.ocr.installed(), "本地 OCR 扩展包不可用");
        Ok(())
    }

    pub(crate) fn cancel_smart_ocr(&self, id: Uuid) {
        self.ocr.cancel_smart_recognition(id);
    }

    pub(crate) fn prepare_smart_ocr(
        &mut self,
        session: Uuid,
        id: Uuid,
        path: PathBuf,
        panel: WeakEntity<ClipboardPanel>,
        cx: &mut Context<Self>,
    ) {
        let ready = if self.validate_smart_paste(session, &[], true).is_err() {
            Some(Err("面板或本地 OCR 扩展包已不可用"))
        } else {
            self.ocr
                .lookup_cached_recognition(&path)
                .map(|cached| Ok(cached.text))
        };
        if let Some(result) = ready {
            cx.defer(move |cx| {
                let _ = panel.update(cx, |panel, cx| panel.receive_smart_ocr(id, result, cx));
            });
            return;
        }
        let request = self.ocr.start_smart_recognition(id, &path);
        cx.spawn(async move |app, cx| {
            let result = match request {
                Err(reason) => Err(reason),
                Ok(rx) => {
                    let outcome = rx
                        .recv()
                        .await
                        .unwrap_or(OcrWorkerOutcome::Failed(String::new()));
                    app.update(cx, |app, _| {
                        let recognition = app.ocr.finish_smart_recognition(id, outcome)?;
                        app.ocr.store_cached_recognition(&path, recognition.clone());
                        Ok(recognition.text)
                    })
                    .unwrap_or(Err("识别已取消"))
                }
            };
            let _ = panel.update(cx, |panel, cx| panel.receive_smart_ocr(id, result, cx));
        })
        .detach();
    }

    #[cfg(test)]
    pub(crate) fn attach_smart_test_panel(
        &mut self,
        window: AnyWindowHandle,
        panel: WeakEntity<ClipboardPanel>,
        session_id: Uuid,
    ) {
        self.popup
            .lifecycle
            .replace_without_topmost_confirmation(PopupWindow {
                window,
                panel,
                session_id,
                native_window_handle: 100,
                summon_requested_at_unix_ms: 0,
                summon_event_sequence: 0,
            });
    }
}
