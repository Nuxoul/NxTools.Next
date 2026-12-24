//! Dedicated Remote ZIP HTTP Range preview window launched from `NewDownloadView`.

use gpui_kit::component::{
    alert::Alert, checkbox::Checkbox, scroll::Scrollbar, spinner::Spinner, tag::Tag,
};
use gpui_kit::{UniformListScrollHandle, uniform_list};
use nxtools_download::{RemoteZipEntry, RemoteZipPreview};

use super::new_download_view::NewDownloadView;
use super::*;

const REMOTE_ZIP_WINDOW_WIDTH: f32 = 600.0;
const REMOTE_ZIP_WINDOW_HEIGHT: f32 = 440.0;
const REMOTE_ZIP_MIN_ARCHIVE_BYTES: u64 = 22;
const REMOTE_ZIP_ROW_HEIGHT: f32 = 32.0;

fn has_zip_extension(candidate: &str) -> bool {
    let trimmed = candidate.trim();
    !trimmed.is_empty() && trimmed.to_ascii_lowercase().ends_with(".zip")
}

fn url_looks_like_zip(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.path_segments()?.next_back().map(has_zip_extension))
        .unwrap_or(false)
}

fn content_type_is_zip(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .is_some_and(|mime| {
            mime.eq_ignore_ascii_case("application/zip")
                || mime.eq_ignore_ascii_case("application/x-zip-compressed")
        })
}

/// Returns `true` when the confirmed probe represents a Range-capable remote `.zip`
/// that can be inspected via tail Range requests without downloading the whole archive.
pub(crate) fn can_preview_remote_zip(
    probe: &DownloadProbe,
    file_name: &str,
    is_blob: bool,
) -> bool {
    if is_blob || probe.media.is_some() || !probe.supports_ranges {
        return false;
    }
    if probe
        .total_bytes
        .is_none_or(|total| total < REMOTE_ZIP_MIN_ARCHIVE_BYTES)
    {
        return false;
    }
    let name_is_zip = if !file_name.trim().is_empty() {
        has_zip_extension(file_name)
    } else if let Some(probed_name) = probe.file_name.as_deref() {
        has_zip_extension(probed_name)
    } else {
        url_looks_like_zip(&probe.final_url)
    };
    name_is_zip || content_type_is_zip(probe.content_type.as_deref())
}

fn filter_visible_entries<'a>(
    entries: &'a [RemoteZipEntry],
    query: &str,
) -> Vec<&'a RemoteZipEntry> {
    let normalized = query.trim().to_ascii_lowercase();
    entries
        .iter()
        .filter(|entry| !entry.is_directory)
        .filter(|entry| {
            normalized.is_empty() || entry.path.to_ascii_lowercase().contains(&normalized)
        })
        .collect()
}

fn split_entry_dir_and_name(path: &str) -> (&str, &str) {
    match path.rsplit_once(['/', '\\']) {
        Some((dir, name)) if !name.is_empty() => (dir, name),
        _ => ("", path),
    }
}

fn selected_entry_stats(
    preview: &RemoteZipPreview,
    selected: &HashSet<String>,
) -> (usize, u64, u64) {
    let mut count = 0usize;
    let mut compressed = 0u64;
    let mut uncompressed = 0u64;
    for entry in &preview.entries {
        if entry.supported && selected.contains(&entry.path) {
            count += 1;
            compressed = compressed.saturating_add(entry.compressed_size);
            uncompressed = uncompressed.saturating_add(entry.uncompressed_size);
        }
    }
    (count, compressed, uncompressed)
}

pub(crate) struct RemoteZipPreviewWindow {
    theme: Theme,
    engine: DownloadEngine,
    owner: gpui_kit::WeakEntity<NewDownloadView>,
    owner_probe_generation: u64,
    request: DownloadRequest,
    probe: DownloadProbe,
    archive_name: String,
    loading: bool,
    preview: Option<RemoteZipPreview>,
    error: Option<String>,
    search: Entity<InputState>,
    last_filter_query: String,
    visible_indices: Vec<usize>,
    list_scroll: UniformListScrollHandle,
    selected: HashSet<String>,
    had_existing_selection: bool,
    probe_generation: u64,
    _search_subscription: Subscription,
}

impl RemoteZipPreviewWindow {
    #[allow(clippy::too_many_arguments)]
    fn new(
        engine: DownloadEngine,
        owner: gpui_kit::WeakEntity<NewDownloadView>,
        owner_probe_generation: u64,
        request: DownloadRequest,
        probe: DownloadProbe,
        archive_name: String,
        initial_selection: Option<&[String]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索包内文件名或路径…"));
        let search_subscription = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.rebuild_visible_indices(cx);
                this.list_scroll
                    .scroll_to_item(0, gpui_kit::ScrollStrategy::Top);
                cx.notify();
            }
        });
        let selected: HashSet<String> = initial_selection.into_iter().flatten().cloned().collect();
        let had_existing_selection = !selected.is_empty();
        let mut view = Self {
            theme: Theme::active(cx),
            engine,
            owner,
            owner_probe_generation,
            request,
            probe,
            archive_name,
            loading: true,
            preview: None,
            error: None,
            search,
            last_filter_query: String::new(),
            visible_indices: Vec::new(),
            list_scroll: UniformListScrollHandle::new(),
            selected,
            had_existing_selection,
            probe_generation: 0,
            _search_subscription: search_subscription,
        };
        view.start_probe(cx);
        view
    }

    fn start_probe(&mut self, cx: &mut Context<Self>) {
        self.probe_generation = self.probe_generation.wrapping_add(1).max(1);
        let generation = self.probe_generation;
        self.loading = true;
        self.error = None;
        let engine = self.engine.clone();
        let request = self.request.clone();
        let probe = self.probe.clone();
        let correlation_id = uuid::Uuid::new_v4();
        let background = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = background
                .spawn(async move {
                    engine.handle_command(DownloadCommandEnvelope {
                        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
                        request_id: correlation_id,
                        origin: RequestOrigin::Ui,
                        command: DownloadCommand::ProbeRemoteZip { request, probe },
                    })
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.probe_generation != generation {
                    return;
                }
                view.loading = false;
                match result.outcome {
                    DownloadCommandOutcome::RemoteZipPreview(preview) => {
                        let supported_paths: HashSet<String> = preview
                            .entries
                            .iter()
                            .filter(|entry| entry.supported)
                            .map(|entry| entry.path.clone())
                            .collect();
                        view.selected.retain(|path| supported_paths.contains(path));
                        view.preview = Some(*preview);
                        view.error = None;
                        view.rebuild_visible_indices(cx);
                    }
                    DownloadCommandOutcome::Rejected { fault } => {
                        view.error = Some(fault.message);
                    }
                    _ => {
                        view.error = Some("下载引擎返回了无效的 ZIP 预览结果".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rebuild_visible_indices(&mut self, cx: &App) {
        self.visible_indices.clear();
        let raw_query = self.search.read(cx).value().to_string();
        self.last_filter_query = raw_query.clone();
        let Some(preview) = self.preview.as_ref() else {
            return;
        };
        let normalized = raw_query.trim().to_ascii_lowercase();
        for (idx, entry) in preview.entries.iter().enumerate() {
            if entry.is_directory {
                continue;
            }
            if normalized.is_empty() || entry.path.to_ascii_lowercase().contains(&normalized) {
                self.visible_indices.push(idx);
            }
        }
    }

    fn toggle_path(&mut self, path: &str, checked: bool, cx: &mut Context<Self>) {
        if checked {
            self.selected.insert(path.to_owned());
        } else {
            self.selected.remove(path);
        }
        cx.notify();
    }

    fn select_all_visible(&mut self, query: &str, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.as_ref() else {
            return;
        };
        for entry in filter_visible_entries(&preview.entries, query) {
            if entry.supported {
                self.selected.insert(entry.path.clone());
            }
        }
        cx.notify();
    }

    fn invert_visible(&mut self, query: &str, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.as_ref() else {
            return;
        };
        for entry in filter_visible_entries(&preview.entries, query) {
            if !entry.supported {
                continue;
            }
            if !self.selected.remove(&entry.path) {
                self.selected.insert(entry.path.clone());
            }
        }
        cx.notify();
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selected.clear();
        cx.notify();
    }

    fn ordered_selected_paths(&self) -> Vec<String> {
        let Some(preview) = self.preview.as_ref() else {
            return Vec::new();
        };
        preview
            .entries
            .iter()
            .filter(|entry| entry.supported && self.selected.contains(&entry.path))
            .map(|entry| entry.path.clone())
            .collect()
    }

    fn commit_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.ordered_selected_paths();
        if chosen.is_empty() {
            return;
        }
        let owner = self.owner.clone();
        let owner_probe_generation = self.owner_probe_generation;
        cx.defer(move |cx| {
            let _ = owner.update(cx, |view, cx| {
                if view.probe_generation != owner_probe_generation {
                    return;
                }
                view.selected_remote_zip_entries = Some(chosen);
                cx.notify();
            });
        });
        window.remove_window();
    }

    fn restore_full_download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = self.owner.clone();
        let owner_probe_generation = self.owner_probe_generation;
        cx.defer(move |cx| {
            let _ = owner.update(cx, |view, cx| {
                if view.probe_generation != owner_probe_generation {
                    return;
                }
                view.selected_remote_zip_entries = None;
                cx.notify();
            });
        });
        window.remove_window();
    }
}

impl Render for RemoteZipPreviewWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::motion::observe_motion(window, cx);
        crate::theme::observe_theme(window, cx);
        self.theme = Theme::active(cx);
        let theme = self.theme;
        let query = self.search.read(cx).value().to_string();
        if self.last_filter_query != query {
            self.rebuild_visible_indices(cx);
        }
        let query_all = query.clone();
        let query_invert = query.clone();

        let (selected_count, selected_compressed, selected_uncompressed) =
            self.preview.as_ref().map_or((0, 0, 0), |preview| {
                selected_entry_stats(preview, &self.selected)
            });

        let total_files = self.preview.as_ref().map_or(0, |preview| {
            preview
                .entries
                .iter()
                .filter(|entry| !entry.is_directory)
                .count()
        });
        let zip64 = self.preview.as_ref().is_some_and(|preview| preview.zip64);

        let body = if self.loading {
            div()
                .debug_selector(|| "download-remote-zip-loading".into())
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(Spinner::new().color(theme.accent.into()))
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .text_color(theme.text_secondary)
                        .child("正在通过尾部 HTTP Range 读取远端 ZIP 目录…"),
                )
                .into_any_element()
        } else if let Some(error) = self.error.clone() {
            div()
                .debug_selector(|| "download-remote-zip-error".into())
                .flex_1()
                .min_h_0()
                .w_full()
                .p_4()
                .flex()
                .flex_col()
                .justify_center()
                .gap_3()
                .child(Alert::error("download-remote-zip-alert", error).small())
                .child(
                    div().flex().justify_end().child(
                        Button::new("download-remote-zip-retry")
                            .label("重新读取")
                            .outline()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.start_probe(cx))),
                    ),
                )
                .into_any_element()
        } else if self.preview.is_some() {
            let visible_count = self.visible_indices.len();
            let list_content = if visible_count == 0 {
                div()
                    .id("download-remote-zip-list")
                    .debug_selector(|| "download-remote-zip-list".into())
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .py_8()
                    .flex()
                    .justify_center()
                    .text_size(px(TEXT_LABEL))
                    .text_color(theme.text_muted)
                    .child("没有匹配的压缩包成员")
                    .into_any_element()
            } else {
                let list_scroll = self.list_scroll.clone();
                div()
                    .debug_selector(|| "download-remote-zip-list".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        uniform_list(
                            "download-remote-zip-list",
                            visible_count,
                            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                                let Some(preview) = this.preview.as_ref() else {
                                    return Vec::new();
                                };
                                let theme = this.theme;
                                let view_weak = cx.entity().downgrade();
                                range
                                    .filter_map(|visible_idx| {
                                        let entry_idx = *this.visible_indices.get(visible_idx)?;
                                        let entry = preview.entries.get(entry_idx)?;
                                        let path = entry.path.clone();
                                        let (dir_prefix, leaf_name) =
                                            split_entry_dir_and_name(&path);
                                        let dir_prefix = dir_prefix.to_owned();
                                        let leaf_name = leaf_name.to_owned();
                                        let checked = this.selected.contains(&path);
                                        let supported = entry.supported;
                                        let size_label =
                                            format_download_size(entry.uncompressed_size);
                                        let unsupported_reason = entry.unsupported_reason.clone();
                                        let toggle_path = path.clone();
                                        let view_weak = view_weak.clone();
                                        Some(
                                            div()
                                                .id(("download-remote-zip-row", entry_idx))
                                                .debug_selector(move || {
                                                    format!("download-remote-zip-row-{entry_idx}")
                                                })
                                                .w_full()
                                                .h(px(REMOTE_ZIP_ROW_HEIGHT))
                                                .min_w_0()
                                                .px_3()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_3()
                                                .border_b_1()
                                                .border_color(theme.border_subtle)
                                                .when(checked, |row| row.bg(theme.accent_soft))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .overflow_hidden()
                                                        .child(
                                                            Checkbox::new((
                                                                "download-remote-zip-entry",
                                                                entry_idx,
                                                            ))
                                                            .small()
                                                            .checked(checked)
                                                            .disabled(!supported)
                                                            .accessibility_label(path.clone())
                                                            .on_change(
                                                                move |next_checked, window, cx| {
                                                                    let next_checked =
                                                                        *next_checked;
                                                                    let toggle_path =
                                                                        toggle_path.clone();
                                                                    let view_weak =
                                                                        view_weak.clone();
                                                                    window.defer(cx, move |_, cx| {
                                                                        let _ = view_weak.update(
                                                                            cx,
                                                                            |view, cx| {
                                                                                view.toggle_path(
                                                                                    &toggle_path,
                                                                                    next_checked,
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        );
                                                                    });
                                                                },
                                                            ),
                                                        )
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .flex_1()
                                                                .flex()
                                                                .items_baseline()
                                                                .gap_1()
                                                                .overflow_hidden()
                                                                .child(
                                                                    div()
                                                                        .min_w_0()
                                                                        .truncate()
                                                                        .text_size(px(TEXT_BODY))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(if supported {
                                                                            theme.text
                                                                        } else {
                                                                            theme.text_muted
                                                                        })
                                                                        .child(leaf_name),
                                                                )
                                                                .when(
                                                                    !dir_prefix.is_empty(),
                                                                    |row| {
                                                                        row.child(
                                                                            div()
                                                                                .min_w_0()
                                                                                .truncate()
                                                                                .text_size(px(
                                                                                    TEXT_LABEL,
                                                                                ))
                                                                                .text_color(
                                                                                    theme
                                                                                        .text_muted,
                                                                                )
                                                                                .child(dir_prefix),
                                                                        )
                                                                    },
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .when_some(
                                                            unsupported_reason,
                                                            |row, reason| {
                                                                row.child(
                                                                    Tag::warning()
                                                                        .xsmall()
                                                                        .child(reason),
                                                                )
                                                            },
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(TEXT_LABEL))
                                                                .text_color(theme.text_secondary)
                                                                .child(size_label),
                                                        ),
                                                )
                                                .into_any_element(),
                                        )
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(&list_scroll)
                        .size_full(),
                    )
                    .child(Scrollbar::vertical(&list_scroll))
                    .into_any_element()
            };

            div()
                .debug_selector(|| "download-remote-zip-body".into())
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .flex_none()
                        .px_4()
                        .py_2()
                        .bg(theme.surface)
                        .border_b_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .debug_selector(|| "download-remote-zip-search".into())
                                .flex_1()
                                .min_w_0()
                                .child(
                                    Input::new(&self.search).small().aria_label("筛选 ZIP 成员"),
                                ),
                        )
                        .child(
                            Button::new("download-remote-zip-select-all")
                                .label("全选")
                                .outline()
                                .xsmall()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_all_visible(&query_all, cx);
                                })),
                        )
                        .child(
                            Button::new("download-remote-zip-invert")
                                .label("反选")
                                .outline()
                                .xsmall()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.invert_visible(&query_invert, cx);
                                })),
                        )
                        .child(
                            Button::new("download-remote-zip-clear")
                                .label("清空")
                                .outline()
                                .xsmall()
                                .on_click(cx.listener(|this, _, _, cx| this.clear_selection(cx))),
                        )
                        .when(zip64, |bar| {
                            bar.child(Tag::secondary().xsmall().child("ZIP64"))
                        }),
                )
                .child(list_content)
                .into_any_element()
        } else {
            div().flex_1().into_any_element()
        };

        let footer_summary = self.preview.as_ref().map_or_else(
            || self.archive_name.clone(),
            |preview| {
                format!(
                    "已选 {selected_count} / {total_files} 项 · 传输 {} · 解压 {} · 预览耗 {}",
                    format_download_size(selected_compressed),
                    format_download_size(selected_uncompressed),
                    format_download_size(preview.bytes_fetched),
                )
            },
        );
        let confirm_label = if selected_count > 0 {
            format!("确认选择 ({selected_count})")
        } else {
            "确认选择".to_owned()
        };

        div()
            .id("download-remote-zip-window-root")
            .debug_selector(|| "download-remote-zip-window-root".into())
            .size_full()
            .bg(theme.canvas)
            .text_color(theme.text)
            .flex()
            .flex_col()
            .child(crate::ui::components::titlebar::client_titlebar(
                theme,
                "download-remote-zip-titlebar",
                "download-remote-zip-close",
                "远程 ZIP 成员预览",
                |_, window, _| window.remove_window(),
            ))
            .child(body)
            .child(
                div()
                    .debug_selector(|| "download-remote-zip-footer".into())
                    .h(px(48.0))
                    .flex_none()
                    .px_4()
                    .bg(theme.surface)
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "download-remote-zip-summary".into())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_LABEL))
                            .text_color(theme.text_secondary)
                            .child(footer_summary),
                    )
                    .when(self.had_existing_selection, |footer| {
                        footer.child(
                            Button::new("download-remote-zip-restore-full")
                                .label("恢复完整包")
                                .outline()
                                .small()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.restore_full_download(window, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("download-remote-zip-cancel")
                            .debug_selector(|| "download-remote-zip-cancel".into())
                            .label("取消")
                            .outline()
                            .small()
                            .on_click(|_, window, _| window.remove_window()),
                    )
                    .child(
                        Button::new("download-remote-zip-confirm")
                            .debug_selector(|| "download-remote-zip-confirm".into())
                            .label(confirm_label)
                            .primary()
                            .small()
                            .disabled(self.loading || selected_count == 0)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit_selection(window, cx);
                            })),
                    ),
            )
    }
}

pub(crate) fn open_remote_zip_preview_dialog(
    view: &mut NewDownloadView,
    _window: &mut Window,
    cx: &mut Context<NewDownloadView>,
) {
    if view.submitting || view.probing {
        return;
    }
    let (Some(request), Some(probe)) = (view.confirmed_request.clone(), view.probe.clone()) else {
        return;
    };
    let current_file_name = view.file_name.read(cx).value().to_string();
    if !can_preview_remote_zip(&probe, &current_file_name, view.external_blob.is_some()) {
        return;
    }
    let archive_name = if !current_file_name.trim().is_empty() {
        current_file_name
    } else {
        probe
            .file_name
            .clone()
            .unwrap_or_else(|| "archive.zip".to_owned())
    };
    let initial_selection = view.selected_remote_zip_entries.clone();
    let owner_probe_generation = view.probe_generation;
    view.close_remote_zip_preview_window(cx);
    let application = view.application.clone();
    let engine = application.read(cx).engine.clone();
    let owner = cx.entity().downgrade();

    cx.defer(move |cx| {
        let still_current = owner
            .read_with(cx, |view, _| {
                view.probe_generation == owner_probe_generation
            })
            .unwrap_or(false);
        if !still_current {
            return;
        }
        let window_size = size(px(REMOTE_ZIP_WINDOW_WIDTH), px(REMOTE_ZIP_WINDOW_HEIGHT));
        let placement = crate::ui::monitor_placement::active_monitor_placement(cx);
        let bounds = WindowBounds::Windowed(placement.centered(window_size));
        let options = WindowOptions {
            window_bounds: Some(bounds),
            display_id: placement.display_id,
            titlebar: None,
            focus: false,
            show: false,
            kind: WindowKind::Normal,
            is_movable: true,
            is_resizable: true,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            window_min_size: Some(size(px(480.0), px(340.0))),
            app_id: Some("NxTools.RemoteZipPreview".into()),
            tabbing_identifier: None,
            ..Default::default()
        };
        let owner_for_window = owner.clone();
        let owner_for_close = owner.clone();
        match cx.open_window(options, move |window, cx| {
            window.set_window_title("远程 ZIP 成员预览");
            let closing_window = window.window_handle();
            window.on_window_should_close(cx, move |_, cx| {
                let owner_for_close = owner_for_close.clone();
                cx.defer(move |cx| {
                    let _ = owner_for_close.update(cx, |view, _| {
                        if view.remote_zip_preview_window == Some(closing_window) {
                            view.remote_zip_preview_window = None;
                        }
                    });
                });
                true
            });
            let preview_view = cx.new(|cx| {
                RemoteZipPreviewWindow::new(
                    engine,
                    owner_for_window,
                    owner_probe_generation,
                    request,
                    probe,
                    archive_name,
                    initial_selection.as_deref(),
                    window,
                    cx,
                )
            });
            cx.new(|cx| Root::new(preview_view, window, cx))
        }) {
            Ok(opened) => {
                let opened_any: gpui_kit::AnyWindowHandle = opened.into();
                let mut keep = false;
                let _ = owner.update(cx, |view, _| {
                    if view.probe_generation == owner_probe_generation {
                        view.remote_zip_preview_window = Some(opened_any);
                        keep = true;
                    }
                });
                if !keep {
                    let _ = opened_any.update(cx, |_, window, _| window.remove_window());
                } else {
                    application.update(cx, |app, cx| {
                        app.prepare_remote_zip_material(
                            opened_any,
                            owner.clone(),
                            owner_probe_generation,
                            cx,
                        );
                    });
                }
            }
            Err(error) => {
                warn!(
                    event = "download.remote_zip.window_open_failed",
                    error = %error,
                    "failed to open remote ZIP preview window"
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext, TestAppContext, VisualTestContext};
    use nxtools_download::{DownloadMediaProbe, HlsProbe, ResourceValidator};

    fn sample_probe(url: &str, file_name: Option<&str>, supports_ranges: bool) -> DownloadProbe {
        DownloadProbe {
            final_url: url.into(),
            file_name: file_name.map(str::to_owned),
            total_bytes: Some(256 * 1024),
            supports_ranges,
            content_type: None,
            validator: ResourceValidator::default(),
            media: None,
            resolution: None,
            server_observation: None,
        }
    }

    #[test]
    fn p1_remote_zip_eligibility_and_entry_filtering_rules() {
        let zip_range = sample_probe("https://example.com/archive.zip", Some("archive.zip"), true);
        assert!(can_preview_remote_zip(&zip_range, "archive.zip", false));
        assert!(!can_preview_remote_zip(&zip_range, "archive.zip", true));

        let zip_no_range = sample_probe(
            "https://example.com/archive.zip",
            Some("archive.zip"),
            false,
        );
        assert!(!can_preview_remote_zip(&zip_no_range, "archive.zip", false));

        let non_zip_range = sample_probe("https://example.com/setup.bin", Some("setup.bin"), true);
        assert!(!can_preview_remote_zip(&non_zip_range, "setup.bin", false));

        let mut mime_zip = sample_probe("https://example.com/download?id=9", None, true);
        mime_zip.content_type = Some("application/zip; charset=binary".into());
        assert!(can_preview_remote_zip(&mime_zip, "", false));

        let mut hls_probe = zip_range.clone();
        hls_probe.media = Some(DownloadMediaProbe::Hls(HlsProbe {
            is_master: false,
            variants: Vec::new(),
            audio_tracks: Vec::new(),
        }));
        assert!(!can_preview_remote_zip(&hls_probe, "archive.zip", false));

        let entries = vec![
            RemoteZipEntry {
                path: "docs/".into(),
                compressed_size: 0,
                uncompressed_size: 0,
                compression_method: 0,
                crc32: 0,
                local_header_offset: 0,
                encrypted: false,
                is_directory: true,
                supported: false,
                unsupported_reason: Some("目录条目".into()),
            },
            RemoteZipEntry {
                path: "docs/readme.txt".into(),
                compressed_size: 10,
                uncompressed_size: 20,
                compression_method: 8,
                crc32: 1,
                local_header_offset: 30,
                encrypted: false,
                is_directory: false,
                supported: true,
                unsupported_reason: None,
            },
            RemoteZipEntry {
                path: "secret/locked.txt".into(),
                compressed_size: 10,
                uncompressed_size: 10,
                compression_method: 0,
                crc32: 2,
                local_header_offset: 60,
                encrypted: true,
                is_directory: false,
                supported: false,
                unsupported_reason: Some("暂不支持加密文件".into()),
            },
        ];
        assert_eq!(filter_visible_entries(&entries, "").len(), 2);
        assert_eq!(filter_visible_entries(&entries, "README").len(), 1);
        assert_eq!(
            split_entry_dir_and_name("nested/docs/readme.txt"),
            ("nested/docs", "readme.txt")
        );
    }

    #[gpui_kit::test]
    fn p1_remote_zip_preview_button_gates_on_range_capable_zip_in_new_download_view(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        let directory = tempfile::tempdir().expect("isolated zip preview fixture");
        let paths = directory.path().to_path_buf();
        let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
        let application = cx.update(|cx| {
            let notifications = cx.new(|_| NotificationCenter::default());
            cx.new(|cx| {
                DownloadApplication::new(
                    DownloadEngine::open_in_memory().expect("memory engine"),
                    Rc::new(platform),
                    notifications,
                    DownloadRuntimeContext {
                        fallback_default_directory: paths.clone(),
                        config: AppConfig::default(),
                        config_path: paths.join("config.json"),
                        log_directory: paths.clone(),
                        database_path: paths.join("download.sqlite3"),
                        ffmpeg_install_directory: paths.join("tools"),
                    },
                    cx,
                )
            })
        });
        let retained = Rc::new(RefCell::new(None));
        let slot = retained.clone();
        let app = application.clone();
        let (_, surface) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                NewDownloadView::new(
                    super::super::new_download_view::NewDownloadViewInit {
                        application: app,
                        default_directory: paths,
                        default_connection_limit: 4,
                        default_adaptive_segment_policy: Default::default(),
                        categories: DownloadSettings::default().categories,
                        initial_source: None,
                    },
                    window,
                    cx,
                )
            });
            *slot.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let handle = surface.update(|window, _| window.window_handle());
        let mut surface = VisualTestContext::from_window(handle, surface);
        surface.simulate_resize(super::super::new_download_view::new_download_window_size(
            true,
        ));
        let view = retained.borrow().clone().expect("view");

        // 1. Range-capable .zip -> shows preview button
        surface.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.url.update(cx, |input, cx| {
                    input.set_value("https://synthetic.invalid/bundle.zip", window, cx)
                });
                view.file_name
                    .update(cx, |input, cx| input.set_value("bundle.zip", window, cx));
                view.confirmed_request = Some(view.request(cx).expect("zip request"));
                view.probe = Some(sample_probe(
                    "https://synthetic.invalid/bundle.zip",
                    Some("bundle.zip"),
                    true,
                ));
                cx.notify();
            });
        });
        surface.refresh().expect("render range-capable zip");
        assert!(
            surface.debug_bounds("download-new-preview-zip").is_some(),
            "Range-capable .zip must render preview button"
        );

        // 2. Non-Range .zip -> hides preview button
        surface.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.probe = Some(sample_probe(
                    "https://synthetic.invalid/bundle.zip",
                    Some("bundle.zip"),
                    false,
                ));
                cx.notify();
            });
        });
        surface.refresh().expect("render non-range zip");
        assert!(
            surface.debug_bounds("download-new-preview-zip").is_none(),
            "non-Range .zip must not render preview button"
        );

        // 3. Ordinary non-ZIP binary with Range -> hides preview button
        surface.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.url.update(cx, |input, cx| {
                    input.set_value("https://synthetic.invalid/installer.bin", window, cx)
                });
                view.file_name
                    .update(cx, |input, cx| input.set_value("installer.bin", window, cx));
                view.probe = Some(sample_probe(
                    "https://synthetic.invalid/installer.bin",
                    Some("installer.bin"),
                    true,
                ));
                cx.notify();
            });
        });
        surface.refresh().expect("render ordinary binary");
        assert!(
            surface.debug_bounds("download-new-preview-zip").is_none(),
            "non-ZIP file must not render preview button"
        );
    }

    #[gpui_kit::test]
    fn p1_remote_zip_large_entry_list_virtualizes_and_toggles_selection(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        let directory = tempfile::tempdir().expect("isolated virtualized zip fixture");
        let paths = directory.path().to_path_buf();
        let engine = DownloadEngine::open_in_memory().expect("memory engine");
        let request = DownloadRequest {
            source_url: "https://synthetic.invalid/large.zip".into(),
            save_directory: paths,
            save_directory_explicit: false,
            file_name: Some("large.zip".into()),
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
            media: None,
            category_id: None,
            category_name: None,
            duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
        };
        let probe = sample_probe(
            "https://synthetic.invalid/large.zip",
            Some("large.zip"),
            true,
        );
        let entries: Vec<RemoteZipEntry> = (0..2_500)
            .map(|idx| RemoteZipEntry {
                path: format!("pkg/dir_{:02}/file_{idx:04}.bin", idx % 20),
                compressed_size: 512,
                uncompressed_size: 1024,
                compression_method: 8,
                crc32: idx as u32,
                local_header_offset: (idx as u64) * 600,
                encrypted: false,
                is_directory: false,
                supported: true,
                unsupported_reason: None,
            })
            .collect();
        let preview = RemoteZipPreview {
            final_url: "https://synthetic.invalid/large.zip".into(),
            total_archive_bytes: 2_500 * 600,
            validator: nxtools_download::ResourceValidator::default(),
            entries,
            zip64: true,
            bytes_fetched: 65_536,
        };
        let retained = Rc::new(RefCell::new(None));
        let slot = retained.clone();
        let (_, surface) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                let mut view = RemoteZipPreviewWindow::new(
                    engine,
                    gpui_kit::WeakEntity::new_invalid(),
                    0,
                    request,
                    probe,
                    "large.zip".into(),
                    None,
                    window,
                    cx,
                );
                // Replace async probe with deterministic 2,500-entry preview.
                view.probe_generation = view.probe_generation.wrapping_add(1).max(1);
                view.loading = false;
                view.preview = Some(preview);
                view.rebuild_visible_indices(cx);
                view
            });
            *slot.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let handle = surface.update(|window, _| window.window_handle());
        let mut surface = VisualTestContext::from_window(handle, surface);
        surface.simulate_resize(size(
            px(REMOTE_ZIP_WINDOW_WIDTH),
            px(REMOTE_ZIP_WINDOW_HEIGHT),
        ));
        surface
            .refresh()
            .expect("render virtualized 2500-entry remote zip list");
        surface.run_until_parked();

        assert!(
            surface.debug_bounds("download-remote-zip-row-0").is_some(),
            "top virtualized row must be painted"
        );
        assert!(
            surface
                .debug_bounds("download-remote-zip-row-2499")
                .is_none(),
            "off-screen tail row must not be mounted in virtualized uniform_list"
        );

        let view = retained.borrow().clone().expect("view");
        let search = view.read_with(&surface, |view, _| view.search.clone());
        surface.update(|window, cx| {
            search.update(cx, |input, cx| {
                input.set_value("file_2499", window, cx);
            });
        });
        surface.refresh().expect("render filtered tail row");
        surface.run_until_parked();
        assert_eq!(
            view.read_with(&surface, |view, _| view.visible_indices.clone()),
            vec![2499],
            "filtering must narrow visible_indices to the matching tail row"
        );
        assert!(
            surface
                .debug_bounds("download-remote-zip-row-2499")
                .is_some(),
            "filtering must reveal matching tail row"
        );
        surface.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.toggle_path("pkg/dir_19/file_2499.bin", true, cx);
            });
        });
        assert_eq!(
            view.read_with(&surface, |view, _| view.ordered_selected_paths()),
            vec!["pkg/dir_19/file_2499.bin".to_owned()]
        );
    }

    #[gpui_kit::test]
    fn audit3_remote_zip_preview_probe_generation_guard_closes_and_ignores_stale_commits(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        let directory = tempfile::tempdir().expect("isolated remote zip guard fixture");
        let paths = directory.path().to_path_buf();
        let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
        let application = cx.update(|cx| {
            let notifications = cx.new(|_| NotificationCenter::default());
            cx.new(|cx| {
                DownloadApplication::new(
                    DownloadEngine::open_in_memory().expect("memory engine"),
                    Rc::new(platform),
                    notifications,
                    DownloadRuntimeContext {
                        fallback_default_directory: paths.clone(),
                        config: AppConfig::default(),
                        config_path: paths.join("config.json"),
                        log_directory: paths.clone(),
                        database_path: paths.join("download.sqlite3"),
                        ffmpeg_install_directory: paths.join("tools"),
                    },
                    cx,
                )
            })
        });
        let retained = Rc::new(RefCell::new(None));
        let slot = retained.clone();
        let app = application.clone();
        let paths_for_view = paths.clone();
        let (_, surface) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                NewDownloadView::new(
                    super::super::new_download_view::NewDownloadViewInit {
                        application: app,
                        default_directory: paths_for_view,
                        default_connection_limit: 4,
                        default_adaptive_segment_policy: Default::default(),
                        categories: DownloadSettings::default().categories,
                        initial_source: None,
                    },
                    window,
                    cx,
                )
            });
            *slot.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let handle = surface.update(|window, _| window.window_handle());
        let mut surface = VisualTestContext::from_window(handle, surface);
        let owner_view = retained.borrow().clone().expect("owner NewDownloadView");

        // 1. Seed a confirmed Range-capable ZIP probe and open the remote ZIP preview window.
        let (request, probe, initial_gen) = surface.update(|window, cx| {
            owner_view.update(cx, |view, cx| {
                view.url.update(cx, |input, cx| {
                    input.set_value("https://synthetic.invalid/archive-a.zip", window, cx);
                });
                view.file_name.update(cx, |input, cx| {
                    input.set_value("archive-a.zip", window, cx);
                });
                let request = view.request(cx).expect("zip request");
                let probe = sample_probe(
                    "https://synthetic.invalid/archive-a.zip",
                    Some("archive-a.zip"),
                    true,
                );
                view.probe_generation = 7;
                view.confirmed_request = Some(request.clone());
                view.probe = Some(probe.clone());
                open_remote_zip_preview_dialog(view, window, cx);
                (request, probe, view.probe_generation)
            })
        });
        surface.run_until_parked();

        let opened_preview = owner_view
            .read_with(&surface, |view, _| view.remote_zip_preview_window)
            .expect("remote ZIP preview window must be tracked on owner");
        assert!(
            opened_preview.update(&mut surface, |_, _, _| ()).is_ok(),
            "remote ZIP preview window should be alive before parent re-probe"
        );

        // 2. Starting a new probe on parent must bump probe_generation and close stale preview window.
        surface.update(|window, cx| {
            owner_view.update(cx, |view, cx| {
                view.url.update(cx, |input, cx| {
                    input.set_value("https://synthetic.invalid/archive-b.zip", window, cx);
                });
                view.begin_probe(window, cx);
            });
        });
        surface.run_until_parked();

        assert!(
            owner_view.read_with(&surface, |view, _| view.probe_generation > initial_gen),
            "re-probing must advance probe_generation"
        );
        assert!(
            owner_view.read_with(&surface, |view, _| view.remote_zip_preview_window.is_none()),
            "re-probing must clear remote_zip_preview_window handle"
        );
        assert!(
            opened_preview.update(&mut surface, |_, _, _| ()).is_err(),
            "re-probing must close previously opened preview window"
        );

        // 3. Even if a stale preview instance still invokes commit_selection or restore_full_download,
        //    mismatched owner_probe_generation must block writing back to NewDownloadView.
        let engine = application.read_with(&surface, |app, _| app.engine.clone());
        let current_selection = vec!["fresh/keep.bin".to_owned()];
        surface.update(|_, cx| {
            owner_view.update(cx, |view, _| {
                view.selected_remote_zip_entries = Some(current_selection.clone());
            });
        });
        let stale_slot = Rc::new(RefCell::new(None));
        let stale_capture = Rc::clone(&stale_slot);
        let owner_weak = owner_view.downgrade();
        let (_, stale_surface) = surface.add_window_view(move |window, cx| {
            let preview_view = cx.new(|cx| {
                let mut preview_view = RemoteZipPreviewWindow::new(
                    engine,
                    owner_weak,
                    initial_gen,
                    request,
                    probe,
                    "archive-a.zip".into(),
                    None,
                    window,
                    cx,
                );
                preview_view.probe_generation =
                    preview_view.probe_generation.wrapping_add(1).max(1);
                preview_view.loading = false;
                preview_view.preview = Some(RemoteZipPreview {
                    final_url: "https://synthetic.invalid/archive-a.zip".into(),
                    total_archive_bytes: 1024,
                    validator: nxtools_download::ResourceValidator::default(),
                    entries: vec![RemoteZipEntry {
                        path: "stale/wrong.bin".into(),
                        compressed_size: 16,
                        uncompressed_size: 32,
                        compression_method: 8,
                        crc32: 1,
                        local_header_offset: 0,
                        encrypted: false,
                        is_directory: false,
                        supported: true,
                        unsupported_reason: None,
                    }],
                    zip64: false,
                    bytes_fetched: 128,
                });
                preview_view.selected.insert("stale/wrong.bin".into());
                preview_view
            });
            *stale_capture.borrow_mut() = Some(preview_view.clone());
            Root::new(preview_view, window, cx)
        });
        let stale_view = stale_slot.borrow().clone().expect("stale preview view");
        stale_surface.update(|window, cx| {
            stale_view.update(cx, |view, cx| {
                view.commit_selection(window, cx);
                view.restore_full_download(window, cx);
            });
        });
        stale_surface.run_until_parked();
        assert_eq!(
            owner_view.read_with(stale_surface, |view, _| view
                .selected_remote_zip_entries
                .clone()),
            Some(current_selection),
            "stale RemoteZipPreviewWindow must not overwrite or clear newer selection"
        );
    }
}
