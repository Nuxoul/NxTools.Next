//! Multi-link batch import dialog window for DownloadApplication (R8).
use super::batch_submission::{
    ActiveBatchImport, BatchItem, BatchResult, BatchSubmission, BatchUpdate,
};
use super::clipboard_prefill::{MAX_BATCH_IMPORT_URLS, extract_download_urls};
use super::*;
use crate::ui::metrics::ordinary_rem;
use gpui_kit::SharedString;
use gpui_kit::component::{
    alert::Alert,
    checkbox::Checkbox,
    dialog::DialogFooter,
    menu::{DropdownMenu, PopupMenuItem},
    tag::Tag,
};
use nxtools_protocol::PickDownloadLinksImportPathCommand;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

pub(crate) const BATCH_IMPORT_WINDOW_WIDTH: f32 = 640.0;
pub(crate) const BATCH_IMPORT_WINDOW_HEIGHT: f32 = 540.0;
const MAX_BATCH_IMPORT_FILE_BYTES: u64 = clipboard_prefill::MAX_DOWNLOAD_INTAKE_BYTES as u64;

pub(crate) struct BatchImportDialogInit {
    pub(crate) application: Entity<DownloadApplication>,
    pub(crate) default_directory: PathBuf,
    pub(crate) default_connection_limit: u16,
    pub(crate) default_adaptive_segment_policy: nxtools_download::DownloadAdaptiveSegmentPolicy,
    pub(crate) categories: Vec<DownloadCategorySettings>,
    pub(crate) initial_urls: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BatchImportUrlEntry {
    pub(crate) url: String,
    pub(crate) selected: bool,
    pub(super) failure: Option<(DownloadSubmitMode, String)>,
}

struct ImportProgress {
    id: Uuid,
    stop: Arc<AtomicBool>,
    processed: usize,
    total: usize,
}

impl Drop for ImportProgress {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub(crate) fn read_batch_import_text_file(path: &Path) -> Result<String, String> {
    let metadata =
        std::fs::metadata(path).map_err(|error| format!("无法读取所选文本文件：{error}"))?;
    if !metadata.is_file() {
        return Err("所选路径不是有效的文本文件。".into());
    }
    if metadata.len() > MAX_BATCH_IMPORT_FILE_BYTES {
        return Err("所选文件超过 2 MiB 限制，请拆分后再导入。".into());
    }
    let bytes = std::fs::read(path).map_err(|error| format!("读取导入文件失败：{error}"))?;
    String::from_utf8(bytes).map_err(|_| "导入文件必须是有效的 UTF-8 文本格式。".into())
}

pub(super) struct PendingBatchImportFilePicker {
    pub(super) correlation_id: uuid::Uuid,
    pub(super) started_at: Instant,
    pub(super) window: AnyWindowHandle,
    pub(super) view: gpui_kit::WeakEntity<BatchImportDialogView>,
}

pub(super) struct PendingBatchImportDirPicker {
    pub(super) correlation_id: uuid::Uuid,
    pub(super) started_at: Instant,
    pub(super) window: AnyWindowHandle,
    pub(super) view: gpui_kit::WeakEntity<BatchImportDialogView>,
}

pub(crate) struct BatchImportDialogView {
    pub(crate) theme: Theme,
    pub(crate) application: Entity<DownloadApplication>,
    pub(crate) raw_input: Entity<TextareaState>,
    _raw_subscription: Subscription,
    pub(crate) entries: Vec<BatchImportUrlEntry>,
    pub(super) page: usize,
    accepted: HashSet<String>,
    submission_keys: HashMap<String, Uuid>,
    progress: Option<ImportProgress>,
    pub(crate) directory: Entity<InputState>,
    pub(crate) save_directory_explicit: bool,
    _directory_subscription: Subscription,
    pub(crate) categories: Vec<DownloadCategorySettings>,
    pub(crate) selected_category_id: Option<String>,
    pub(crate) default_connection_limit: u16,
    pub(crate) default_adaptive_segment_policy: nxtools_download::DownloadAdaptiveSegmentPolicy,
    pub(crate) submitting: bool,
    pub(crate) error: Option<String>,
}

impl BatchImportDialogView {
    pub(crate) fn new(
        init: BatchImportDialogInit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_text = init.initial_urls.join("\n");
        let too_large = initial_text.len() as u64 > MAX_BATCH_IMPORT_FILE_BYTES;
        let entries = extract_download_urls(if too_large { "" } else { &initial_text })
            .into_iter()
            .map(|url| BatchImportUrlEntry {
                url,
                selected: true,
                failure: None,
            })
            .collect();

        let raw_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .soft_wrap(true)
                .default_value(initial_text)
                .placeholder(
                    "每行粘贴一个链接，或粘贴包含多个链接的文本（http/https/thunder/flashget/qqdl）",
                )
        });
        let raw_subscription = cx.subscribe(&raw_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.reparse_urls(cx);
            }
        });

        let default_dir = init.default_directory.to_string_lossy().into_owned();
        let directory = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(default_dir)
                .placeholder("保存目录")
        });
        let directory_subscription = cx.subscribe(&directory, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.save_directory_explicit = true;
                if this.error.take().is_some() {
                    cx.notify();
                }
            }
        });

        Self {
            theme: Theme::zed_dark(),
            application: init.application,
            raw_input,
            _raw_subscription: raw_subscription,
            entries,
            page: 0,
            accepted: HashSet::new(),
            submission_keys: HashMap::new(),
            progress: None,
            directory,
            save_directory_explicit: false,
            _directory_subscription: directory_subscription,
            categories: init.categories,
            selected_category_id: None,
            default_connection_limit: init.default_connection_limit,
            default_adaptive_segment_policy: init.default_adaptive_segment_policy,
            submitting: false,
            error: too_large.then(|| "链接文本超过 2 MiB，请拆分后再导入。".into()),
        }
    }

    pub(crate) fn reparse_urls(&mut self, cx: &mut Context<Self>) {
        let text = self.raw_input.read(cx).value().to_string();
        if text.len() as u64 > MAX_BATCH_IMPORT_FILE_BYTES {
            self.entries.clear();
            self.page = 0;
            self.set_error("链接文本超过 2 MiB，请拆分后再导入。".into(), cx);
            return;
        }
        let mut previous: HashMap<_, _> = self
            .entries
            .drain(..)
            .map(|entry| (entry.url.clone(), entry))
            .collect();
        self.entries = extract_download_urls(&text)
            .into_iter()
            .filter(|url| !self.accepted.contains(url))
            .map(|url| {
                previous.remove(&url).unwrap_or(BatchImportUrlEntry {
                    url,
                    selected: true,
                    failure: None,
                })
            })
            .collect();
        self.clamp_page();
        self.error = None;
        cx.notify();
    }

    pub(crate) fn apply_imported_text(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if text.is_empty() {
            self.raw_input
                .update(cx, |input, cx| input.set_value(String::new(), window, cx));
            self.reparse_urls(cx);
            return true;
        }
        if text.len() as u64 > MAX_BATCH_IMPORT_FILE_BYTES {
            self.set_error("链接文本超过 2 MiB，请拆分后再导入。".into(), cx);
            return false;
        }
        self.append_urls(extract_download_urls(&text), window, cx)
    }

    fn append_urls(
        &mut self,
        mut urls: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if urls.is_empty() {
            self.set_error("文本中未检测到有效下载链接。".into(), cx);
            return false;
        }
        let existing: HashSet<_> = self
            .entries
            .iter()
            .map(|entry| entry.url.as_str())
            .collect();
        urls.retain(|url| !existing.contains(url.as_str()) && !self.accepted.contains(url));
        if urls.is_empty() {
            self.set_error("这些链接已在列表中或已提交。".into(), cx);
            return true;
        }
        let mut draft = self.raw_input.read(cx).value().to_string();
        if !draft.is_empty() {
            draft.push('\n');
        }
        draft.push_str(&urls.join("\n"));
        if draft.len() as u64 > MAX_BATCH_IMPORT_FILE_BYTES {
            self.set_error("合并后超过 2 MiB，请先处理当前列表再导入。".into(), cx);
            return false;
        }
        self.raw_input
            .update(cx, |input, cx| input.set_value(draft, window, cx));
        self.entries
            .extend(urls.into_iter().map(|url| BatchImportUrlEntry {
                url,
                selected: true,
                failure: None,
            }));
        self.error = None;
        cx.notify();
        true
    }

    fn clamp_page(&mut self) {
        self.page = self
            .page
            .min(self.entries.len().saturating_sub(1) / MAX_BATCH_IMPORT_URLS);
    }

    fn page_range(&self) -> std::ops::Range<usize> {
        let start = self.page * MAX_BATCH_IMPORT_URLS;
        start..(start + MAX_BATCH_IMPORT_URLS).min(self.entries.len())
    }

    pub(crate) fn apply_directory(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.directory
            .update(cx, |input, cx| input.set_value(path, window, cx));
        self.save_directory_explicit = true;
        self.error = None;
        cx.notify();
    }

    pub(crate) fn set_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message);
        cx.notify();
    }

    pub(crate) fn select_all(&mut self, selected: bool, cx: &mut Context<Self>) {
        let range = self.page_range();
        for entry in &mut self.entries[range] {
            entry.selected = selected;
        }
        self.error = None;
        cx.notify();
    }

    pub(crate) fn selected_urls(&self) -> Vec<String> {
        self.entries[self.page_range()]
            .iter()
            .filter(|entry| entry.selected)
            .map(|entry| entry.url.clone())
            .collect()
    }

    fn resolved_category(&self) -> (Option<String>, Option<String>) {
        let Some(selected_id) = self.selected_category_id.as_deref() else {
            return (None, None);
        };
        if let Some(category) = self
            .categories
            .iter()
            .find(|category| category.id.eq_ignore_ascii_case(selected_id))
        {
            (Some(category.id.clone()), Some(category.name.clone()))
        } else {
            (None, None)
        }
    }

    pub(crate) fn paste_from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.set_error("剪贴板中没有文本内容。".into(), cx);
            return;
        };
        if text.trim().is_empty() {
            self.set_error("剪贴板中没有文本内容。".into(), cx);
            return;
        }
        self.apply_imported_text(text, window, cx);
    }

    pub(crate) fn submit(
        &mut self,
        mode: DownloadSubmitMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let links = self
            .selected_urls()
            .into_iter()
            .map(|url| (url, mode))
            .collect();
        self.begin_submission(links, window, cx);
    }

    fn failures(&self) -> impl Iterator<Item = (String, DownloadSubmitMode)> + '_ {
        self.entries[self.page_range()].iter().filter_map(|entry| {
            entry
                .failure
                .as_ref()
                .map(|(mode, _)| (entry.url.clone(), *mode))
        })
    }

    pub(super) fn retry_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let failed = self.failures().collect();
        self.begin_submission(failed, window, cx);
    }

    pub(super) fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(progress) = &self.progress {
            progress.stop.store(true, Ordering::Release);
            info!(event = "download.batch_import.stop_requested", correlation_id = %progress.id,
                processed = progress.processed, total = progress.total);
            cx.notify();
        }
    }

    fn begin_submission(
        &mut self,
        urls: Vec<(String, DownloadSubmitMode)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.submitting {
            return;
        }
        if urls.is_empty() {
            self.set_error("请至少选择一条有效的下载链接。".into(), cx);
            return;
        }
        let directory = self.directory.read(cx).value().trim().to_owned();
        if directory.is_empty() {
            self.set_error("保存目录不能为空。".into(), cx);
            return;
        }
        let id = Uuid::new_v4();
        let stop = Arc::new(AtomicBool::new(false));
        let items: Vec<_> = urls
            .into_iter()
            .map(|(url, mode)| BatchItem {
                key: *self
                    .submission_keys
                    .entry(url.clone())
                    .or_insert_with(Uuid::new_v4),
                url,
                mode,
            })
            .collect();
        self.progress = Some(ImportProgress {
            id,
            stop: stop.clone(),
            processed: 0,
            total: items.len(),
        });
        let submission = BatchSubmission {
            id,
            items,
            directory: PathBuf::from(directory),
            explicit: self.save_directory_explicit,
            category: self.resolved_category(),
            connection_limit: self.default_connection_limit,
            policy: self.default_adaptive_segment_policy,
            stop,
        };
        self.submitting = true;
        self.error = None;
        cx.notify();

        let application = self.application.clone();
        let view = cx.entity().downgrade();
        let source_window = window.window_handle();
        cx.defer(move |cx| {
            if cx.windows().contains(&source_window) {
                application.update(cx, |app, cx| {
                    app.submit_batch_import(submission, source_window, view, cx);
                });
            }
        });
    }

    fn finish_submission(
        &mut self,
        id: Uuid,
        mut result: BatchResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .progress
            .as_ref()
            .is_none_or(|progress| progress.id != id)
        {
            return false;
        }
        self.progress = None;
        self.submitting = false;
        self.error = result.error.map(str::to_owned);
        if !result.accepted.is_empty() {
            self.entries
                .retain(|entry| !result.accepted.contains(&entry.url));
            self.submission_keys
                .retain(|url, _| !result.accepted.contains(url));
            self.accepted.extend(result.accepted);
            self.clamp_page();
            let remaining = self
                .entries
                .iter()
                .map(|entry| entry.url.as_str())
                .collect::<Vec<_>>();
            self.raw_input.update(cx, |input, cx| {
                input.set_value(remaining.join("\n"), window, cx)
            });
            if self.entries.is_empty() && self.error.is_none() {
                window.remove_window();
            }
        }
        for entry in &mut self.entries {
            if let Some(failure) = result.failed.remove(&entry.url) {
                entry.failure = Some(failure);
            }
        }
        cx.notify();
        true
    }
}

impl Render for BatchImportDialogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::motion::observe_motion(window, cx);
        crate::theme::observe_theme(window, cx);
        self.theme = Theme::active(cx);
        let theme = self.theme;

        let range = self.page_range();
        let total_count = range.len();
        let current = &self.entries[range.clone()];
        let selected_count = current.iter().filter(|entry| entry.selected).count();
        let failures = current
            .iter()
            .filter(|entry| entry.failure.is_some())
            .count();
        let pages = self.entries.len().div_ceil(MAX_BATCH_IMPORT_URLS);
        let raw_has_text = !self.raw_input.read(cx).value().trim().is_empty();
        let submitting = self.submitting;
        let category_label: SharedString = self
            .selected_category_id
            .as_deref()
            .and_then(|id| {
                self.categories
                    .iter()
                    .find(|category| category.id.eq_ignore_ascii_case(id))
                    .map(|category| category.name.clone())
            })
            .unwrap_or_else(|| "自动匹配".to_owned())
            .into();
        let categories = self.categories.clone();
        let selected_category_id = self.selected_category_id.clone();
        let category_view = cx.entity().downgrade();

        let status_tag = if total_count == 0 {
            Tag::secondary()
                .small()
                .child("未识别到链接")
                .into_any_element()
        } else {
            Tag::info()
                .small()
                .child(if pages > 1 {
                    format!(
                        "第 {}/{} 批 · 余 {} 条",
                        self.page + 1,
                        pages,
                        self.entries.len() - range.end
                    )
                } else {
                    format!("已识别 {total_count} 条")
                })
                .into_any_element()
        };

        let checklist = div()
            .id("download-batch-import-checklist")
            .debug_selector(|| "download-batch-import-checklist".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(RADIUS_CONTROL))
            .bg(theme.surface)
            .overflow_y_scrollbar()
            .flex()
            .flex_col()
            .when(self.entries.is_empty(), |list| {
                list.child(
                    div()
                        .size_full()
                        .min_h(px(116.0))
                        .px_4()
                        .py_4()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_1p5()
                        .child(
                            Icon::new(MaterialIcon::Download)
                                .size(px(20.0))
                                .text_color(theme.text_muted),
                        )
                        .child(
                            div()
                                .text_size(ordinary_rem(TEXT_BODY))
                                .line_height(ordinary_rem(LINE_HEIGHT_BODY))
                                .text_color(theme.text_secondary)
                                .child("在上方粘贴链接或导入文本后，可在此勾选要下载的项目"),
                        )
                        .child(
                            div()
                                .text_size(ordinary_rem(TEXT_LABEL))
                                .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                                .text_color(theme.text_muted)
                                .child("支持 http://、https://、thunder://、flashget://、qqdl://"),
                        ),
                )
            })
            .children(range.map(|index| {
                let entry = &self.entries[index];
                let checked = entry.selected;
                let file_name =
                    super::new_download_view::infer_fallback_file_name_from_url(&entry.url);
                let url_label: SharedString = entry.url.clone().into();
                div()
                    .w_full()
                    .flex_none()
                    .min_w_0()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .when(checked, |row| row.bg(theme.accent_soft))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Checkbox::new(("download-batch-url-item", index))
                            .small()
                            .checked(checked)
                            .disabled(submitting)
                            .accessibility_label(url_label.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(entry) = this.entries.get_mut(index) {
                                    entry.selected = !entry.selected;
                                    this.error = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(px(200.0))
                                    .truncate()
                                    .text_size(ordinary_rem(TEXT_BODY))
                                    .line_height(ordinary_rem(LINE_HEIGHT_BODY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if checked {
                                        theme.text
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(file_name),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(ordinary_rem(TEXT_LABEL))
                                    .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                                    .text_color(theme.text_muted)
                                    .child(url_label),
                            ),
                    )
                    .when_some(entry.failure.as_ref(), |row, (_, reason)| {
                        let reason = reason.clone();
                        row.child(
                            div()
                                .id(("batch-failure", index))
                                .max_w(px(180.0))
                                .truncate()
                                .text_size(ordinary_rem(TEXT_LABEL))
                                .text_color(theme.danger)
                                .child(format!("失败：{reason}"))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(reason.clone()).build(window, cx)
                                }),
                        )
                    })
            }));

        let category_control = Button::new("download-batch-category-trigger")
            .debug_selector(|| "download-batch-category-trigger".into())
            .w_full()
            .label(category_label)
            .dropdown_caret(true)
            .small()
            .outline()
            .disabled(submitting)
            .dropdown_menu(move |menu, _, _| {
                let auto_view = category_view.clone();
                let mut menu = menu.item(
                    PopupMenuItem::new("自动匹配")
                        .checked(selected_category_id.is_none())
                        .on_click(move |_, _, cx| {
                            let auto_view = auto_view.clone();
                            cx.defer(move |cx| {
                                let _ = auto_view.update(cx, |view, cx| {
                                    view.selected_category_id = None;
                                    cx.notify();
                                });
                            });
                        }),
                );
                for category in &categories {
                    let item_view = category_view.clone();
                    let category_id = category.id.clone();
                    let category_name = category.name.clone();
                    let category_dir = category.save_directory.clone();
                    let checked = selected_category_id
                        .as_deref()
                        .is_some_and(|selected| selected.eq_ignore_ascii_case(&category_id));
                    menu = menu.item(PopupMenuItem::new(category_name).checked(checked).on_click(
                        move |_, window, cx| {
                            let item_view = item_view.clone();
                            let category_id = category_id.clone();
                            let category_dir = category_dir.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = item_view.update(cx, |view, cx| {
                                    view.selected_category_id = Some(category_id);
                                    if !view.save_directory_explicit
                                        && !category_dir.trim().is_empty()
                                    {
                                        view.directory.update(cx, |input, cx| {
                                            input.set_value(category_dir, window, cx)
                                        });
                                    }
                                    cx.notify();
                                });
                            });
                        },
                    ));
                }
                menu
            });

        let body = div()
            .id("download-batch-import-body")
            .debug_selector(|| "download-batch-import-body".into())
            .size_full()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(ordinary_rem(TEXT_BODY))
                                            .line_height(ordinary_rem(LINE_HEIGHT_BODY))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                            .child("下载链接"),
                                    )
                                    .child(
                                        div()
                                            .debug_selector(|| {
                                                "download-batch-import-count-tag".into()
                                            })
                                            .child(status_tag),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Button::new("download-batch-import-paste")
                                            .debug_selector(|| "download-batch-import-paste".into())
                                            .outline()
                                            .small()
                                            .icon(Icon::new(MaterialIcon::ContentPaste))
                                            .label("读取剪贴板")
                                            .disabled(submitting)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.paste_from_clipboard(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("download-batch-import-file")
                                            .debug_selector(|| "download-batch-import-file".into())
                                            .outline()
                                            .small()
                                            .icon(Icon::new(MaterialIcon::Folder))
                                            .label("从文本导入…")
                                            .disabled(submitting)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let application = this.application.clone();
                                                let source_window = window.window_handle();
                                                let view = cx.entity().downgrade();
                                                cx.defer(move |cx| {
                                                    application.update(cx, |app, cx| {
                                                        app.request_batch_import_file(
                                                            source_window,
                                                            view,
                                                            cx,
                                                        );
                                                    });
                                                });
                                            })),
                                    )
                                    .when(raw_has_text, |row| {
                                        row.child(
                                            Button::new("download-batch-import-clear")
                                                .ghost()
                                                .small()
                                                .label("清空")
                                                .disabled(submitting)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.apply_imported_text(
                                                        String::new(),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .debug_selector(|| "download-batch-import-textarea".into())
                            .child(
                                Textarea::new(&self.raw_input)
                                    .small()
                                    .disabled(submitting)
                                    .aria_label("批量下载链接输入")
                                    .h(px(if self.error.is_some() { 60.0 } else { 92.0 })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(ordinary_rem(TEXT_BODY))
                                            .line_height(ordinary_rem(LINE_HEIGHT_BODY))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                            .child(if failures > 0 {
                                                format!("失败 {failures}")
                                            } else {
                                                "待导入列表".into()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(ordinary_rem(TEXT_LABEL))
                                            .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                                            .text_color(theme.text_muted)
                                            .child(format!("已选 {selected_count}/{total_count}")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(failures > 0, |row| {
                                        row.child(
                                            Button::new("download-batch-copy-failed")
                                                .debug_selector(|| {
                                                    "download-batch-copy-failed".into()
                                                })
                                                .outline()
                                                .xsmall()
                                                .label("复制失败链接")
                                                .disabled(submitting)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    let links = this
                                                        .failures()
                                                        .map(|(url, _)| url)
                                                        .collect::<Vec<_>>();
                                                    cx.write_to_clipboard(
                                                        gpui_kit::ClipboardItem::new_string(
                                                            links.join("\n"),
                                                        ),
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new("download-batch-retry-failed")
                                                .debug_selector(|| {
                                                    "download-batch-retry-failed".into()
                                                })
                                                .outline()
                                                .xsmall()
                                                .label("重试失败项")
                                                .disabled(submitting)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.retry_failed(window, cx)
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("download-batch-select-all")
                                            .outline()
                                            .xsmall()
                                            .label("全选")
                                            .disabled(submitting || total_count == 0)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.select_all(true, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("download-batch-select-none")
                                            .outline()
                                            .xsmall()
                                            .label("全不选")
                                            .disabled(submitting || total_count == 0)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.select_all(false, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(checklist),
            )
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .items_end()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(ordinary_rem(TEXT_LABEL))
                                    .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                                    .text_color(theme.text_secondary)
                                    .child("保存目录"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .debug_selector(|| {
                                                "download-batch-import-directory".into()
                                            })
                                            .child(
                                                Input::new(&self.directory)
                                                    .small()
                                                    .aria_label("保存目录")
                                                    .disabled(submitting),
                                            ),
                                    )
                                    .child(
                                        Button::new("download-batch-pick-directory")
                                            .small()
                                            .icon(Icon::new(MaterialIcon::Folder))
                                            .outline()
                                            .tooltip("选择保存目录…")
                                            .accessibility_label("选择保存目录…")
                                            .disabled(submitting)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let application = this.application.clone();
                                                let source_window = window.window_handle();
                                                let current_dir =
                                                    this.directory.read(cx).value().to_string();
                                                let view = cx.entity().downgrade();
                                                cx.defer(move |cx| {
                                                    application.update(cx, |app, cx| {
                                                        app.request_batch_import_directory(
                                                            source_window,
                                                            view,
                                                            current_dir,
                                                            cx,
                                                        );
                                                    });
                                                });
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(164.0))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(ordinary_rem(TEXT_LABEL))
                                    .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                                    .text_color(theme.text_secondary)
                                    .child("分类"),
                            )
                            .child(category_control),
                    ),
            )
            .when_some(self.error.clone(), |body, error| {
                body.child(
                    div()
                        .flex_none()
                        .debug_selector(|| "download-batch-import-error".into())
                        .child(Alert::error("download-batch-import-error", error).small()),
                )
            })
            .into_any_element();

        let stopping = self
            .progress
            .as_ref()
            .is_some_and(|p| p.stop.load(Ordering::Acquire));
        let footer_summary = if let Some(progress) = &self.progress {
            let state = if stopping {
                "正在停止"
            } else {
                "正在提交"
            };
            format!("{state} {}/{}", progress.processed, progress.total)
        } else if pages > 1 {
            format!("待处理 {} 条", self.entries.len())
        } else if selected_count > 0 {
            format!("准备导入 {selected_count} 个下载任务")
        } else {
            "添加并勾选至少 1 条链接后即可导入".to_owned()
        };
        let footer = dialog_footer(
            DialogFooter::new()
                .size_full()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(ordinary_rem(TEXT_LABEL))
                        .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                        .text_color(theme.text_muted)
                        .child(footer_summary),
                )
                .when(pages > 1 && !submitting, |footer| {
                    footer
                        .child(
                            Button::new("download-batch-previous")
                                .outline()
                                .xsmall()
                                .label("上一批")
                                .disabled(self.page == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.page = this.page.saturating_sub(1);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("download-batch-next")
                                .outline()
                                .xsmall()
                                .label("下一批")
                                .disabled(self.page + 1 == pages)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.page += 1;
                                    this.clamp_page();
                                    cx.notify();
                                })),
                        )
                })
                .child(
                    action_button("download-batch-import-queue", "添加到队列")
                        .debug_selector(|| "download-batch-import-queue".into())
                        .outline()
                        .disabled(submitting || selected_count == 0)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit(DownloadSubmitMode::QueueOnly, window, cx);
                        })),
                )
                .child(
                    crate::ui::components::action::primary_action_button(
                        "download-batch-import-start",
                        "立即下载",
                        "立即下载",
                        theme,
                        submitting || selected_count == 0,
                        cx,
                    )
                    .debug_selector(|| "download-batch-import-start".into())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit(DownloadSubmitMode::StartNow, window, cx);
                    })),
                )
                .when_else(
                    submitting,
                    |footer| {
                        footer.child(
                            Button::new("download-batch-stop")
                                .outline()
                                .small()
                                .debug_selector(|| "download-batch-stop".into())
                                .label("停止提交")
                                .disabled(stopping)
                                .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                        )
                    },
                    |footer| {
                        footer.child(
                            action_button("download-batch-import-cancel", "取消")
                                .ghost()
                                .on_click(|_, window, _| window.remove_window()),
                        )
                    },
                )
                .into_any_element(),
        );

        let titlebar = crate::ui::components::titlebar::client_titlebar(
            theme,
            "download-batch-import-titlebar",
            "download-batch-import-close",
            "批量导入下载",
            cx.listener(|this, _, window, cx| {
                this.stop(cx);
                window.remove_window();
            }),
        );

        dialog_shell(
            theme,
            DialogShellIds {
                root: "download-batch-import-root",
                titlebar: "download-batch-import-titlebar-slot",
                body: "download-batch-import-body-slot",
                footer: "download-batch-import-footer",
            },
            titlebar,
            body,
            footer,
        )
    }
}

impl DownloadApplication {
    pub(crate) fn open_batch_import_window(
        &mut self,
        initial_urls: Vec<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(window) = self.batch_import_window
            && cx.windows().contains(&window)
        {
            let merged = if initial_urls.is_empty() {
                true
            } else if let Some(view) = self.batch_import_view.as_ref().and_then(|w| w.upgrade()) {
                let text = initial_urls.join("\n");
                window
                    .update(cx, |_, window, cx| {
                        view.update(cx, |view, cx| view.apply_imported_text(text, window, cx))
                    })
                    .unwrap_or(false)
            } else {
                false
            };
            self.prepare_batch_import_material(window, false, cx);
            return merged;
        }
        self.batch_import_window = None;
        self.batch_import_view = None;

        let application = cx.entity();
        let init = BatchImportDialogInit {
            application: application.clone(),
            default_directory: self.default_directory.clone(),
            default_connection_limit: self.default_connection_limit(),
            default_adaptive_segment_policy: self.default_adaptive_segment_policy(),
            categories: self.config.download.categories.clone(),
            initial_urls,
        };
        let window_size = size(
            px(BATCH_IMPORT_WINDOW_WIDTH),
            px(BATCH_IMPORT_WINDOW_HEIGHT),
        );
        let placement = crate::ui::monitor_placement::active_monitor_placement(cx);
        let window_bounds = WindowBounds::Windowed(placement.centered(window_size));
        let opened_view = Rc::new(RefCell::new(None));
        let capture_view = Rc::clone(&opened_view);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(window_bounds),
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
                window_min_size: Some(size(px(560.0), px(460.0))),
                app_id: Some("NxTools.DownloadBatchImport".into()),
                tabbing_identifier: None,
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("批量导入下载 — NxTools");
                let close_application = application.clone();
                let closing_window = window.window_handle();
                let view = cx.new(|cx| BatchImportDialogView::new(init, window, cx));
                let closing_view = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    let _ = closing_view.update(cx, |view, cx| view.stop(cx));
                    let application = close_application.clone();
                    cx.defer(move |cx| {
                        application.update(cx, |app, _| {
                            if app.batch_import_window == Some(closing_window) {
                                app.batch_import_window = None;
                                app.batch_import_view = None;
                            }
                        });
                    });
                    true
                });
                *capture_view.borrow_mut() = Some(view.downgrade());
                cx.new(|cx| Root::new(view, window, cx))
            },
        );
        match opened {
            Ok(window) => {
                let handle: AnyWindowHandle = window.into();
                self.batch_import_window = Some(handle);
                self.batch_import_view = opened_view.borrow_mut().take();
                self.prepare_batch_import_material(handle, true, cx);
                true
            }
            Err(error) => {
                warn!(%error, "could not open download batch import dialog");
                self.notifications.update(cx, |notifications, cx| {
                    notifications.show_error(
                        format!("download-batch-import-{}", uuid::Uuid::new_v4()),
                        "无法打开批量导入窗口",
                        error.to_string(),
                        cx,
                    );
                });
                false
            }
        }
    }

    pub(crate) fn request_batch_import_file(
        &mut self,
        window: AnyWindowHandle,
        view: gpui_kit::WeakEntity<BatchImportDialogView>,
        cx: &mut Context<Self>,
    ) {
        let correlation_id = uuid::Uuid::new_v4();
        let source_window_handle = window
            .update(cx, |_, window, _| {
                crate::ui::native_window_handle(window).unwrap_or_default()
            })
            .unwrap_or_default();
        let command =
            PlatformCommand::PickDownloadLinksImportPath(PickDownloadLinksImportPathCommand {
                source_window_handle,
                source_process_id: std::process::id(),
                current_directory: self.default_directory.to_string_lossy().into_owned(),
            });
        let started_at = Instant::now();
        match self
            .platform
            .send_command_with_id_correlated(command, correlation_id, correlation_id)
        {
            Ok(_) => {
                self.pending_batch_import_file_picker = Some(PendingBatchImportFilePicker {
                    correlation_id,
                    started_at,
                    window,
                    view,
                });
            }
            Err(error) => {
                warn!(
                    event = "download.batch_import.file_picker_failed",
                    %correlation_id,
                    %error,
                    "failed to dispatch batch import file picker"
                );
                cx.defer(move |cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.set_error("无法打开文件选择框，请确认平台组件已连接。".into(), cx);
                    });
                });
            }
        }
    }

    pub(super) fn handle_batch_import_file_picker_result(
        &mut self,
        correlation_id: uuid::Uuid,
        result: &PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pending) = self.pending_batch_import_file_picker.as_ref() else {
            return false;
        };
        if pending.correlation_id != correlation_id {
            return false;
        }
        let pending = self
            .pending_batch_import_file_picker
            .take()
            .expect("matched pending batch import file picker");
        let elapsed_ms = pending.started_at.elapsed().as_millis();
        if !result.success {
            warn!(
                event = "download.batch_import.file_picker_failed",
                %correlation_id,
                native_error_code = ?result.native_error_code,
                elapsed_ms,
                "batch import file picker failed"
            );
            let message = result
                .error
                .clone()
                .unwrap_or_else(|| "选择导入文件失败。".into());
            cx.defer(move |cx| {
                let _ = pending
                    .view
                    .update(cx, |view, cx| view.set_error(message, cx));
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
                event = "download.batch_import.file_picker_cancelled",
                %correlation_id,
                elapsed_ms,
                "batch import file picker cancelled"
            );
            return true;
        };
        let path = PathBuf::from(path);
        let background = cx.background_executor().clone();
        cx.spawn(async move |_, cx| {
            let content = background
                .spawn(async move {
                    read_batch_import_text_file(&path).map(|text| extract_download_urls(&text))
                })
                .await;
            let _ = pending.window.update(cx, |_, window, cx| {
                let _ = pending.view.update(cx, |view, cx| match content {
                    Ok(urls) => {
                        view.append_urls(urls, window, cx);
                    }
                    Err(message) => view.set_error(message, cx),
                });
            });
        })
        .detach();
        true
    }

    pub(crate) fn request_batch_import_directory(
        &mut self,
        window: AnyWindowHandle,
        view: gpui_kit::WeakEntity<BatchImportDialogView>,
        current_directory: String,
        cx: &mut Context<Self>,
    ) {
        let correlation_id = uuid::Uuid::new_v4();
        let source_window_handle = window
            .update(cx, |_, window, _| {
                crate::ui::native_window_handle(window).unwrap_or_default()
            })
            .unwrap_or_default();
        let command = PlatformCommand::PickDirectory(PickDirectoryCommand {
            current_directory,
            title: "选择批量下载保存目录".into(),
            source_window_handle,
            source_process_id: std::process::id(),
        });
        let started_at = Instant::now();
        if self
            .platform
            .send_command_with_id_correlated(command, correlation_id, correlation_id)
            .is_ok()
        {
            self.pending_batch_import_dir_picker = Some(PendingBatchImportDirPicker {
                correlation_id,
                started_at,
                window,
                view,
            });
        }
    }

    pub(super) fn handle_batch_import_dir_picker_result(
        &mut self,
        correlation_id: uuid::Uuid,
        result: &PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pending) = self.pending_batch_import_dir_picker.as_ref() else {
            return false;
        };
        if pending.correlation_id != correlation_id {
            return false;
        }
        let pending = self
            .pending_batch_import_dir_picker
            .take()
            .expect("matched pending batch import dir picker");
        let _elapsed_ms = pending.started_at.elapsed().as_millis();
        if !result.success {
            return true;
        }
        if let Some(path) = result
            .data
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let path = path.to_owned();
            cx.defer(move |cx| {
                let _ = pending.window.update(cx, |_, window, cx| {
                    let _ = pending.view.update(cx, |view, cx| {
                        view.apply_directory(path, window, cx);
                    });
                });
            });
        }
        true
    }

    fn submit_batch_import(
        &mut self,
        submission: BatchSubmission,
        window: AnyWindowHandle,
        view: gpui_kit::WeakEntity<BatchImportDialogView>,
        cx: &mut Context<Self>,
    ) {
        let correlation_id = submission.id;
        let total = submission.items.len();
        let started_at = Instant::now();
        let admission = if self.active_batch_import.is_some() {
            Err("上一批任务仍在提交，请稍后再试。")
        } else {
            let active = ActiveBatchImport {
                id: correlation_id,
                urls: submission
                    .items
                    .iter()
                    .map(|item| item.url.clone())
                    .collect(),
                admitted: HashSet::new(),
            };
            submission
                .start(self.engine.clone())
                .inspect(|_| self.active_batch_import = Some(active))
                .map_err(|_| "无法启动批量提交，请稍后再试。")
        };
        let receiver = match admission {
            Ok(receiver) => receiver,
            Err(message) => {
                warn!(event = "download.batch_import.not_started", %correlation_id, total,
                    elapsed_ms = started_at.elapsed().as_millis());
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| {
                        let _ = view.update(cx, |view, cx| {
                            let result = BatchResult {
                                error: Some(message),
                                ..Default::default()
                            };
                            view.finish_submission(correlation_id, result, window, cx);
                        });
                    });
                });
                return;
            }
        };
        info!(event = "download.batch_import.started", %correlation_id, total);
        let notifications = self.notifications.clone();
        cx.spawn(async move |application, cx| {
            let mut milestone = 0;
            let result = loop {
                match receiver.recv().await {
                    Ok(BatchUpdate::Progress(processed)) => {
                        let quarter = processed * 4 / total;
                        if quarter > milestone && processed < total {
                            milestone = quarter;
                            info!(event = "download.batch_import.progress", %correlation_id,
                                processed, total, elapsed_ms = started_at.elapsed().as_millis());
                        }
                        let _ = window.update(cx, |_, _, cx| {
                            let _ = view.update(cx, |view, cx| {
                                if let Some(progress) = &mut view.progress
                                    && progress.id == correlation_id
                                {
                                    progress.processed = processed;
                                    cx.notify();
                                }
                            });
                        });
                    }
                    Ok(BatchUpdate::Finished(result)) => break result,
                    Err(_) => break BatchResult {
                        error: Some("提交结果未确认，请检查任务列表后重试。"),
                        ..Default::default()
                    },
                }
            };
            let accepted = result.accepted.len();
            let failed = result.failed.len();
            let stopped = result.stopped;
            let has_error = result.error.is_some();
            info!(event = "download.batch_import.completed", %correlation_id, total,
                accepted, failed, stopped, has_error, elapsed_ms = started_at.elapsed().as_millis());
            let current = application.update(cx, |app, cx| {
                if app.active_batch_import.as_ref().is_none_or(|active| active.id != correlation_id) {
                    return false;
                }
                app.active_batch_import = None;
                app.refresh(cx);
                cx.notify();
                true
            }).unwrap_or(false);
            if !current {
                return;
            }
            let applied = window.update(cx, |_, window, cx| {
                view.update(cx, |view, cx| view.finish_submission(correlation_id, result, window, cx))
            });
            if matches!(applied, Ok(Ok(true))) && !has_error {
                notifications.update(cx, |notifications, cx| {
                    let id = format!("download-batch-import-{correlation_id}");
                    let summary = format!("已提交 {accepted} 个，失败 {failed} 个");
                    if stopped {
                        notifications.show_info(id, "已停止提交", summary, cx);
                    } else if failed == 0 {
                        notifications.show_success(id, "批量导入完成", summary, cx);
                    } else if accepted > 0 {
                        notifications.show_info(id, "批量导入部分完成", summary, cx);
                    } else {
                        notifications.show_error(id, "批量导入失败", summary, cx);
                    }
                });
            }
        }).detach();
    }
}
