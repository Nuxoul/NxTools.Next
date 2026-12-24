//! The independent Markdown reading window and its document lifetimes.
#[cfg(all(test, windows))]
mod color_tests;
mod document;
mod edit;
mod export;
#[cfg(test)]
mod export_tests;
mod foreground;
#[cfg(test)]
mod header_tests;
#[cfg(test)]
mod heading_flash_motion_tests;
mod history;
#[cfg(test)]
mod history_tests;
mod image_loader;
#[cfg(test)]
mod link_tests;
mod material;
#[cfg(test)]
mod material_tests;
mod math;
mod media;
mod outline;
#[cfg(test)]
mod outline_pointer_tests;
mod presentation;
mod settings;
mod source_preview;
#[cfg(test)]
mod source_preview_tests;
mod split;
#[cfg(test)]
mod split_tests;
pub(crate) use settings::{SettingsView, enabled, install_settings, request_enabled};
#[cfg(test)]
mod tests;
mod viewport;

use std::{
    collections::VecDeque,
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::component::{
    Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputGroup, InputState},
    tab::{Tab, TabBar},
    text::{RangeHighlight, RenderedText, TextViewState},
    tree::{TreeItem, TreeState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, WindowBounds, div,
    px, size,
};
use nxtools_ipc::{PlatformBridge, PlatformNotification};
use nxtools_protocol::{PickMarkdownDocumentCommand, PickMarkdownDocumentResult, PlatformCommand};
use uuid::Uuid;

use crate::{theme::Theme, ui::components::titlebar::caption_window_options};
use document::{Document, Heading};

const MAX_TABS: usize = PickMarkdownDocumentResult::MAX_PATHS;
pub(super) const LARGE_DOCUMENT_BYTES: usize = 32 * 1024;

#[derive(Default)]
pub(crate) struct ReaderWindow(Option<AnyWindowHandle>);
impl gpui_kit::Global for ReaderWindow {}

pub(crate) fn install_image_network(policy: nxtools_network::NetworkPolicy, cx: &mut App) {
    cx.set_global(media::ImageNetwork(policy));
}

pub(crate) fn show(platform: Option<Rc<PlatformBridge>>, cx: &mut App) -> Option<AnyWindowHandle> {
    let operation = Uuid::new_v4();
    let handle = show_window(platform, operation, cx)?;
    cx.defer(move |cx| material::present(handle, operation, false, cx));
    Some(handle)
}

fn show_window(
    platform: Option<Rc<PlatformBridge>>,
    correlation: Uuid,
    cx: &mut App,
) -> Option<AnyWindowHandle> {
    if !enabled(cx) {
        return None;
    }
    let current = cx.try_global::<ReaderWindow>().and_then(|state| state.0);
    if let Some(current) = current
        && current.update(cx, |_, _, _| ()).is_ok()
    {
        return Some(current);
    }
    let started = Instant::now();
    let bounds = WindowBounds::centered(None, size(px(1020.), px(720.)), cx);
    tracing::info!(event = "markdown.reader.started", correlation_id = %correlation);
    let material_platform = platform.clone();
    let material_pending = material_platform.is_some();
    let result = cx.open_window(
        gpui_kit::WindowOptions {
            show: !material_pending,
            focus: !material_pending,
            window_bounds: Some(bounds),
            window_min_size: Some(size(px(680.), px(460.))),
            ..caption_window_options()
        },
        move |window, cx| {
            window.set_window_title("Markdown 阅读器 — NxTools");
            let view = cx.new(|cx| {
                let mut view = Reader::new(platform, window, cx);
                view.material_pending = material_pending;
                view
            });
            let owner = view.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                let owner = owner.clone();
                window.defer(cx, move |window, cx| {
                    let _ = owner.update(cx, |this, cx| this.request_close(None, window, cx));
                });
                false
            });
            cx.new(|cx| gpui_kit::base::Root::new(view, window, cx))
        },
    );
    let handle = result.ok().map(AnyWindowHandle::from);
    if let Some(handle) = handle {
        cx.set_global(ReaderWindow(Some(handle)));
        if let Some(platform) = material_platform {
            material::prepare(handle, platform, cx);
        }
    }
    tracing::info!(event = "markdown.reader.finished", correlation_id = %correlation, success = handle.is_some(), elapsed_ms = started.elapsed().as_millis());
    handle
}

#[cfg(debug_assertions)]
pub(crate) fn open_visual_fixture(path: PathBuf, split: bool, cx: &mut App) -> anyhow::Result<()> {
    let document = document::read(path)
        .map_err(|error| anyhow::anyhow!("Markdown fixture: {}", error.code()))?;
    let handle = show_window(None, Uuid::new_v4(), cx)
        .ok_or_else(|| anyhow::anyhow!("Markdown reader window unavailable"))?;
    handle.update(cx, |root, window, cx| {
        let root = root
            .downcast::<gpui_kit::base::Root>()
            .map_err(|_| anyhow::anyhow!("Markdown fixture root"))?;
        let reader = root
            .read(cx)
            .view()
            .clone()
            .downcast::<Reader>()
            .map_err(|_| anyhow::anyhow!("Markdown fixture view"))?;
        reader.update(cx, |reader, cx| {
            reader.add_document(document, cx);
            if split {
                reader.set_mode(edit::Mode::Split, window, cx);
            }
        });
        window.zoom_window();
        Ok::<_, anyhow::Error>(())
    })?
}

pub(crate) fn open_external(
    path: PathBuf,
    operation: Uuid,
    platform: Option<Rc<PlatformBridge>>,
    cx: &mut App,
) -> bool {
    if !path.is_absolute() || !document::supported(&path) {
        return false;
    }
    let Some(handle) = show_window(platform.clone(), operation, cx) else {
        return false;
    };
    handle
        .update(cx, |root, window, cx| {
            let Ok(root) = root.downcast::<gpui_kit::base::Root>() else {
                return false;
            };
            let Ok(reader) = root.read(cx).view().clone().downcast::<Reader>() else {
                return false;
            };
            reader.update(cx, |reader, cx| {
                if reader.platform.is_none() {
                    reader.platform = platform;
                }
                if reader.load.is_some() {
                    if reader.pending_opens.len() == MAX_TABS {
                        return false;
                    }
                    reader.pending_opens.push_back((path, operation));
                } else {
                    reader.open_paths(vec![path], None, operation, window, cx);
                }
                cx.defer_in(window, move |reader, window, _| {
                    reader.present_when_ready(operation, true, window)
                });
                true
            })
        })
        .unwrap_or(false)
}

pub(crate) fn platform_notification(event: &PlatformNotification, cx: &mut App) {
    settings::platform_notification(event, cx);
    let Some(handle) = cx.try_global::<ReaderWindow>().and_then(|state| state.0) else {
        return;
    };
    let event = match event {
        PlatformNotification::CommandResult { .. } | PlatformNotification::Disconnected { .. } => {
            event.clone()
        }
        _ => return,
    };
    cx.defer(move |cx| {
        let _ = handle.update(cx, |root, window, cx| {
            let Ok(root) = root.downcast::<gpui_kit::base::Root>() else {
                return;
            };
            let Ok(reader) = root.read(cx).view().clone().downcast::<Reader>() else {
                return;
            };
            reader.update(cx, |reader, cx| reader.on_platform_event(event, window, cx));
        });
    });
}

struct TabDocument {
    id: usize,
    document: Document,
    media: media::Media,
    watch_stamp: document::Stamp,
    view: Entity<TextViewState>,
    outline: Entity<TreeState>,
    draft: edit::Draft,
    source_preview: Option<source_preview::SourcePreview>,
    navigation: viewport::Navigation,
    _content: Subscription,
    problem: Option<&'static str>,
    external_conflict: bool,
}

#[derive(PartialEq, Eq)]
enum FindText {
    Rendered(RenderedText),
    Source(String),
}

impl FindText {
    fn as_str(&self) -> &str {
        match self {
            Self::Rendered(rendered) => rendered.as_str(),
            Self::Source(source) => source.as_str(),
        }
    }
}

struct Find {
    text: FindText,
    ranges: Vec<Range<usize>>,
    current: usize,
}

fn find_case_insensitive_ranges(haystack: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() || haystack.is_empty() {
        return Vec::new();
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let needle_lower = needle.to_ascii_lowercase();
        let hay_lower = haystack.to_ascii_lowercase();
        return hay_lower
            .match_indices(&needle_lower)
            .map(|(start, matched)| start..start + matched.len())
            .collect();
    }

    let needle_folded: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle_folded.is_empty() {
        return Vec::new();
    }

    let mut folded_chars: Vec<(char, usize, usize)> = Vec::with_capacity(haystack.len());
    for (byte_start, ch) in haystack.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        for lower in ch.to_lowercase() {
            folded_chars.push((lower, byte_start, byte_end));
        }
    }

    let mut ranges = Vec::new();
    let needle_len = needle_folded.len();
    let mut i = 0;
    while i + needle_len <= folded_chars.len() {
        if (0..needle_len).all(|k| folded_chars[i + k].0 == needle_folded[k]) {
            let start = folded_chars[i].1;
            let end = folded_chars[i + needle_len - 1].2;
            if start < end && haystack.is_char_boundary(start) && haystack.is_char_boundary(end) {
                ranges.push(start..end);
            }
            let mut next = i + needle_len;
            while next < folded_chars.len() && folded_chars[next].1 < end {
                next += 1;
            }
            i = next;
        } else {
            i += 1;
        }
    }
    ranges
}

struct Reader {
    platform: Option<Rc<PlatformBridge>>,
    picker: Option<(Uuid, Instant)>,
    foreground: Option<(Uuid, Instant)>,
    material_pending: bool,
    material_presentation: Option<(Uuid, bool)>,
    tabs: Vec<TabDocument>,
    active: usize,
    next_tab: usize,
    focus: FocusHandle,
    find_input: Entity<InputState>,
    find_visible: bool,
    find: Option<Find>,
    outline_visible: bool,
    outline_overlay: outline::OutlineOverlay,
    split: split::SplitLayout,
    font: f32,
    measure: f32,
    saving: Option<Task<()>>,
    export_selection: Option<export::ExportSelection>,
    export_worker: Option<Task<()>>,
    pdf: Option<export::Print>,
    notice: Option<&'static str>,
    history: Option<history::HistoryView>,
    history_work: Option<Task<()>>,
    problem: Option<&'static str>,
    load: Option<Task<()>>,
    pending_opens: VecDeque<(PathBuf, Uuid)>,
    watch: Option<Task<()>>,
    _find_subscription: Subscription,
}

gpui_kit::actions!(
    markdown_reader,
    [
        OpenDocument,
        FindDocument,
        DismissFind,
        SaveDocument,
        JumpOutlineHeading
    ]
);

impl Reader {
    fn new(
        platform: Option<Rc<PlatformBridge>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.bind_keys([
            gpui_kit::KeyBinding::new("ctrl-o", OpenDocument, Some("MarkdownReader")),
            gpui_kit::KeyBinding::new("ctrl-s", SaveDocument, Some("MarkdownReader")),
            gpui_kit::KeyBinding::new("ctrl-f", FindDocument, Some("MarkdownReader")),
            gpui_kit::KeyBinding::new("escape", DismissFind, Some("MarkdownReader")),
            gpui_kit::KeyBinding::new("enter", JumpOutlineHeading, Some("MarkdownOutline")),
        ]);
        let focus = cx.focus_handle().tab_stop(true);
        focus.focus(window, cx);
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder("查找正文"));
        let subscription = cx.subscribe_in(&find_input, window, |_, _, event, window, cx| {
            let event = match event {
                InputEvent::Change => 0,
                InputEvent::PressEnter { shift: false, .. } => 1,
                InputEvent::PressEnter { shift: true, .. } => -1,
                _ => return,
            };
            cx.defer_in(window, move |this, _, cx| {
                if event == 0 {
                    this.update_find(true, cx);
                } else {
                    this.step_find(event, cx);
                }
            });
        });
        let defaults = settings::preferences(cx);
        Self {
            platform,
            picker: None,
            foreground: None,
            material_pending: false,
            material_presentation: None,
            tabs: Vec::new(),
            active: 0,
            next_tab: 0,
            focus,
            find_input,
            find_visible: false,
            find: None,
            outline_visible: defaults.show_outline,
            outline_overlay: outline::OutlineOverlay::default(),
            split: split::SplitLayout::default(),
            font: f32::from(defaults.font_size),
            measure: if defaults.wide_body {
                presentation::WIDE_MEASURE
            } else {
                presentation::STANDARD_MEASURE
            },
            problem: None,
            saving: None,
            export_selection: None,
            export_worker: None,
            pdf: None,
            notice: None,
            history: None,
            history_work: None,
            load: None,
            pending_opens: VecDeque::new(),
            watch: None,
            _find_subscription: subscription,
        }
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !enabled(cx)
            || self.picker.is_some()
            || self.load.is_some()
            || self.export_selection.is_some()
        {
            return;
        }
        let id = Uuid::new_v4();
        let started = Instant::now();
        let sent = self
            .platform
            .as_ref()
            .zip(crate::ui::native_window_handle(window))
            .is_some_and(|(platform, hwnd)| {
                platform
                    .send_command_with_id(
                        PlatformCommand::PickMarkdownDocument(PickMarkdownDocumentCommand {
                            source_window_handle: hwnd as u64,
                            source_process_id: std::process::id(),
                        }),
                        id,
                    )
                    .is_ok()
            });
        if sent {
            self.picker = Some((id, started));
            tracing::info!(event = "markdown.picker.started", correlation_id = %id);
        } else {
            self.problem = Some("文件选择器不可用。可以将 Markdown 文件拖到此窗口。");
            tracing::warn!(event = "markdown.picker.finished", correlation_id = %id, outcome = "not_submitted");
        }
        cx.notify();
    }

    fn on_platform_event(
        &mut self,
        event: PlatformNotification,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.export_receipt(&event, window, cx);
        self.foreground_receipt(&event);
        let Some((id, started)) = self.picker else {
            return;
        };
        let (picked, native_error) = match event {
            PlatformNotification::CommandResult {
                correlation_id,
                result,
            } if correlation_id == id => {
                let parsed = if result.success {
                    result
                        .data
                        .as_deref()
                        .and_then(|data| {
                            serde_json::from_str::<PickMarkdownDocumentResult>(data).ok()
                        })
                        .filter(PickMarkdownDocumentResult::selection_valid)
                        .map(|value| {
                            value
                                .paths
                                .into_iter()
                                .map(PathBuf::from)
                                .collect::<Vec<_>>()
                        })
                } else {
                    None
                };
                (parsed, result.native_error_code)
            }
            PlatformNotification::Disconnected {
                pending_command_ids,
                ..
            } if pending_command_ids.contains(&id) => (None, None),
            _ => return,
        };
        self.picker = None;
        let outcome = match &picked {
            Some(paths) if paths.is_empty() => "cancelled",
            Some(_) => "selected",
            None => "failed",
        };
        tracing::info!(event = "markdown.picker.finished", correlation_id = %id, outcome, ?native_error, elapsed_ms = started.elapsed().as_millis());
        match picked {
            Some(paths) if !paths.is_empty() => self.open_paths(paths, None, id, window, cx),
            Some(_) => {}
            None => self.problem = Some("未能打开文件选择器，请重试或拖入文件。"),
        }
        cx.notify();
    }

    fn open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        target: Option<String>,
        correlation: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.load.is_some() || paths.is_empty() {
            return;
        }
        if !enabled(cx) {
            self.problem = Some("Markdown 阅读器已停用，请在其他工具中启用。");
            tracing::info!(event = "markdown.read.finished", correlation_id = %correlation, outcome = "disabled");
            cx.notify();
            return;
        }
        if paths.len() > MAX_TABS {
            self.problem = Some("一次最多打开 32 个 Markdown 文件。");
            cx.notify();
            return;
        }
        self.problem = None;
        let started = Instant::now();
        tracing::info!(event = "markdown.read.started", correlation_id = %correlation, count = paths.len());
        let worker = cx.background_spawn(async move {
            paths.into_iter().map(document::read).collect::<Vec<_>>()
        });
        self.load = Some(cx.spawn_in(window, async move |owner, cx| {
            let results = worker.await;
            let _ = owner.update_in(cx, |this, window, cx| {
                this.load = None;
                let mut opened = 0;
                let mut failed = 0;
                let mut to_record = Vec::new();
                for result in results {
                    match result {
                        Ok(document) => {
                            let snapshot = (!cfg!(test))
                                .then(|| (document.path.clone(), document.original()));
                            if this.add_document(document, cx) {
                                opened += 1;
                                if let Some(snapshot) = snapshot {
                                    to_record.push(snapshot);
                                }
                            } else {
                                failed += 1;
                            }
                        }
                        Err(error) => {
                            failed += 1;
                            tracing::warn!(event = "markdown.read.failed", correlation_id = %correlation, outcome = error.code(), native_error = ?error.native_code());
                            this.problem = Some(error.message());
                        }
                    }
                }
                if !to_record.is_empty() {
                    let background = cx.background_executor().clone();
                    cx.spawn_in(window, async move |owner, cx| {
                        let recorded_all = background
                            .spawn(async move {
                                let mut all_ok = true;
                                for (path, bytes) in to_record {
                                    all_ok &=
                                        history::observe_bytes(&path, &bytes, "opened", correlation);
                                }
                                all_ok
                            })
                            .await;
                        if !recorded_all {
                            let _ = owner.update_in(cx, |this, _, cx| {
                                this.problem = Some("文档已打开，但未能写入版本历史。");
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }
                if let Some(anchor) = target { this.reveal_heading(&anchor, cx); }
                this.update_find(false, cx);
                this.start_watch(window, cx);
                tracing::info!(event = "markdown.read.finished", correlation_id = %correlation, opened, failed, elapsed_ms = started.elapsed().as_millis());
                this.continue_pending_opens(window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn continue_pending_opens(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if enabled(cx) {
            if let Some((path, operation)) = self.pending_opens.pop_front() {
                self.open_paths(vec![path], None, operation, window, cx);
            }
        } else {
            for (_, operation) in self.pending_opens.drain(..) {
                tracing::info!(event = "markdown.read.finished", correlation_id = %operation, outcome = "disabled");
            }
        }
    }

    fn add_document(&mut self, document: Document, cx: &mut Context<Self>) -> bool {
        self.add_document_tab(document, None, cx)
    }

    fn add_document_tab(
        &mut self,
        document: Document,
        source_preview: Option<source_preview::SourcePreview>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.document.path == document.path)
        {
            self.activate(index, cx);
            return true;
        }
        if self.tabs.len() == MAX_TABS {
            self.problem = Some("已打开 32 个标签页，请先关闭不使用的文档。");
            return false;
        }
        let large = source_preview.is_none() && document.text.len() >= LARGE_DOCUMENT_BYTES;
        let view = cx.new(|cx| {
            let state = TextViewState::markdown(
                if source_preview.is_some() {
                    ""
                } else {
                    &document.text
                },
                cx,
            );
            if large {
                state
                    .list_state()
                    .set_estimated_item_height(px(self.font * 2.5));
            }
            state
        });
        let outline = cx.new(|cx| TreeState::new(cx).items(outline_items(&document.headings)));
        let id = self.next_tab;
        self.next_tab += 1;
        let subscription = cx.observe(&view, move |_, _, cx| {
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.project_navigation(id, cx);
                    if this.active_tab().is_some_and(|tab| tab.id == id) && this.find_visible {
                        this.update_find(false, cx);
                    }
                });
            });
        });
        self.tabs.push(TabDocument {
            id,
            watch_stamp: document.stamp,
            media: media::Media::new(document.images.clone()),
            document,
            view,
            outline,
            problem: None,
            external_conflict: false,
            draft: edit::Draft::default(),
            source_preview,
            navigation: viewport::Navigation::default(),
            _content: subscription,
        });
        self.project_navigation(id, cx);
        self.activate(self.tabs.len() - 1, cx);
        true
    }

    fn active_tab(&self) -> Option<&TabDocument> {
        self.tabs.get(self.active)
    }

    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tabs.len() {
            if self.active != index
                && self.find_visible
                && let Some(tab) = self.active_tab()
            {
                tab.view
                    .update(cx, |view, cx| view.clear_range_highlights(cx));
            }
            if self.active != index {
                self.history = None;
                self.dismiss_outline();
            }
            self.active = index;
            if self.tabs[index].source_preview.is_some() {
                self.find_visible = false;
            }
            self.update_find(false, cx);
            cx.notify();
        }
    }

    fn close_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if index == self.active {
            self.history = None;
            self.dismiss_outline();
        }
        self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        if self.tabs.is_empty() {
            self.watch = None;
        }
        self.update_find(false, cx);
        cx.notify();
    }

    fn start_watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.watch.is_some() || self.tabs.is_empty() {
            return;
        }
        let background = cx.background_executor().clone();
        self.watch = Some(cx.spawn_in(window, async move |owner, cx| {
            loop {
                background.timer(Duration::from_secs(1)).await;
                let Ok(sources) = owner.update_in(cx, |this, _, _| {
                    this.tabs
                        .iter()
                        .filter(|tab| tab.source_preview.is_none() && !tab.external_conflict)
                        .map(|tab| (tab.id, tab.document.path.clone(), tab.watch_stamp))
                        .collect::<Vec<_>>()
                }) else {
                    break;
                };
                if sources.is_empty() { continue; }
                let results = background.spawn(async move {
                    sources.into_iter().filter_map(|(id, path, base)| {
                        if document::stamp(&path).ok() == Some(base) { return None; }
                        let correlation = Uuid::new_v4();
                        let result = document::read(path).map(|document| {
                            let recorded = history::observe(&document, "external", correlation);
                            (document, recorded)
                        });
                        Some((id, base, correlation, result))
                    }).collect::<Vec<_>>()
                }).await;
                if results.is_empty() { continue; }
                if owner.update_in(cx, |this, window, cx| {
                    for (id, before, correlation, result) in results {
                        let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id && tab.watch_stamp == before) else { continue };
                        match result {
                            Ok((document, recorded)) => {
                                if this.saving.is_some() { continue; }
                                if tab.draft.dirty() || tab.external_conflict {
                                    let problem = "文件已被外部修改，草稿仍保留。";
                                    if this.saving.is_none()
                                        && (!tab.external_conflict || tab.problem != Some(problem))
                                    {
                                        tab.external_conflict = true;
                                        tab.problem = Some(problem);
                                        tracing::info!(event = "markdown.watch.changed", correlation_id = %correlation, outcome = "conflict");
                                        cx.notify();
                                    }
                                    continue;
                                }
                                tab.watch_stamp = document.stamp;
                                if document.text != tab.document.text {
                                    tab.navigation.content_changed();
                                }
                                tab.draft.refresh_clean(&document.text, window, cx);
                                tab.draft.clear_pending_preview();
                                let position = tab.view.read(cx).list_state().logical_scroll_top();
                                let font = this.font;
                                tab.view.update(cx, |view, cx| {
                                    if document.text.len() >= LARGE_DOCUMENT_BYTES {
                                        view.list_state().set_estimated_item_height(px(font * 2.5));
                                    }
                                    // The same viewport and selection owner survives a file refresh.
                                    view.set_text(&document.text, cx);
                                    view.list_state().scroll_to(position);
                                });
                                tab.outline.update(cx, |outline, cx| outline.set_items(outline_items(&document.headings), cx));
                                tab.media = media::Media::new(document.images.clone());
                                tab.document = document;
                                tab.problem = (!recorded).then_some("文档已刷新，但未能写入版本历史。");
                                tracing::info!(event = "markdown.watch.changed", correlation_id = %correlation, outcome = "reloaded");
                                cx.notify();
                            }
                            Err(error) if tab.problem != Some(error.message()) => {
                                tab.problem = Some(error.message());
                                tracing::warn!(event = "markdown.watch.changed", correlation_id = %correlation, outcome = error.code(), native_error = ?error.native_code());
                                cx.notify();
                            }
                            Err(_) => {},
                        }
                    }
                }).is_err() { break; }
            }
        }));
    }

    fn set_find_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::Focusable as _;
        self.find_visible = visible;
        if visible {
            self.find_input.read(cx).focus_handle(cx).focus(window, cx);
            let has_query = !self.find_input.read(cx).value().is_empty();
            self.update_find(has_query, cx);
        } else {
            self.find = None;
            if let Some(view) = self.active_tab().map(|tab| tab.view.clone()) {
                view.update(cx, |view, cx| view.clear_range_highlights(cx));
            }
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn update_find(&mut self, query_changed: bool, cx: &mut Context<Self>) {
        if !self.find_visible {
            self.find = None;
            return;
        }
        let Some((id, shows_preview)) = self
            .active_tab()
            .filter(|tab| tab.source_preview.is_none())
            .map(|tab| (tab.id, tab.draft.shows_preview()))
        else {
            self.find = None;
            return;
        };
        if shows_preview {
            self.sync_preview_draft(id, cx);
        }
        let Some(tab) = self.active_tab() else {
            self.find = None;
            return;
        };
        let text = if shows_preview {
            FindText::Rendered(tab.view.read(cx).rendered_text())
        } else {
            let source_text = tab
                .draft
                .source()
                .map(|editor| editor.read(cx).value().to_string())
                .unwrap_or_else(|| tab.draft.text(&tab.document.text).to_owned());
            FindText::Source(source_text)
        };
        if !query_changed && self.find.as_ref().is_some_and(|find| find.text == text) {
            return;
        }
        let query = self.find_input.read(cx).value();
        let ranges = find_case_insensitive_ranges(text.as_str(), query.as_str());
        let current = if query_changed {
            0
        } else {
            self.find
                .as_ref()
                .map_or(0, |find| find.current.min(ranges.len().saturating_sub(1)))
        };
        self.find = Some(Find {
            text,
            ranges,
            current,
        });
        self.paint_find(query_changed, cx);
    }

    fn step_find(&mut self, direction: isize, cx: &mut Context<Self>) {
        if let Some(find) = &mut self.find
            && !find.ranges.is_empty()
        {
            find.current =
                (find.current as isize + direction).rem_euclid(find.ranges.len() as isize) as usize;
            self.paint_find(true, cx);
        }
    }

    fn paint_find(&self, reveal: bool, cx: &mut Context<Self>) {
        let (Some(tab), Some(find)) = (self.active_tab(), &self.find) else {
            return;
        };
        match &find.text {
            FindText::Rendered(rendered) => {
                let color = Theme::active(cx).warning;
                tab.view.update(cx, |view, cx| {
                    if &view.rendered_text() != rendered {
                        return;
                    }
                    let _ = view.set_range_highlights(
                        find.ranges.iter().enumerate().map(|(index, range)| {
                            RangeHighlight::new(
                                range.clone(),
                                color.opacity(if index == find.current { 0.55 } else { 0.24 }),
                            )
                        }),
                        cx,
                    );
                    if reveal && let Some(range) = find.ranges.get(find.current) {
                        let _ = view.reveal_range(range.clone(), cx);
                    }
                });
            }
            FindText::Source(source_text) => {
                if let Some(source) = tab.draft.source()
                    && let Some(range) = find.ranges.get(find.current)
                    && source.read(cx).value().as_ref() == source_text
                {
                    source.update(cx, |editor, cx| {
                        editor.set_selected_range(range.clone(), cx);
                    });
                    if reveal {
                        let _ = tab.draft.align_source(range.start, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    fn reveal_heading(&self, anchor: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let Some(heading) = tab
            .document
            .headings
            .iter()
            .find(|heading| heading.anchor == anchor)
        else {
            return;
        };
        tab.view.update(cx, |view, cx| {
            let rendered = view.rendered_text();
            if rendered.source() == tab.document.text
                && let Some(range) = rendered.range_for_source(heading.source.clone())
            {
                let _ = view.reveal_range(range, cx);
            }
        });
    }
}

fn outline_items(headings: &[Heading]) -> Vec<TreeItem> {
    fn branch(headings: &[Heading], index: &mut usize, ancestor: u8) -> Vec<TreeItem> {
        let mut items = Vec::new();
        while let Some(heading) = headings
            .get(*index)
            .filter(|heading| heading.level > ancestor)
        {
            *index += 1;
            items.push(
                TreeItem::new(heading.anchor.clone(), heading.title.clone())
                    .children(branch(headings, index, heading.level))
                    .expanded(true),
            );
        }
        items
    }
    branch(headings, &mut 0, 0)
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let close_owner = cx.weak_entity();
        let close = move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            let owner = close_owner.clone();
            window.defer(cx, move |window, cx| {
                let _ = owner.update(cx, |this, cx| this.request_close(None, window, cx));
            });
        };
        let tabs = self
            .tabs
            .iter()
            .map(|tab| {
                let id = tab.id;
                let label = if tab.draft.dirty() {
                    format!("{} ●", file_name(&tab.document))
                } else {
                    file_name(&tab.document).to_string()
                };
                Tab::new().label(label).suffix(
                    Button::new(("markdown-close-tab", id))
                        .debug_selector(move || format!("markdown-close-tab-{id}"))
                        .icon(IconName::Close)
                        .xsmall()
                        .ghost()
                        .accessibility_label("关闭标签页")
                        .on_click(cx.listener(move |_, _, window, cx| {
                            cx.stop_propagation();
                            cx.defer_in(window, move |this, window, cx| {
                                this.request_close(Some(id), window, cx)
                            });
                        })),
                )
            })
            .collect::<Vec<_>>();
        let page = presentation::paper(cx);
        let owner = cx.weak_entity();
        let focused = self.active_tab().is_some();
        let source_tab = self
            .active_tab()
            .is_some_and(|tab| tab.source_preview.is_some());
        div()
            .id("markdown-reader")
            .debug_selector(|| "markdown-reader".into())
            .track_focus(&self.focus)
            .key_context("MarkdownReader")
            .on_action(cx.listener(|this, _: &OpenDocument, window, cx| this.pick(window, cx)))
            .on_action(cx.listener(|this, _: &SaveDocument, window, cx| this.save(window, cx)))
            .on_action(cx.listener(|this, _: &FindDocument, window, cx| {
                if this
                    .active_tab()
                    .is_some_and(|tab| tab.source_preview.is_none())
                {
                    this.set_find_visible(true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DismissFind, window, cx| {
                if this.dismiss_outline() {
                    cx.notify();
                } else if this.find_visible {
                    this.set_find_visible(false, window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_drop(move |paths: &ExternalPaths, window, cx| {
                let paths = paths.paths().to_vec();
                let owner = owner.clone();
                window.defer(cx, move |window, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.open_paths(paths, None, Uuid::new_v4(), window, cx)
                    });
                });
            })
            .size_full()
            .flex()
            .flex_col()
            .bg(page.background)
            .text_color(page.ink)
            .child(
                crate::ui::components::titlebar::slotted_controlled_titlebar(
                    "markdown-reader-caption",
                    "markdown-reader-close",
                    div()
                        .id("markdown-preview-title")
                        .debug_selector(|| "markdown-preview-title".into())
                        .h_full()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .bg(page.background)
                        .when(tabs.is_empty(), |bar| bar.child("Markdown 阅读器"))
                        .when(!tabs.is_empty(), |bar| {
                            bar.child(
                                div()
                                    .id("markdown-file-tabs")
                                    .debug_selector(|| "markdown-file-tabs".into())
                                    .min_w_0()
                                    .max_w(gpui_kit::relative(0.78))
                                    .child(
                                        TabBar::new("markdown-reader-tabs")
                                            .folder()
                                            .small()
                                            .max_width(px(220.))
                                            .selected_index(self.active)
                                            .children(tabs)
                                            .on_click(cx.listener(|this, index: &usize, _, cx| {
                                                this.activate(*index, cx)
                                            })),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .id("caption-drag-region")
                                .debug_selector(|| "caption-drag-region".into())
                                .h_full()
                                .min_w(px(48.))
                                .flex_1()
                                .window_control_area(gpui_kit::WindowControlArea::Drag),
                        ),
                    close,
                ),
            )
            .child(
                div()
                    .id("markdown-reader-toolbar")
                    .debug_selector(|| "markdown-reader-toolbar".into())
                    .w_full()
                    .min_w_0()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .bg(page.background)
                    .border_b_1()
                    .border_color(page.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(self.mode_actions(cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Button::new("markdown-font-smaller")
                                    .debug_selector(|| "markdown-font-smaller".into())
                                    .label("A−")
                                    .small()
                                    .outline()
                                    .disabled(!focused || self.font <= 12.)
                                    .accessibility_label("减小字号")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.font -= 1.;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                gpui_kit::component::label::Label::new(format!(
                                    "{}px",
                                    self.font as u32
                                ))
                                .text_xs()
                                .text_color(page.muted),
                            )
                            .child(
                                Button::new("markdown-font-larger")
                                    .debug_selector(|| "markdown-font-larger".into())
                                    .label("A+")
                                    .small()
                                    .outline()
                                    .disabled(!focused || self.font >= 28.)
                                    .accessibility_label("增大字号")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.font += 1.;
                                        cx.notify();
                                    })),
                            )
                            .when(!source_tab, |bar| {
                                bar.child(
                                    Button::new("markdown-measure")
                                        .label(if self.measure == presentation::STANDARD_MEASURE {
                                            "宽版"
                                        } else {
                                            "窄版"
                                        })
                                        .small()
                                        .outline()
                                        .disabled(!focused)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.measure =
                                                if this.measure == presentation::STANDARD_MEASURE {
                                                    presentation::WIDE_MEASURE
                                                } else {
                                                    presentation::STANDARD_MEASURE
                                                };
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(!source_tab, |bar| {
                                bar.child(
                                    Button::new("markdown-find")
                                        .debug_selector(|| "markdown-find".into())
                                        .label("查找")
                                        .small()
                                        .outline()
                                        .disabled(!focused)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.set_find_visible(!this.find_visible, window, cx)
                                        })),
                                )
                            })
                            .when(!source_tab, |bar| {
                                bar.child(self.export_menu(cx))
                                    .child(self.history_button(cx))
                            }),
                    ),
            )
            .when(self.find_visible, |body| body.child(self.render_find(cx)))
            .when_some(
                self.notice.filter(|_| self.problem.is_none()),
                |body, notice| {
                    body.child(
                        gpui_kit::component::alert::Alert::success(
                            "markdown-reader-notice",
                            notice,
                        )
                        .small(),
                    )
                },
            )
            .when_some(
                self.problem
                    .or_else(|| self.active_tab().and_then(|tab| tab.problem)),
                |body, problem| {
                    body.child(
                        gpui_kit::component::alert::Alert::error("markdown-reader-error", problem)
                            .small(),
                    )
                },
            )
            .when(
                self.history.is_none()
                    && self.active_tab().is_some_and(|tab| tab.external_conflict),
                |body| body.child(self.render_conflict_bar(cx)),
            )
            .child(if let Some(history) = &self.history {
                self.render_history(history, cx).into_any_element()
            } else if let Some(tab) = self.active_tab() {
                self.render_mode(tab, viewport, cx)
            } else {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(gpui_kit::component::empty::Empty::new().child(
                        gpui_kit::component::empty::EmptyTitle::new().child(
                            if self.load.is_some() {
                                "正在读取 Markdown…"
                            } else {
                                "按 Ctrl+O 打开，或将 Markdown 文件拖入此处"
                            },
                        ),
                    ))
                    .into_any_element()
            })
            .when_some(self.active_tab(), |body, tab| {
                body.child(
                    div()
                        .px_2()
                        .py_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(
                            tab.media.remote_available() && tab.source_preview.is_none(),
                            |footer| {
                                footer.child(
                                    Button::new("markdown-remote-images")
                                        .debug_selector(|| "markdown-remote-images".into())
                                        .small()
                                        .outline()
                                        .label(if tab.media.allow_remote {
                                            "停用本页网络图片"
                                        } else {
                                            "允许本页加载网络图片"
                                        })
                                        .tooltip(
                                            "仅对当前标签页生效。加载时会向图片所在网站发出请求。",
                                        )
                                        .on_click(cx.listener(|reader, _, _, cx| {
                                            reader.toggle_network_images(cx)
                                        })),
                                )
                            },
                        )
                        .text_xs()
                        .text_color(page.muted)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .child(tab.document.path.to_string_lossy().into_owned()),
                        ),
                )
            })
    }
}

impl Reader {
    fn render_conflict_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.saving.is_some() || self.load.is_some();
        let dirty = self.active_tab().is_some_and(|tab| tab.draft.dirty());
        let page = presentation::paper(cx);
        div()
            .id("markdown-conflict-bar")
            .debug_selector(|| "markdown-conflict-bar".into())
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_1()
            .bg(page.background)
            .border_b_1()
            .border_color(page.border)
            .child(
                gpui_kit::component::label::Label::new(
                    "检测到外部修改冲突，请选择处理方式（覆盖前会自动备份外部版本至历史）：",
                )
                .text_xs()
                .text_color(page.muted),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Button::new("markdown-conflict-reload")
                            .debug_selector(|| "markdown-conflict-reload".into())
                            .label("重载文件")
                            .small()
                            .outline()
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_conflict_tab(window, cx);
                            })),
                    )
                    .child(
                        Button::new("markdown-conflict-overwrite")
                            .debug_selector(|| "markdown-conflict-overwrite".into())
                            .label("覆盖保存")
                            .small()
                            .outline()
                            .disabled(busy || !dirty)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.overwrite_conflict_tab(window, cx);
                            })),
                    )
                    .child(
                        Button::new("markdown-conflict-save-as")
                            .debug_selector(|| "markdown-conflict-save-as".into())
                            .label("另存为…")
                            .small()
                            .outline()
                            .disabled(busy || !dirty)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_save_as_dialog(window, cx);
                            })),
                    ),
            )
    }

    fn render_find(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (current, count) = self
            .find
            .as_ref()
            .filter(|find| !find.ranges.is_empty())
            .map_or((0, 0), |find| (find.current + 1, find.ranges.len()));
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .child(
                InputGroup::new("markdown-find-group")
                    .input(Input::new(&self.find_input).aria_label("查找正文")),
            )
            .child(format!("{current} / {count}"))
            .child(
                Button::new("markdown-find-prev")
                    .label("上一处")
                    .small()
                    .outline()
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(-1, cx))),
            )
            .child(
                Button::new("markdown-find-next")
                    .label("下一处")
                    .small()
                    .outline()
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(1, cx))),
            )
    }

    fn render_document(
        &self,
        tab: &TabDocument,
        viewport: gpui_kit::Size<gpui_kit::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let link_owner = cx.weak_entity();
        let width = viewport.width;
        let has_outline = self.outline_headings(tab).len() >= 2;
        let layout =
            presentation::article_layout(width, self.measure, has_outline, self.outline_visible);
        let prose = presentation::prose_style(self.font, cx);
        let id = tab.id;
        let document_path = tab.document.path.clone();
        let extensions = tab.media.extensions(tab.id, f32::from(layout.width));
        let hovered_code = tab.navigation.hovered_code;
        let right_pad = (width - layout.left - layout.width).max(px(0.));
        div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(layout.pinned, |body| {
                body.child(
                    div()
                        .absolute()
                        .left(layout.outline_left)
                        .top(layout.inset)
                        .bottom(px(16.))
                        .flex()
                        .child(self.pinned_outline(tab, cx)),
                )
            })
            .when(has_outline && !layout.pinned, |body| {
                body.child(
                    div()
                        .absolute()
                        .left(layout.outline_left)
                        .top(layout.inset)
                        .child(self.outline_rail(tab, viewport.height, width, &layout, cx)),
                )
            })
            .child(
                div()
                    .id("markdown-prose-column")
                    .debug_selector(|| "markdown-prose-scroll-surface".into())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(layout.left)
                    .right_0()
                    .on_mouse_move(cx.listener(
                        |reader, event: &gpui_kit::MouseMoveEvent, _, cx| {
                            reader.update_code_hover(Some(event.position), cx);
                        },
                    ))
                    .on_hover(cx.listener(|reader, hovered: &bool, _, cx| {
                        if !hovered {
                            reader.update_code_hover(None, cx);
                        }
                    }))
                    .child(
                        gpui_kit::base::TextView::new(&tab.view)
                            .w_full()
                            .h_full()
                            .min_w_0()
                            .py(layout.inset)
                            .pr(right_pad)
                            .text_size(px(self.font))
                            .line_height(gpui_kit::relative(1.5))
                            .style(prose)
                            .code_block_actions(move |block, window, cx| {
                                presentation::code_actions(block, hovered_code, window, cx)
                            })
                            .selectable(true)
                            .scrollable(true)
                            .markdown_extensions(extensions)
                            // Never fall through to GPUI's default network image loader.
                            .image_source(|_| {
                                gpui_kit::ImageSource::from(|_: &mut Window, _: &mut App| None)
                            })
                            .on_link_click(move |link, event, window, cx| {
                                if event.is_right_click() {
                                    return;
                                }
                                let owner = link_owner.clone();
                                let path = document_path.clone();
                                let link = link.to_string();
                                window.defer(cx, move |window, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        if this.active_tab().is_none_or(|tab| tab.id != id) {
                                            return;
                                        }
                                        if let Some(anchor) = link.strip_prefix('#') {
                                            this.reveal_heading(anchor, cx);
                                        } else if link.starts_with("https://")
                                            || link.starts_with("http://")
                                        {
                                            cx.open_url(&link);
                                        } else if let Some((target, line)) =
                                            document::link_location(&path, &link)
                                        {
                                            if document::supported(&target) {
                                                this.open_paths(
                                                    vec![target],
                                                    link.split_once('#')
                                                        .map(|(_, anchor)| anchor.to_owned()),
                                                    Uuid::new_v4(),
                                                    window,
                                                    cx,
                                                );
                                            } else {
                                                this.open_source_link(
                                                    target,
                                                    line.unwrap_or(1),
                                                    id,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        }
                                    });
                                });
                            }),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(layout.left)
                    .w(layout.width)
                    .debug_selector(|| "markdown-prose-viewport".into()),
            )
            .child(self.heading_flash(tab, cx))
            .child(self.preview_probe(tab, cx))
    }
}

fn file_name(document: &Document) -> SharedString {
    document
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
        .into()
}

#[cfg(test)]
mod conflict_tests {
    use super::*;
    use gpui_kit::{Modifiers, TestAppContext};

    #[gpui_kit::test]
    fn markdown_reader_conflict_bar_survives_undo_to_clean_and_reloads_on_demand(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().expect("create conflict undo fixture dir");
        let path = dir.path().join("conflict-undo.md");
        std::fs::write(&path, "# Title\n\nInitial\n").expect("seed initial document");

        let (reader, surface) = tests::open_fixture(cx);
        surface.update(|window, cx| {
            reader.update(cx, |reader, cx| {
                reader.open_paths(vec![path.clone()], None, Uuid::new_v4(), window, cx);
            });
        });
        surface.run_until_parked();
        surface.refresh().expect("initial render");

        let initial_stamp = surface.read(|cx| {
            reader
                .read(cx)
                .active_tab()
                .expect("active tab")
                .watch_stamp
        });

        // Enter Code mode and edit so draft becomes dirty.
        surface.update(|window, cx| {
            reader.update(cx, |reader, cx| {
                reader.set_mode(edit::Mode::Code, window, cx);
            });
        });
        surface.refresh().expect("code mode render");
        surface.simulate_input("Local edit ");
        surface.run_until_parked();
        assert!(surface.read(|cx| reader.read(cx).active_tab().expect("tab").draft.dirty()));

        // Modify file externally and let the file watcher detect the conflict.
        std::fs::write(&path, "# Title\n\nExternal disk v1\n").expect("write external v1");
        surface
            .executor()
            .advance_clock(Duration::from_millis(1100));
        surface.run_until_parked();
        surface.refresh().expect("conflict bar rendered");

        surface.read(|cx| {
            let tab = reader.read(cx).active_tab().expect("tab");
            assert!(tab.external_conflict, "external conflict must be recorded");
            assert!(
                tab.watch_stamp == initial_stamp,
                "conflict must not advance watch_stamp before reload/resolution"
            );
        });
        assert!(surface.debug_bounds("markdown-conflict-bar").is_some());

        // Undo back to clean state (Ctrl+Z) -> conflict bar must stay visible!
        surface.simulate_keystrokes("ctrl-z");
        surface.run_until_parked();
        surface
            .refresh()
            .expect("conflict bar stays visible after undo");

        surface.read(|cx| {
            let tab = reader.read(cx).active_tab().expect("tab");
            assert!(!tab.draft.dirty(), "undo returned draft to clean state");
            assert!(
                tab.external_conflict,
                "external_conflict must remain set after undo to clean"
            );
        });
        assert!(
            surface.debug_bounds("markdown-conflict-bar").is_some(),
            "conflict bar must stay visible when clean draft still has external_conflict"
        );

        // In clean conflict state, overwrite and save-as are disabled while reload stays enabled.
        let overwrite = surface
            .debug_bounds("markdown-conflict-overwrite")
            .expect("overwrite button");
        surface.simulate_click(overwrite.center(), Modifiers::default());
        surface.run_until_parked();
        let save_as = surface
            .debug_bounds("markdown-conflict-save-as")
            .expect("save-as button");
        surface.simulate_click(save_as.center(), Modifiers::default());
        surface.run_until_parked();
        assert_eq!(
            std::fs::read_to_string(&path).expect("external disk content preserved"),
            "# Title\n\nExternal disk v1\n"
        );
        assert!(surface.read(|cx| reader.read(cx).active_tab().expect("tab").external_conflict));

        // Clicking "重载文件" loads external content, clears conflict, and resumes watching.
        let reload = surface
            .debug_bounds("markdown-conflict-reload")
            .expect("reload button");
        surface.simulate_click(reload.center(), Modifiers::default());
        surface.run_until_parked();
        surface.refresh().expect("after conflict reload");

        surface.read(|cx| {
            let tab = reader.read(cx).active_tab().expect("tab");
            assert!(!tab.external_conflict);
            assert!(!tab.draft.dirty());
            assert_eq!(tab.document.text, "# Title\n\nExternal disk v1\n");
        });
        assert!(surface.debug_bounds("markdown-conflict-bar").is_none());

        // Subsequent external edits continue to auto-reload cleanly.
        std::fs::write(&path, "# Title\n\nExternal disk v2 after reload\n")
            .expect("write external v2");
        surface
            .executor()
            .advance_clock(Duration::from_millis(1100));
        surface.run_until_parked();
        surface.read(|cx| {
            let tab = reader.read(cx).active_tab().expect("tab");
            assert_eq!(
                tab.document.text,
                "# Title\n\nExternal disk v2 after reload\n"
            );
        });
    }
}
