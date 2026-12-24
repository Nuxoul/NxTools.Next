use super::*;
use crate::ui::metrics::ordinary_rem;
use gpui_kit::component::{
    WindowExt,
    alert::Alert,
    dialog::{DialogAction, DialogClose, DialogFooter},
    form::{Field, Form},
};
use nxtools_download::{
    DOWNLOAD_COMMAND_PROTOCOL_VERSION, DownloadCommand, DownloadCommandEnvelope,
    DownloadPausedUrlReplacement, DownloadResolutionControl, DownloadUrlRefreshContext,
    RequestOrigin,
};

pub(super) struct ActiveUrlRefreshTarget {
    pub(super) task_id: DownloadTaskId,
    pub(super) operation_id: uuid::Uuid,
    pub(super) expected_source_url: String,
    pub(super) window: AnyWindowHandle,
    pub(super) view: gpui_kit::WeakEntity<DownloadTaskWindowView>,
}

pub(super) fn can_replace_task_url(task: &DownloadEngineTask) -> bool {
    matches!(
        task.task.request().media.as_ref(),
        None | Some(
            nxtools_download::DownloadRequestMedia::Hls(_)
                | nxtools_download::DownloadRequestMedia::Dash(_)
        )
    ) && matches!(
        task.task.status(),
        DownloadStatus::Paused | DownloadStatus::Failed
    )
}

pub(super) struct PausedUrlDraft {
    pub(super) input: Entity<InputState>,
    operation_id: uuid::Uuid,
    expected_source_url: String,
    engine_generation: u64,
    control: DownloadResolutionControl,
    engine: DownloadEngine,
    was_failed: bool,
    source_page_url: Option<String>,
    refreshed_context: Option<DownloadUrlRefreshContext>,
    captured_handoff: Option<ControlledBrowserDialogContext>,
    capture_notice: Option<String>,
    busy: bool,
    error: Option<String>,
}

impl PausedUrlDraft {
    fn abort_captured_handoff(&mut self, reason: &'static str) {
        if let Some(context) = self.captured_handoff.take() {
            let outcome = self.engine.handle_command(DownloadCommandEnvelope {
                protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
                request_id: context.correlation_id,
                origin: RequestOrigin::Ui,
                command: DownloadCommand::BrowserAbortHandoff {
                    handoff_id: context.handoff_id,
                },
            });
            info!(
                event = "download.url_refresh.captured_handoff_aborted",
                correlation_id = %context.correlation_id,
                handoff_id = %context.handoff_id,
                reason,
                accepted = matches!(outcome.outcome, nxtools_download::DownloadCommandOutcome::BrowserHandoff { .. }),
                "uncommitted browser handoff captured for URL refresh was aborted"
            );
        }
    }
}

impl Drop for PausedUrlDraft {
    fn drop(&mut self) {
        self.control.cancel();
        self.abort_captured_handoff("draft_dropped");
    }
}

pub(super) struct CapturedUrlRefresh {
    pub(super) operation_id: uuid::Uuid,
    pub(super) source_url: String,
    pub(super) refreshed_context: Option<DownloadUrlRefreshContext>,
    pub(super) controlled_handoff: Option<ControlledBrowserDialogContext>,
    pub(super) source_label: &'static str,
}

impl DownloadTaskWindowView {
    pub(super) fn cancel_source_draft(&self) {
        if let Some(draft) = &self.source_draft {
            draft.control.cancel();
        }
    }

    pub(super) fn receive_captured_url(
        &mut self,
        captured: CapturedUrlRefresh,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let CapturedUrlRefresh {
            operation_id,
            source_url,
            refreshed_context,
            controlled_handoff,
            source_label,
        } = captured;
        let Some(draft) = self.source_draft.as_mut().filter(|draft| {
            draft.operation_id == operation_id && !draft.busy && !draft.control.is_cancelled()
        }) else {
            if let Some(context) = controlled_handoff {
                let app = self.application.downgrade();
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| {
                        app.abort_controlled_browser_handoff(
                            &context,
                            "refresh_draft_inactive",
                            cx,
                        );
                    });
                });
            }
            return false;
        };
        if source_url == draft.expected_source_url && refreshed_context.is_none() {
            if let Some(context) = controlled_handoff {
                let app = self.application.downgrade();
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| {
                        app.abort_controlled_browser_handoff(&context, "refresh_same_url", cx);
                    });
                });
            }
            return false;
        }
        draft.abort_captured_handoff("replaced_by_newer_capture");
        draft.refreshed_context = refreshed_context;
        draft.captured_handoff = controlled_handoff;
        draft.error = None;
        draft.capture_notice = Some(match source_label {
            "browser" => {
                "已从浏览器捕获新链接（附带最新请求上下文），点击下方按钮即可验证续传。".into()
            }
            _ => "已从剪贴板捕获新链接，点击下方按钮即可验证续传。".into(),
        });
        let input = draft.input.clone();
        input.update(cx, |state, cx| {
            state.set_value(source_url, window, cx);
        });
        info!(
            event = "download.url_refresh.candidate_captured",
            operation_id = %operation_id,
            task_id = %self.task_id.as_uuid(),
            source = source_label,
            has_context = draft.refreshed_context.is_some(),
            has_controlled_handoff = draft.captured_handoff.is_some(),
            "fresh candidate URL captured into active refresh dialog"
        );
        cx.notify();
        true
    }

    pub(super) fn open_source_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source_draft.is_some() {
            return;
        }
        let Some(task) = self
            .snapshot
            .as_ref()
            .filter(|task| can_replace_task_url(task))
        else {
            return;
        };
        let was_failed = task.task.status() == DownloadStatus::Failed;
        let source_url = task.task.request().source_url.clone();
        let source_page_url = task
            .task
            .request()
            .source_page
            .as_ref()
            .map(|page| page.url.trim().to_owned())
            .filter(|url| !url.is_empty())
            .or_else(|| {
                task.task
                    .request()
                    .referrer
                    .as_deref()
                    .map(str::trim)
                    .filter(|url| !url.is_empty())
                    .map(str::to_owned)
            });
        let input = cx.new(|cx| InputState::new(window, cx).default_value(source_url.clone()));
        let operation_id = uuid::Uuid::new_v4();
        let control = DownloadResolutionControl::default()
            .with_host_cancellation(self.source_window_lifetime.subscribe());
        let engine = self.application.read(cx).engine.clone();
        let engine_generation = engine.session_generation();
        self.source_draft = Some(PausedUrlDraft {
            input: input.clone(),
            operation_id,
            expected_source_url: source_url.clone(),
            engine_generation,
            control: control.clone(),
            engine,
            was_failed,
            source_page_url: source_page_url.clone(),
            refreshed_context: None,
            captured_handoff: None,
            capture_notice: None,
            busy: false,
            error: None,
        });
        let register_app = self.application.downgrade();
        let register_view = cx.entity().downgrade();
        let register_window = window.window_handle();
        let task_id = self.task_id;
        cx.defer(move |cx| {
            let _ = register_app.update(cx, |app, _| {
                app.register_url_refresh_target(ActiveUrlRefreshTarget {
                    task_id,
                    operation_id,
                    expected_source_url: source_url,
                    window: register_window,
                    view: register_view,
                });
            });
        });
        self.resize_source_window(window, true);
        let weak = cx.entity().downgrade();
        let open_source_app = self.application.downgrade();
        window.defer(cx, move |window, cx| {
            if control.is_cancelled()
                || weak.upgrade().is_none_or(|view| {
                    view.read(cx)
                        .source_draft
                        .as_ref()
                        .is_none_or(|draft| draft.operation_id != operation_id)
                })
            {
                return;
            }
            window.open_dialog(cx, move |dialog, _, cx| {
                let dialog = dialog.bg(crate::theme::overlay_background(cx));
                let Some(view) = weak.upgrade() else {
                    return dialog;
                };
                let Some(draft) = view
                    .read(cx)
                    .source_draft
                    .as_ref()
                    .filter(|draft| draft.operation_id == operation_id)
                else {
                    return dialog;
                };
                let input = draft.input.clone();
                let busy = draft.busy;
                let error = draft.error.clone();
                let was_failed = draft.was_failed;
                let has_source_page = draft.source_page_url.is_some();
                let capture_notice = draft.capture_notice.clone();
                let confirm = weak.clone();
                let decline = weak.clone();
                let close = weak.clone();
                let cancel_control = control.clone();
                let close_control = control.clone();
                let source_open_app = open_source_app.clone();
                let title = if was_failed {
                    "刷新下载链接"
                } else {
                    "更换下载链接"
                };
                let confirm_label = if was_failed {
                    "验证并继续下载"
                } else {
                    "验证并更换"
                };
                let description = if was_failed {
                    "打开来源页重新触发下载或复制新直链（此处会自动填入）。仅在校验通过且非网页时保留已下载区间并继续。"
                } else {
                    "仅在资源标识、总量和续传能力兼容时保留已下载区间。拒绝或取消会保留原链接和断点；不会自动从头下载。"
                };
                let busy_hint = if was_failed {
                    "正在验证新链接并准备续传…"
                } else {
                    "正在验证新链接；任务保持暂停。"
                };
                dialog
                    .title(title)
                    .width(px(408.0))
                    .margin_top(px(12.0))
                    .overlay_closable(false)
                    .child(
                        Form::vertical()
                            .child(
                                Field::new()
                                    .label("新下载链接")
                                    .description(description)
                                    .child(
                                        div()
                                            .debug_selector(|| "download-replace-url-input".into())
                                            .w_full()
                                            .min_w_0()
                                            .child(
                                                Input::new(&input)
                                                    .aria_label("新下载链接")
                                                    .disabled(busy),
                                            ),
                                    ),
                            )
                            .when(has_source_page || was_failed, |form| {
                                form.child(
                                    Field::new().child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(ordinary_rem(TEXT_LABEL))
                                                    .text_color(Theme::active(cx).text_secondary)
                                                    .child(if has_source_page {
                                                        "可先打开原页面重新点击下载，或直接复制新直链"
                                                    } else {
                                                        "重新复制新直链或由浏览器触发下载时会自动填入"
                                                    }),
                                            )
                                            .child(
                                                Button::new("download-replace-url-open-source")
                                                    .debug_selector(|| {
                                                        "download-replace-url-open-source".into()
                                                    })
                                                    .label("打开来源页")
                                                    .small()
                                                    .outline()
                                                    .disabled(busy)
                                                    .on_click(move |_, _, cx| {
                                                        let app = source_open_app.clone();
                                                        cx.defer(move |cx| {
                                                            let _ = app.update(cx, |app, cx| {
                                                                app.open_task_source_in_browser(
                                                                    task_id, cx,
                                                                );
                                                            });
                                                        });
                                                    }),
                                            ),
                                    ),
                                )
                            }),
                    )
                    .when_some(capture_notice, |dialog, notice| {
                        dialog.child(
                            div()
                                .debug_selector(|| "download-replace-url-captured".into())
                                .child(Alert::info("download-replace-url-captured", notice).small()),
                        )
                    })
                    .when(busy, |dialog| dialog.child(busy_hint))
                    .when_some(error, |dialog, error| {
                        dialog.child(
                            div()
                                .debug_selector(|| "download-replace-url-error".into())
                                .child(Alert::error("download-replace-url-error", error).small()),
                        )
                    })
                    .footer(
                        DialogFooter::new()
                            .child(DialogClose::new().trigger(|button| {
                                button
                                    .debug_selector(|| "download-replace-url-cancel".into())
                                    .label("取消")
                                    .outline()
                            }))
                            .child(DialogAction::new().child(
                                Button::new("download-replace-url-confirm")
                                    .debug_selector(|| "download-replace-url-confirm".into())
                                    .label(confirm_label)
                                    .primary()
                                    .disabled(busy)
                                    .on_click(|event, window, cx| {
                                        if event.is_keyboard() {
                                            window.dispatch_action(
                                                Box::new(gpui_kit::component::dialog::Confirm {
                                                    secondary: false,
                                                }),
                                                cx,
                                            );
                                        }
                                    }),
                            )),
                    )
                    .on_ok(move |_, window, cx| {
                        let weak = confirm.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.submit_source_draft(operation_id, window, cx)
                            });
                        });
                        false
                    })
                    .on_cancel(move |_, window, cx| {
                        cancel_control.cancel();
                        Self::dismiss_source_draft(decline.clone(), operation_id, window, cx);
                        true
                    })
                    .on_close(move |_, window, cx| {
                        close_control.cancel();
                        Self::dismiss_source_draft(close.clone(), operation_id, window, cx);
                    })
            });
            input.read(cx).focus_handle(cx).focus(window, cx);
        });
        cx.notify();
    }

    fn dismiss_source_draft(
        weak: gpui_kit::WeakEntity<Self>,
        operation_id: uuid::Uuid,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.defer(cx, move |window, cx| {
            let _ = weak.update(cx, |view, cx| {
                if view
                    .source_draft
                    .as_ref()
                    .is_some_and(|draft| draft.operation_id == operation_id)
                {
                    if let Some(mut draft) = view.source_draft.take() {
                        draft.abort_captured_handoff("refresh_dialog_dismissed");
                    }
                    let app = view.application.downgrade();
                    cx.defer(move |cx| {
                        let _ = app.update(cx, |app, _| {
                            app.clear_url_refresh_target(operation_id);
                        });
                    });
                    view.resize_source_window(window, false);
                    cx.notify();
                }
            });
        });
    }

    fn resize_source_window(&self, window: &mut Window, editing: bool) {
        let target = if editing {
            let expanded = self.source_draft.as_ref().is_some_and(|draft| {
                draft.was_failed
                    || draft.source_page_url.is_some()
                    || draft.capture_notice.is_some()
            });
            size(
                px(TASK_WINDOW_WIDTH),
                px(if expanded { 448.0 } else { 400.0 }),
            )
        } else {
            download_task_window_size_for_details(
                self.snapshot
                    .as_ref()
                    .map_or(DownloadWindowPhase::Progress, |task| {
                        download_window_phase(task.task.status())
                    }),
                self.details_expanded,
            )
        };
        if self.native_window_handle == 0 {
            window.resize(target);
        } else {
            let scale = window.scale_factor();
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowBoundsCentered(
                    SetWindowBoundsCenteredCommand {
                        window_handle: self.native_window_handle,
                        width: (target.width.as_f32() * scale).round() as i32,
                        height: (target.height.as_f32() * scale).round() as i32,
                    },
                ));
        }
    }

    fn submit_source_draft(
        &mut self,
        operation_id: uuid::Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.source_draft.as_mut().filter(|draft| {
            draft.operation_id == operation_id && !draft.busy && !draft.control.is_cancelled()
        }) else {
            return;
        };
        let source_url = draft.input.read(cx).value().trim().to_owned();
        let Some(task) = self
            .snapshot
            .as_ref()
            .filter(|task| can_replace_task_url(task))
        else {
            return;
        };
        let mut candidate = task.task.request().clone();
        candidate.source_url = source_url.clone();
        if let Err(error) = candidate.validate() {
            draft.error = Some(humanize_download_fault(&error.to_string()));
            cx.notify();
            return;
        }
        let refreshed_context = draft.refreshed_context.clone();
        if source_url == draft.expected_source_url && refreshed_context.is_none() {
            draft.error = Some("请输入与原链接不同的新链接。".into());
            cx.notify();
            return;
        }
        let engine = self.application.read(cx).engine.clone();
        let expected_revision = match engine.paused_url_replacement_revision(self.task_id) {
            Ok(revision) => revision,
            Err(error) => {
                draft.error = Some(humanize_download_fault(&error.to_string()));
                cx.notify();
                return;
            }
        };
        let attempt_id = uuid::Uuid::new_v4();
        let command = DownloadPausedUrlReplacement {
            task_id: self.task_id,
            operation_id: attempt_id,
            generation: draft.engine_generation,
            expected_revision,
            expected_source_url: draft.expected_source_url.clone(),
            source_url,
            refreshed_context,
        };
        let control = draft.control.clone();
        let resume_after_commit = draft.was_failed;
        draft.busy = true;
        draft.error = None;
        let application = self.application.downgrade();
        let task_id = self.task_id;
        let window_generation = self.window_generation;
        let source_window = window.window_handle();
        let background = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let commit_engine = engine.clone();
            let result = background
                .spawn(async move {
                    engine.replace_paused_url_with_control(command, attempt_id, control)
                })
                .await;
            let succeeded = result.is_ok();
            let mut should_resume_directly = false;
            let _ = source_window.update(cx, |_, window, cx| {
                let finished = view
                    .update(cx, |view, cx| {
                        if view.window_generation != window_generation {
                            return false;
                        }
                        let Some(draft) = view
                            .source_draft
                            .as_mut()
                            .filter(|draft| draft.operation_id == operation_id)
                        else {
                            return false;
                        };
                        draft.busy = false;
                        match result {
                            Ok(()) => {
                                let captured = draft.captured_handoff.take();
                                view.source_draft = None;
                                if let Some(handoff) = captured {
                                    let _ = commit_engine
                                        .accept_controlled_handoff_for_existing_task(
                                            handoff.handoff_id,
                                            task_id,
                                            resume_after_commit,
                                        );
                                } else if resume_after_commit {
                                    should_resume_directly = true;
                                }
                                view.resize_source_window(window, false);
                                cx.notify();
                                true
                            }
                            Err(error) => {
                                draft.error = Some(match error {
                                    nxtools_download::DownloadEngineError::Http(
                                        nxtools_download::HttpDownloadError::UnexpectedWebPage,
                                    ) => "新链接返回了网页而非目标文件，请先在来源页完成登录或验证后重试。已保留原链接和断点。".into(),
                                    nxtools_download::DownloadEngineError::ResourceChanged(_) => {
                                        "无法证明是同一资源，或新链接不支持原区间续传。已保留原链接和断点。".into()
                                    }
                                    _ => humanize_download_fault(&error.to_string()),
                                });
                                cx.notify();
                                false
                            }
                        }
                    })
                    .unwrap_or(false);
                if finished {
                    window.close_dialog(cx);
                }
            });
            cx.update(|cx| {
                cx.defer(move |cx| {
                    let _ = application.update(cx, |app, cx| {
                        if succeeded {
                            app.clear_url_refresh_target(operation_id);
                        }
                        app.refresh(cx);
                        if should_resume_directly {
                            let _ = app.resume(task_id, cx);
                        }
                    });
                });
            });
        })
        .detach();
        cx.notify();
    }
}
