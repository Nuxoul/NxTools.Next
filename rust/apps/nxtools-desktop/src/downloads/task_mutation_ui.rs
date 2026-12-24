//! Task-level save directory move and file rename UI on top of DownloadApplication.
use super::directory_picker::{DownloadDirectoryOwner, DownloadDirectoryPickerRequest};
use super::*;
use gpui_kit::component::{
    WindowExt,
    alert::Alert,
    dialog::{DialogAction, DialogClose, DialogFooter},
    form::{Field, Form},
};

pub(crate) fn can_move_task_directory_snapshot(task: &DownloadEngineTask) -> bool {
    task.task.request().media.is_none()
        && !task.has_final_artifact
        && matches!(
            task.task.status(),
            DownloadStatus::Created
                | DownloadStatus::Waiting
                | DownloadStatus::Paused
                | DownloadStatus::Failed
        )
}

pub(crate) fn can_rename_task_file_snapshot(task: &DownloadEngineTask) -> bool {
    !matches!(
        task.task.request().media,
        Some(nxtools_download::DownloadRequestMedia::RemoteZip(_))
    ) && !task.has_final_artifact
        && matches!(
            task.task.status(),
            DownloadStatus::Created
                | DownloadStatus::Waiting
                | DownloadStatus::Paused
                | DownloadStatus::Failed
                | DownloadStatus::Probing
                | DownloadStatus::Downloading
        )
}

struct RenameTaskDraft {
    task_id: DownloadTaskId,
    input: Entity<InputState>,
    deferred: bool,
    busy: bool,
    error: Option<String>,
}

fn rename_validation_error(candidate: &str) -> Option<String> {
    if candidate.trim().is_empty() {
        return Some("请输入新的文件名。".into());
    }
    if !nxtools_download::is_valid_windows_file_name(candidate) {
        return Some(
            "文件名不能包含 \\ / : * ? \" < > |，也不能使用系统保留名或以点/空格结尾。".into(),
        );
    }
    None
}

impl DownloadApplication {
    pub(crate) fn request_move_task_directory(
        &mut self,
        task_id: DownloadTaskId,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self
            .task(task_id)
            .filter(|task| can_move_task_directory_snapshot(task))
        else {
            return;
        };
        let current_directory = task.task.request().save_directory.display().to_string();
        let request = DownloadDirectoryPickerRequest {
            command_id: uuid::Uuid::new_v4(),
            window,
            owner: DownloadDirectoryOwner::MoveTask {
                task_id,
                application: cx.entity().downgrade(),
            },
            revision: 0,
            current_directory,
        };
        self.request_directory(request, cx);
    }

    pub(crate) fn move_task_directory(
        &mut self,
        task_id: DownloadTaskId,
        target_directory: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let correlation_id = uuid::Uuid::new_v4();
        let engine = self.engine.clone();
        let background = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = background
                .spawn(async move {
                    engine.handle_command(DownloadCommandEnvelope {
                        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
                        request_id: correlation_id,
                        origin: RequestOrigin::Ui,
                        command: DownloadCommand::Task {
                            task_id,
                            action: DownloadTaskAction::MoveDirectory { target_directory },
                        },
                    })
                })
                .await;
            let _ = this.update(cx, |application, cx| match result.outcome {
                DownloadCommandOutcome::Accepted { .. } => {
                    application.refresh_snapshot(true, cx);
                    application.notifications.update(cx, |notifications, cx| {
                        notifications.show_success(
                            format!("download-move-dir-{correlation_id}"),
                            "保存目录已修改",
                            "任务目录与断点数据已更新。",
                            cx,
                        );
                    });
                }
                DownloadCommandOutcome::Rejected { fault } => {
                    application.notifications.update(cx, |notifications, cx| {
                        notifications.show_error(
                            format!("download-move-dir-{correlation_id}"),
                            "无法修改保存目录",
                            crate::main_window::download_failure_summary(&fault).to_owned(),
                            cx,
                        );
                    });
                }
                _ => {}
            });
        })
        .detach();
    }

    pub(crate) fn open_rename_task_dialog(
        application: gpui_kit::WeakEntity<Self>,
        task_id: DownloadTaskId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some((current_name, deferred)) = application
            .read_with(cx, |app, _| {
                app.task(task_id)
                    .filter(|task| can_rename_task_file_snapshot(task))
                    .map(|task| {
                        let name = crate::main_window::download_page::download_task_name(task);
                        let initial = if name == "正在解析文件名" {
                            String::new()
                        } else {
                            name.to_owned()
                        };
                        let deferred = matches!(
                            task.task.status(),
                            DownloadStatus::Probing | DownloadStatus::Downloading
                        );
                        (initial, deferred)
                    })
            })
            .ok()
            .flatten()
        else {
            return;
        };

        let input = cx.new(|cx| InputState::new(window, cx).default_value(current_name));
        let draft = cx.new(|_| RenameTaskDraft {
            task_id,
            input: input.clone(),
            deferred,
            busy: false,
            error: None,
        });
        let submit_draft = draft.clone();
        let submit_app = application;

        window.defer(cx, move |window, cx| {
            let dialog_draft = draft.clone();
            let confirm_draft = submit_draft.clone();
            let confirm_app = submit_app.clone();
            window.open_dialog(cx, move |dialog, _, cx| {
                let dialog = dialog.bg(crate::theme::overlay_background(cx));
                let state = dialog_draft.read(cx);
                let input = state.input.clone();
                let busy = state.busy;
                let error = state.error.clone();
                let deferred = state.deferred;
                let confirm_draft = confirm_draft.clone();
                let confirm_app = confirm_app.clone();
                let description = if deferred {
                    "任务正在下载中。新文件名会在下载完成落盘时自动生效，不会中断当前传输。"
                } else {
                    "修改此任务的保存文件名。文件名须符合 Windows 命名规范。"
                };

                dialog
                    .title("重命名下载文件")
                    .width(px(408.0))
                    .margin_top(px(12.0))
                    .overlay_closable(false)
                    .child(
                        Form::vertical().child(
                            Field::new()
                                .label("新文件名")
                                .description(description)
                                .child(
                                    div()
                                        .debug_selector(|| "download-rename-file-input".into())
                                        .w_full()
                                        .min_w_0()
                                        .child(
                                            Input::new(&input)
                                                .aria_label("新文件名")
                                                .disabled(busy),
                                        ),
                                ),
                        ),
                    )
                    .when(busy, |dialog| dialog.child("正在保存新文件名…"))
                    .when_some(error, |dialog, error| {
                        dialog.child(
                            div()
                                .debug_selector(|| "download-rename-file-error".into())
                                .child(Alert::error("download-rename-file-error", error).small()),
                        )
                    })
                    .footer(
                        DialogFooter::new()
                            .child(DialogClose::new().trigger(|button| {
                                button
                                    .debug_selector(|| "download-rename-file-cancel".into())
                                    .label("取消")
                                    .outline()
                            }))
                            .child(
                                DialogAction::new().child(
                                    Button::new("download-rename-file-confirm")
                                        .debug_selector(|| "download-rename-file-confirm".into())
                                        .label("保存")
                                        .primary()
                                        .disabled(busy)
                                        .on_click(|event, window, cx| {
                                            if event.is_keyboard() {
                                                window.dispatch_action(
                                                    Box::new(
                                                        gpui_kit::component::dialog::Confirm {
                                                            secondary: false,
                                                        },
                                                    ),
                                                    cx,
                                                );
                                            }
                                        }),
                                ),
                            ),
                    )
                    .on_ok(move |_, window, cx| {
                        let draft = confirm_draft.clone();
                        let app = confirm_app.clone();
                        window.defer(cx, move |window, cx| {
                            submit_rename_draft(draft, app, window, cx);
                        });
                        false
                    })
            });
            input.read(cx).focus_handle(cx).focus(window, cx);
        });
    }
}

fn submit_rename_draft(
    draft: Entity<RenameTaskDraft>,
    application: gpui_kit::WeakEntity<DownloadApplication>,
    window: &mut Window,
    cx: &mut App,
) {
    let (task_id, candidate, deferred, busy) = {
        let state = draft.read(cx);
        (
            state.task_id,
            state.input.read(cx).value().to_string(),
            state.deferred,
            state.busy,
        )
    };
    if busy {
        return;
    }
    if let Some(message) = rename_validation_error(&candidate) {
        draft.update(cx, |state, cx| {
            state.error = Some(message);
            cx.notify();
        });
        return;
    }
    let Some(engine) = application.read_with(cx, |app, _| app.engine.clone()).ok() else {
        window.close_dialog(cx);
        return;
    };

    draft.update(cx, |state, cx| {
        state.busy = true;
        state.error = None;
        cx.notify();
    });

    let correlation_id = uuid::Uuid::new_v4();
    let background = cx.background_executor().clone();
    let window_handle = window.window_handle();
    cx.spawn(async move |cx| {
        let outcome = background
            .spawn(async move {
                engine.handle_command(DownloadCommandEnvelope {
                    protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
                    request_id: correlation_id,
                    origin: RequestOrigin::Ui,
                    command: DownloadCommand::Task {
                        task_id,
                        action: DownloadTaskAction::RenameFile {
                            file_name: candidate,
                        },
                    },
                })
            })
            .await
            .outcome;

        match outcome {
            DownloadCommandOutcome::Accepted { .. } => {
                let _ = window_handle.update(cx, |_, window, cx| {
                    window.close_dialog(cx);
                });
                cx.update(|cx| {
                    let _ = application.update(cx, |app, cx| {
                        app.refresh_snapshot(true, cx);
                        app.notifications.update(cx, |notifications, cx| {
                            notifications.show_success(
                                format!("download-rename-{correlation_id}"),
                                "文件名已更新",
                                if deferred {
                                    "新文件名已保存，将在下载完成落盘时生效。"
                                } else {
                                    "任务文件名已更新。"
                                },
                                cx,
                            );
                        });
                    });
                });
            }
            DownloadCommandOutcome::Rejected { fault } => {
                let message = crate::main_window::download_failure_summary(&fault).to_owned();
                cx.update(|cx| {
                    draft.update(cx, |state, cx| {
                        state.busy = false;
                        state.error = Some(message);
                        cx.notify();
                    });
                });
            }
            _ => {
                cx.update(|cx| {
                    draft.update(cx, |state, cx| {
                        state.busy = false;
                        cx.notify();
                    });
                });
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::main_window::download_page::{
        download_context_capabilities, download_context_menu_plan,
    };
    use nxtools_download::{DownloadRequestMedia, DownloadTask, HlsDownloadRequest};

    fn fixture_task(
        status: DownloadStatus,
        media: bool,
        has_final_artifact: bool,
    ) -> DownloadEngineTask {
        let mut request = DownloadRequest {
            source_url: "https://example.test/sample.bin".into(),
            save_directory: PathBuf::from(r"D:\Downloads"),
            save_directory_explicit: true,
            file_name: Some("sample.bin".into()),
            headers: Vec::new(),
            cookie: None,
            referrer: None,
            source_page: None,
            certificate_policy: Default::default(),
            route_override: Default::default(),
            connection_limit: Some(1),
            speed_limit_bytes_per_second: None,
            expected_total_bytes: None,
            scheduled_at_unix_ms: None,
            adaptive_segment_policy: None,
            media: media.then(|| {
                DownloadRequestMedia::Hls(HlsDownloadRequest {
                    playlist_url: "https://example.test/master.m3u8".into(),
                    audio_playlist_url: None,
                })
            }),
            category_id: None,
            category_name: None,
            duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
        };
        if media {
            request.file_name = Some("video.ts".into());
        }
        let mut task = DownloadTask::new(request, RequestOrigin::Ui, 100);
        let steps: &[DownloadStatus] = match status {
            DownloadStatus::Created => &[],
            DownloadStatus::Probing => &[DownloadStatus::Probing],
            DownloadStatus::Waiting => &[DownloadStatus::Probing, DownloadStatus::Waiting],
            DownloadStatus::Downloading => &[
                DownloadStatus::Probing,
                DownloadStatus::Waiting,
                DownloadStatus::Downloading,
            ],
            DownloadStatus::Paused => &[DownloadStatus::Paused],
            DownloadStatus::Finalizing => &[
                DownloadStatus::Probing,
                DownloadStatus::Waiting,
                DownloadStatus::Downloading,
                DownloadStatus::Finalizing,
            ],
            DownloadStatus::Verifying => &[
                DownloadStatus::Probing,
                DownloadStatus::Waiting,
                DownloadStatus::Downloading,
                DownloadStatus::Finalizing,
                DownloadStatus::Verifying,
            ],
            DownloadStatus::Completed => &[
                DownloadStatus::Probing,
                DownloadStatus::Waiting,
                DownloadStatus::Downloading,
                DownloadStatus::Finalizing,
                DownloadStatus::Completed,
            ],
            DownloadStatus::Failed => &[DownloadStatus::Probing, DownloadStatus::Failed],
            DownloadStatus::Cancelled => &[DownloadStatus::Cancelled],
        };
        for &next in steps {
            task.transition_to(next, 200).expect("transition fixture");
        }
        DownloadEngineTask {
            task,
            probe: None,
            downloaded_bytes: 0,
            total_bytes: Some(1024),
            error: None,
            final_path: has_final_artifact.then(|| PathBuf::from(r"D:\Downloads\sample.bin")),
            temporary_path: None,
            queue_eligible: false,
            has_final_artifact,
            scheduled: false,
            waiting_for_space_bytes: None,
        }
    }

    #[test]
    fn p1_context_menu_capabilities_gate_move_directory_and_rename_file_by_state_and_media() {
        let paused = fixture_task(DownloadStatus::Paused, false, false);
        let paused_id = paused.task.id();
        let paused_plan =
            download_context_menu_plan(&download_context_capabilities(&[paused], &[paused_id]), 1);
        assert!(paused_plan.move_directory);
        assert!(paused_plan.rename_file);

        let downloading = fixture_task(DownloadStatus::Downloading, false, false);
        let downloading_id = downloading.task.id();
        let downloading_plan = download_context_menu_plan(
            &download_context_capabilities(&[downloading], &[downloading_id]),
            1,
        );
        assert!(
            !downloading_plan.move_directory,
            "active downloading tasks cannot move directory"
        );
        assert!(
            downloading_plan.rename_file,
            "active downloading tasks support deferred rename"
        );

        let media_paused = fixture_task(DownloadStatus::Paused, true, false);
        let media_id = media_paused.task.id();
        let media_plan = download_context_menu_plan(
            &download_context_capabilities(&[media_paused], &[media_id]),
            1,
        );
        assert!(
            !media_plan.move_directory,
            "HLS/DASH media tasks must not expose move directory"
        );
        assert!(media_plan.rename_file);

        let completed = fixture_task(DownloadStatus::Completed, false, true);
        let completed_id = completed.task.id();
        let completed_plan = download_context_menu_plan(
            &download_context_capabilities(&[completed], &[completed_id]),
            1,
        );
        assert!(!completed_plan.move_directory);
        assert!(!completed_plan.rename_file);

        assert!(rename_validation_error("valid-file.zip").is_none());
        assert!(rename_validation_error("CON").is_some());
        assert!(rename_validation_error("bad/name.zip").is_some());
        assert!(rename_validation_error("   ").is_some());
    }
}
