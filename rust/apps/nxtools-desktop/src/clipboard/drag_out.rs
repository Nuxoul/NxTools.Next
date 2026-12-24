//! Drags one clipboard record out of a NxTools window into another application.

use gpui_kit::Context;
use nxtools_clipboard::{ClipboardItem, ClipboardKind};
use nxtools_protocol::{
    BeginClipboardDragCommand, ClipboardDragContent, PlatformCommand, PlatformCommandResult,
};
use tracing::{info, warn};

use super::ClipboardApplication;

fn drag_content(item: ClipboardItem) -> Option<ClipboardDragContent> {
    match item.kind {
        ClipboardKind::Text => {
            (!item.text.is_empty()).then_some(ClipboardDragContent::Text { text: item.text })
        }
        ClipboardKind::Image => {
            (!item.image_path.is_empty()).then_some(ClipboardDragContent::Image {
                path: item.image_path,
            })
        }
        ClipboardKind::Files => {
            (!item.file_paths.is_empty()).then_some(ClipboardDragContent::Files {
                paths: item.file_paths,
            })
        }
    }
}

impl ClipboardApplication {
    /// Starts a native drag while the left button is still held over `source_window_handle`.
    /// List rows may carry shortened text, so the full record is loaded first.
    pub(crate) fn begin_clipboard_drag(
        &mut self,
        item_id: i64,
        source_window_handle: i64,
        cx: &mut Context<Self>,
    ) {
        let worker = self.history_worker.clone();
        cx.spawn(async move |this, cx| {
            let item = worker.active_item_async(item_id).await;
            let _ = this.update(cx, |app, cx| {
                let content = match item {
                    Ok(item) => drag_content(item),
                    Err(error) => {
                        warn!(event = "clipboard.drag_out.load_failed", item_id, %error);
                        None
                    }
                };
                let Some(content) = content else {
                    app.notify_drag_out_failed(cx);
                    return;
                };
                match app
                    .platform
                    .send_command(PlatformCommand::BeginClipboardDrag(
                        BeginClipboardDragCommand {
                            source_window_handle,
                            content,
                        },
                    )) {
                    Ok(correlation_id) => {
                        info!(
                            event = "clipboard.drag_out.requested",
                            %correlation_id,
                            item_id,
                            source_window_handle
                        );
                        app.pending_drag_out = Some(correlation_id);
                    }
                    Err(error) => {
                        warn!(event = "clipboard.drag_out.rejected", item_id, %error);
                        app.notify_drag_out_failed(cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Returns whether `correlation_id` belonged to a drag started here.
    pub(super) fn finish_clipboard_drag(
        &mut self,
        correlation_id: uuid::Uuid,
        result: &PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.pending_drag_out != Some(correlation_id) {
            return false;
        }
        self.pending_drag_out = None;
        if !result.success {
            warn!(
                event = "clipboard.drag_out.failed",
                %correlation_id,
                native_error_code = result.native_error_code,
                error = result.error.as_deref().unwrap_or_default()
            );
            self.notify_drag_out_failed(cx);
        }
        true
    }

    fn notify_drag_out_failed(&self, cx: &mut Context<Self>) {
        self.notify_error(
            "clipboard-drag-out",
            "无法拖出",
            "请确认这条记录的内容或文件仍然存在，然后重试。",
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxtools_clipboard::CaptureSource;

    #[test]
    fn drag_content_matches_the_record_kind_and_skips_empty_records() {
        let item = |kind| ClipboardItem {
            id: 1,
            kind,
            text: "正文".into(),
            image_path: "C:/images/one.png".into(),
            image_width: 1,
            image_height: 1,
            file_paths: vec!["C:/files/a.txt".into(), "C:/files/b.txt".into()],
            source: CaptureSource {
                window_handle: 0,
                process_id: 0,
                process_name: String::new(),
                window_title: String::new(),
                process_icon_path: String::new(),
            },
            captured_at_unix_ms: 0,
            last_used_at_unix_ms: 0,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        };

        assert_eq!(
            drag_content(item(ClipboardKind::Text)),
            Some(ClipboardDragContent::Text {
                text: "正文".into()
            })
        );
        assert_eq!(
            drag_content(item(ClipboardKind::Image)),
            Some(ClipboardDragContent::Image {
                path: "C:/images/one.png".into()
            })
        );
        assert_eq!(
            drag_content(item(ClipboardKind::Files)),
            Some(ClipboardDragContent::Files {
                paths: vec!["C:/files/a.txt".into(), "C:/files/b.txt".into()]
            })
        );
        let empty = ClipboardItem {
            image_path: String::new(),
            ..item(ClipboardKind::Image)
        };
        assert_eq!(drag_content(empty), None);
    }
}
