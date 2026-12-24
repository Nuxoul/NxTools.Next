//! Batch download link export helpers (clipboard copy + UTF-8 file export).
use super::*;
use gpui_kit::ClipboardItem;
use nxtools_protocol::PickDownloadLinksExportPathCommand;
use std::io::Write as _;

pub(super) struct PendingLinksExport {
    pub(super) correlation_id: uuid::Uuid,
    pub(super) started_at: Instant,
    pub(super) urls: Vec<String>,
}

pub(crate) fn collect_task_source_urls(
    tasks: &[DownloadEngineTask],
    task_ids: &[DownloadTaskId],
) -> Vec<String> {
    tasks_in_request_order(tasks, task_ids)
        .into_iter()
        .map(|task| task.task.request().source_url.clone())
        .collect()
}

pub(crate) fn format_export_urls_payload(urls: &[String]) -> String {
    urls.join("\n")
}

pub(crate) fn write_export_urls_to_path(path: &Path, urls: &[String]) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| format!("无法创建导出目录：{error}"))?;
    }
    let payload = format_export_urls_payload(urls);
    let temp_name = format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("downloads"),
        uuid::Uuid::new_v4()
    );
    let temp_path = path.with_file_name(temp_name);
    publish_links(path, &temp_path, |file| file.write_all(payload.as_bytes()))
        .map_err(|error| format!("无法保存导出文件：{error}"))
}

pub(super) fn publish_links(
    path: &Path,
    temporary: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut file = std::fs::File::create_new(temporary)?;
    let written = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| std::fs::rename(temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

impl DownloadApplication {
    pub(crate) fn copy_selected_task_urls(
        &mut self,
        task_ids: &[DownloadTaskId],
        cx: &mut Context<Self>,
    ) {
        let urls = collect_task_source_urls(&self.tasks, task_ids);
        if urls.is_empty() {
            return;
        }
        let count = urls.len();
        let payload = format_export_urls_payload(&urls);
        let correlation_id = uuid::Uuid::new_v4();
        cx.write_to_clipboard(ClipboardItem::new_string(payload.clone()));
        if self.platform.is_connected() {
            let _ = self.platform.send_command_correlated(
                PlatformCommand::PasteText(PasteTextCommand {
                    text: payload,
                    paste_after_write: false,
                    target_window_handle: 0,
                    target_focus_window_handle: 0,
                }),
                correlation_id,
            );
        }
        info!(
            event = "download.batch_export.clipboard_copied",
            %correlation_id,
            count,
            "copied selected download URLs to clipboard"
        );
        self.notifications.update(cx, |notifications, cx| {
            notifications.show_success(
                format!("download-urls-copied-{correlation_id}"),
                "链接已复制",
                format!("已复制 {count} 条下载链接"),
                cx,
            );
        });
    }

    pub(crate) fn request_export_task_urls(
        &mut self,
        task_ids: Vec<DownloadTaskId>,
        source_window: Option<AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        let urls = collect_task_source_urls(&self.tasks, &task_ids);
        if urls.is_empty() {
            return;
        }
        let correlation_id = uuid::Uuid::new_v4();
        let source_window_handle = source_window
            .and_then(|handle| {
                handle
                    .update(cx, |_, window, _| {
                        crate::ui::native_window_handle(window).unwrap_or_default()
                    })
                    .ok()
            })
            .unwrap_or_default();
        let command =
            PlatformCommand::PickDownloadLinksExportPath(PickDownloadLinksExportPathCommand {
                source_window_handle,
                source_process_id: std::process::id(),
                suggested_file_name: "downloads.txt".into(),
                current_directory: self.default_directory.to_string_lossy().into_owned(),
            });
        let started_at = Instant::now();
        match self
            .platform
            .send_command_with_id_correlated(command, correlation_id, correlation_id)
        {
            Ok(_) => {
                info!(
                    event = "download.batch_export.picker_started",
                    %correlation_id,
                    count = urls.len(),
                    "download links export path picker started"
                );
                self.pending_links_export = Some(PendingLinksExport {
                    correlation_id,
                    started_at,
                    urls,
                });
            }
            Err(error) => {
                warn!(
                    event = "download.batch_export.failed",
                    %correlation_id,
                    reason = "picker_dispatch_failed",
                    %error,
                    "could not start download links export picker"
                );
                self.notifications.update(cx, |notifications, cx| {
                    notifications.show_error(
                        format!("download-export-urls-{correlation_id}"),
                        "导出下载链接失败",
                        "无法打开文件保存对话框，请确认平台组件已连接。",
                        cx,
                    );
                });
            }
        }
    }

    pub(super) fn handle_links_export_picker_result(
        &mut self,
        correlation_id: uuid::Uuid,
        result: &PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pending) = self.pending_links_export.as_ref() else {
            return false;
        };
        if pending.correlation_id != correlation_id {
            return false;
        }
        let pending = self
            .pending_links_export
            .take()
            .expect("matched pending links export");
        let elapsed_ms = pending.started_at.elapsed().as_millis();
        if !result.success {
            warn!(
                event = "download.batch_export.failed",
                %correlation_id,
                native_error_code = ?result.native_error_code,
                elapsed_ms,
                "download links export path picker failed"
            );
            self.notifications.update(cx, |notifications, cx| {
                notifications.show_error(
                    format!("download-export-urls-{correlation_id}"),
                    "导出下载链接失败",
                    result
                        .error
                        .clone()
                        .unwrap_or_else(|| "Windows 保存对话框返回错误".into()),
                    cx,
                );
            });
            return true;
        }
        let Some(path) = result
            .data
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            info!(
                event = "download.batch_export.cancelled",
                %correlation_id,
                elapsed_ms,
                "download links export cancelled by user"
            );
            return true;
        };
        self.export_urls_to_path_async(
            PathBuf::from(path),
            pending.urls,
            correlation_id,
            pending.started_at,
            cx,
        );
        true
    }

    pub(crate) fn export_urls_to_path_async(
        &mut self,
        path: PathBuf,
        urls: Vec<String>,
        correlation_id: uuid::Uuid,
        started_at: Instant,
        cx: &mut Context<Self>,
    ) {
        let count = urls.len();
        let background = cx.background_executor().clone();
        let notifications = self.notifications.clone();
        cx.spawn(async move |_, cx| {
            let result = background
                .spawn(async move { write_export_urls_to_path(&path, &urls) })
                .await;
            let elapsed_ms = started_at.elapsed().as_millis();
            match result {
                Ok(()) => {
                    info!(
                        event = "download.batch_export.completed",
                        %correlation_id,
                        count,
                        elapsed_ms,
                        "exported download URLs to file"
                    );
                    notifications.update(cx, |notifications, cx| {
                        notifications.show_success(
                            format!("download-export-urls-{correlation_id}"),
                            "导出完成",
                            format!("已导出 {count} 条下载链接"),
                            cx,
                        );
                    });
                }
                Err(message) => {
                    warn!(
                        event = "download.batch_export.failed",
                        %correlation_id,
                        count,
                        elapsed_ms,
                        reason = "write_failed",
                        "failed writing exported download URLs"
                    );
                    notifications.update(cx, |notifications, cx| {
                        notifications.show_error(
                            format!("download-export-urls-{correlation_id}"),
                            "导出下载链接失败",
                            message,
                            cx,
                        );
                    });
                }
            }
        })
        .detach();
    }
}
