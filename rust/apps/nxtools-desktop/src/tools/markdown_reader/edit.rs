use super::*;
use gpui_kit::component::{
    WindowExt as _,
    button::{Toggle, ToggleGroup, ToggleVariants as _},
    dialog::{DialogAction, DialogClose, DialogFooter},
    input::{Editor, EditorState, RopeExt as _},
};
use gpui_kit::{AnyElement, Focusable as _};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Preview,
    Code,
    Split,
}

#[derive(Default)]
pub(super) struct Draft {
    mode: Mode,
    modified: Option<String>,
    source: Option<Entity<EditorState>>,
    source_changes: Option<Subscription>,
    preview_stale: bool,
    preview_sync: Option<Task<()>>,
}

impl Draft {
    pub fn clear_pending_preview(&mut self) {
        self.preview_stale = false;
        self.preview_sync = None;
    }

    pub fn dirty(&self) -> bool {
        self.modified.is_some()
    }

    pub(super) fn is_split(&self) -> bool {
        self.mode == Mode::Split
    }

    pub(super) fn shows_preview(&self) -> bool {
        self.mode != Mode::Code
    }

    pub(super) fn shows_source(&self) -> bool {
        self.mode != Mode::Preview
    }

    pub(super) fn source(&self) -> Option<&Entity<EditorState>> {
        self.source.as_ref()
    }

    #[cfg(test)]
    pub(super) fn source_top_line(&self, cx: &App) -> Option<usize> {
        top_line(self.source()?.read(cx))
    }

    pub(super) fn source_offset_at(&self, line: usize, cx: &App) -> Option<usize> {
        let text = self.source()?.read(cx).text();
        (line < text.lines_len()).then(|| text.line_start_offset(line))
    }

    pub(super) fn align_source(&self, offset: usize, cx: &mut App) -> bool {
        let Some(source) = self.source() else {
            return false;
        };
        let state = source.read(cx);
        let Some(height) = state.line_height().filter(|height| *height > px(0.)) else {
            return false;
        };
        let text = state.text();
        let line = text.offset_to_point(offset.min(text.len())).row;
        let row = state.display_map().buffer_line_to_display_row(line);
        let current = state.scroll_offset();
        let target = gpui_kit::point(current.x, -height * row as f32);
        if target == current {
            return false;
        }
        source.update(cx, |state, cx| state.set_scroll_offset(target, cx));
        true
    }

    pub(super) fn text<'a>(&'a self, committed: &'a str) -> &'a str {
        self.modified.as_deref().unwrap_or(committed)
    }

    pub fn refresh_clean(&self, text: &str, window: &mut Window, cx: &mut App) {
        if let Some(source) = &self.source
            && source.read(cx).value().as_ref() != text
        {
            source.update(cx, |source, cx| source.set_value(text, window, cx));
        }
    }
}

pub(super) fn top_line(state: &EditorState) -> Option<usize> {
    let height = state.line_height().filter(|height| *height > px(0.))?;
    let row = ((-state.scroll_offset().y / height) + 0.001).max(0.) as usize;
    Some(state.display_map().display_row_to_buffer_line(row))
}

fn sync_preview_for_tab(tab: &mut TabDocument, font: f32, cx: &mut Context<Reader>) {
    tab.draft.clear_pending_preview();
    let text = tab.draft.text(&tab.document.text).to_owned();
    tab.navigation.content_changed();
    tab.view.update(cx, |state, cx| {
        if text.len() >= LARGE_DOCUMENT_BYTES {
            state.list_state().set_estimated_item_height(px(font * 2.5));
        }
        state.set_text(&text, cx);
    });
}
impl Reader {
    pub(super) fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if tab.source_preview.is_some() {
            return;
        }
        if tab.draft.mode == mode && self.history.is_none() {
            return;
        }
        let started = Instant::now();
        let correlation = Uuid::new_v4();
        let previous = tab.draft.mode;
        let preview_position = (previous == Mode::Preview)
            .then(|| tab.preview_source(cx))
            .flatten();
        let source_position = (previous == Mode::Code)
            .then(|| {
                top_line(tab.draft.source()?.read(cx))
                    .and_then(|line| tab.draft.source_offset_at(line, cx))
            })
            .flatten();
        tracing::info!(event = "markdown.mode.started", correlation_id = %correlation, from = ?tab.draft.mode, to = ?mode);
        self.history = None;
        if previous == Mode::Preview && mode != Mode::Preview {
            tab.enter_source_at(preview_position);
        }
        if previous == Mode::Code && mode != Mode::Code {
            tab.enter_preview_at(source_position);
        }
        tab.draft.mode = mode;
        if mode != Mode::Code && tab.draft.preview_stale {
            sync_preview_for_tab(tab, self.font, cx);
        }
        if mode == Mode::Preview {
            self.focus.focus(window, cx);
        } else {
            if tab.draft.source.is_none() {
                let text = tab.draft.text(&tab.document.text);
                let large = text.len() >= LARGE_DOCUMENT_BYTES;
                let id = tab.id;
                let source = cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language(gpui_kit::component::highlighter::Language::Markdown)
                        .line_number(true)
                        .soft_wrap(!large)
                        .default_value(text)
                });
                tab.draft.source_changes = Some(cx.subscribe(
                    &source,
                    move |_, state, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            let text = state.read(cx).value().to_string();
                            let entity = state.entity_id();
                            let owner = cx.weak_entity();
                            cx.defer(move |cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.draft_changed(id, entity, text, cx)
                                });
                            });
                        }
                    },
                ));
                tab.draft.source = Some(source);
            }
            tab.draft
                .refresh_clean(tab.draft.text(&tab.document.text), window, cx);
            if let Some(source) = &tab.draft.source {
                source.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
        self.dismiss_outline();
        if self.find_visible {
            if mode == Mode::Code
                && let Some(view) = self.active_tab().map(|tab| tab.view.clone())
            {
                view.update(cx, |view, cx| view.clear_range_highlights(cx));
            }
            self.update_find(false, cx);
        }
        tracing::info!(event = "markdown.mode.finished", correlation_id = %correlation, mode = ?mode, elapsed_ms = started.elapsed().as_millis());
        cx.notify();
    }

    pub(super) fn sync_preview_draft(&mut self, id: usize, cx: &mut Context<Self>) {
        let font = self.font;
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        if tab.draft.preview_stale {
            sync_preview_for_tab(tab, font, cx);
        }
    }

    fn draft_changed(
        &mut self,
        id: usize,
        entity: gpui_kit::EntityId,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let font = self.font;
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        if tab
            .draft
            .source
            .as_ref()
            .is_none_or(|source| source.entity_id() != entity)
        {
            return;
        }
        if text == tab.draft.text(&tab.document.text) {
            return;
        }
        let large = text.len() >= LARGE_DOCUMENT_BYTES;
        tab.draft.modified = (text != tab.document.text).then_some(text);
        tab.draft.preview_stale = true;
        tab.draft.preview_sync = None;
        if tab.draft.mode == Mode::Code {
            tab.navigation.content_changed();
        } else if large {
            tab.navigation.content_changed();
            let background = cx.background_executor().clone();
            tab.draft.preview_sync = Some(cx.spawn(async move |owner, cx| {
                background.timer(Duration::from_millis(180)).await;
                let _ = owner.update(cx, |this, cx| {
                    this.sync_preview_draft(id, cx);
                    cx.notify();
                });
            }));
        } else {
            sync_preview_for_tab(tab, font, cx);
        }
        if self.find_visible
            && self
                .active_tab()
                .is_some_and(|tab| tab.id == id && !tab.draft.shows_preview())
        {
            self.update_find(false, cx);
        }
        cx.notify();
    }

    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if tab.source_preview.is_some() {
            return;
        }
        if self.saving.is_some() || !tab.draft.dirty() {
            return;
        }
        let id = tab.id;
        let path = tab.document.path.clone();
        let before = tab.document.original();
        let text = tab.draft.text(&tab.document.text).to_owned();
        let correlation = Uuid::new_v4();
        let started = Instant::now();
        tracing::info!(event = "markdown.save.started", correlation_id = %correlation);
        let result = cx.background_spawn(async move {
            document::save(path, &before, &text).map(|saved| {
                let recorded = history::observe(&saved, "saved", correlation);
                (saved, recorded)
            })
        });
        self.saving = Some(cx.spawn_in(window, async move |owner, cx| {
            let result = result.await;
            let _ = owner.update_in(cx, |this, _, cx| {
                this.saving = None;
                let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) else { return };
                match result {
                    Ok((saved, recorded)) => {
                        let current = tab.draft.text(&tab.document.text);
                        tab.draft.modified = (current != saved.text).then(|| current.to_owned());
                        tab.outline.update(cx, |outline, cx| outline.set_items(outline_items(&saved.headings), cx));
                        tab.watch_stamp = saved.stamp;
                        if !tab.draft.dirty() { tab.media.replace(saved.images.clone()); }
                        tab.document = saved;
                        tab.external_conflict = false;
                        tab.problem = (!recorded).then_some("文件已保存，但新版本未能写入历史。");
                        tracing::info!(event = "markdown.save.finished", correlation_id = %correlation, outcome = "saved", elapsed_ms = started.elapsed().as_millis());
                    }
                    Err(error) => {
                        if matches!(error, document::ReadError::Changed) {
                            tab.external_conflict = true;
                            tab.problem = Some("文件已被外部修改，未覆盖。草稿仍保留。");
                        } else {
                            tab.problem = Some("保存失败。请检查文件权限后重试；草稿仍保留。");
                        }
                        tracing::warn!(event = "markdown.save.finished", correlation_id = %correlation, outcome = error.code(), native_error = ?error.native_code(), elapsed_ms = started.elapsed().as_millis());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn reload_conflict_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving.is_some() || self.load.is_some() {
            return;
        }
        let Some(tab) = self.active_tab().filter(|tab| tab.source_preview.is_none()) else {
            return;
        };
        let id = tab.id;
        let path = tab.document.path.clone();
        let correlation = Uuid::new_v4();
        let started = Instant::now();
        tracing::info!(event = "markdown.conflict.reload.started", correlation_id = %correlation);
        let worker = cx.background_spawn(async move {
            document::read(path).map(|document| {
                let recorded = history::observe(&document, "external", correlation);
                (document, recorded)
            })
        });
        self.saving = Some(cx.spawn_in(window, async move |owner, cx| {
            let result = worker.await;
            let _ = owner.update_in(cx, |this, window, cx| {
                this.saving = None;
                let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) else {
                    return;
                };
                match result {
                    Ok((loaded, recorded)) => {
                        if loaded.text != tab.document.text {
                            tab.navigation.content_changed();
                        }
                        tab.draft.modified = None;
                        tab.draft.refresh_clean(&loaded.text, window, cx);
                        tab.draft.clear_pending_preview();
                        let font = this.font;
                        tab.view.update(cx, |view, cx| {
                            if loaded.text.len() >= LARGE_DOCUMENT_BYTES {
                                view.list_state().set_estimated_item_height(px(font * 2.5));
                            }
                            view.set_text(&loaded.text, cx);
                        });
                        tab.outline.update(cx, |outline, cx| {
                            outline.set_items(outline_items(&loaded.headings), cx)
                        });
                        tab.watch_stamp = loaded.stamp;
                        tab.media = media::Media::new(loaded.images.clone());
                        tab.document = loaded;
                        tab.external_conflict = false;
                        tab.problem = (!recorded).then_some("文件已重新加载，但未能写入版本历史。");
                        this.notice = Some("已从磁盘重新加载最新内容。");
                        tracing::info!(event = "markdown.conflict.reload.finished", correlation_id = %correlation, outcome = "reloaded", elapsed_ms = started.elapsed().as_millis());
                        if this.find_visible {
                            this.update_find(false, cx);
                        }
                    }
                    Err(error) => {
                        tab.problem = Some(error.message());
                        tracing::warn!(event = "markdown.conflict.reload.finished", correlation_id = %correlation, outcome = error.code(), native_error = ?error.native_code(), elapsed_ms = started.elapsed().as_millis());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn overwrite_conflict_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        let Some(tab) = self
            .active_tab()
            .filter(|tab| tab.source_preview.is_none() && tab.draft.dirty())
        else {
            return;
        };
        let id = tab.id;
        let path = tab.document.path.clone();
        let bom = tab.document.has_bom();
        let text = tab.draft.text(&tab.document.text).to_owned();
        let correlation = Uuid::new_v4();
        let started = Instant::now();
        tracing::info!(event = "markdown.conflict.overwrite.started", correlation_id = %correlation);
        let worker = cx.background_spawn(async move {
            if let Ok(external) = document::read(path.clone()) {
                let _ = history::observe(&external, "external", correlation);
            }
            document::force_save(path, bom, &text).map(|saved| {
                let recorded = history::observe(&saved, "saved", correlation);
                (saved, recorded)
            })
        });
        self.saving = Some(cx.spawn_in(window, async move |owner, cx| {
            let result = worker.await;
            let _ = owner.update_in(cx, |this, _, cx| {
                this.saving = None;
                let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) else {
                    return;
                };
                match result {
                    Ok((saved, recorded)) => {
                        let current = tab.draft.text(&tab.document.text);
                        tab.draft.modified = (current != saved.text).then(|| current.to_owned());
                        tab.outline.update(cx, |outline, cx| {
                            outline.set_items(outline_items(&saved.headings), cx)
                        });
                        tab.watch_stamp = saved.stamp;
                        if !tab.draft.dirty() { tab.media.replace(saved.images.clone()); }
                        tab.document = saved;
                        tab.external_conflict = false;
                        tab.problem = (!recorded).then_some("文件已覆盖保存，但新版本未能写入历史。");
                        this.notice = Some("已覆盖保存当前草稿。");
                        tracing::info!(event = "markdown.conflict.overwrite.finished", correlation_id = %correlation, outcome = "overwritten", elapsed_ms = started.elapsed().as_millis());
                    }
                    Err(error) => {
                        tab.problem = Some("覆盖保存失败。请检查文件权限后重试；草稿仍保留。");
                        tracing::warn!(event = "markdown.conflict.overwrite.finished", correlation_id = %correlation, outcome = error.code(), native_error = ?error.native_code(), elapsed_ms = started.elapsed().as_millis());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn open_save_as_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving.is_some() || window.has_active_dialog(cx) {
            return;
        }
        let Some(tab) = self
            .active_tab()
            .filter(|tab| tab.source_preview.is_none() && tab.draft.dirty())
        else {
            return;
        };
        let tab_id = tab.id;
        let current_path = tab.document.path.clone();
        let suggested = suggest_save_as_name(&current_path);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入新文件名或完整 .md 路径")
                .default_value(suggested)
        });
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let dialog = dialog.bg(crate::theme::overlay_background(cx));
            let owner = owner.clone();
            let input_for_ok = input.clone();
            let base_path = current_path.clone();
            dialog
                .title("另存为 Markdown")
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child("原文件已被外部修改，可将当前草稿另存为新文件以保留两份内容。")
                        .child(Input::new(&input).aria_label("另存为文件名")),
                )
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|button| button.label("取消").outline()))
                        .child(
                            DialogAction::new().child(
                                Button::new("markdown-save-as-confirm")
                                    .debug_selector(|| "markdown-save-as-confirm".into())
                                    .label("另存为")
                                    .primary()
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
                            ),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let raw = input_for_ok.read(cx).value().trim().to_owned();
                    let Some(target) = resolve_save_as_target(&base_path, &raw) else {
                        return false;
                    };
                    let owner = owner.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.save_as_tab(tab_id, target, window, cx);
                        });
                    });
                    true
                })
        });
    }

    pub(super) fn save_as_tab(
        &mut self,
        tab_id: usize,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving.is_some() {
            return;
        }
        let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id && tab.source_preview.is_none())
        else {
            return;
        };
        let bom = tab.document.has_bom();
        let text = tab.draft.text(&tab.document.text).to_owned();
        let correlation = Uuid::new_v4();
        let started = Instant::now();
        tracing::info!(event = "markdown.conflict.save_as.started", correlation_id = %correlation);
        let worker = cx.background_spawn(async move {
            document::save_as_new(target, bom, &text).map(|saved| {
                let recorded = history::observe(&saved, "saved", correlation);
                (saved, recorded)
            })
        });
        self.saving = Some(cx.spawn_in(window, async move |owner, cx| {
            let result = worker.await;
            let _ = owner.update_in(cx, |this, _, cx| {
                this.saving = None;
                let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                    return;
                };
                match result {
                    Ok((saved, recorded)) => {
                        let current = tab.draft.text(&tab.document.text);
                        tab.draft.modified = (current != saved.text).then(|| current.to_owned());
                        tab.outline.update(cx, |outline, cx| {
                            outline.set_items(outline_items(&saved.headings), cx)
                        });
                        tab.watch_stamp = saved.stamp;
                        tab.media = media::Media::new(saved.images.clone());
                        tab.navigation.reset_document_path();
                        tab.document = saved;
                        tab.external_conflict = false;
                        tab.problem = (!recorded).then_some("文件已另存，但未能写入版本历史。");
                        this.notice = Some("已另存为新文件。");
                        tracing::info!(event = "markdown.conflict.save_as.finished", correlation_id = %correlation, outcome = "saved_as", elapsed_ms = started.elapsed().as_millis());
                        this.project_navigation(tab_id, cx);
                    }
                    Err(error) => {
                        tab.problem = Some(match &error {
                            document::ReadError::Unsupported => "请使用 .md 或 .markdown 扩展名。",
                            document::ReadError::Io(io_err)
                                if io_err.kind() == std::io::ErrorKind::AlreadyExists =>
                            {
                                "目标文件已存在，请换一个文件名。"
                            }
                            _ => "另存为失败。请检查目录权限或文件名后重试。",
                        });
                        tracing::warn!(event = "markdown.conflict.save_as.finished", correlation_id = %correlation, outcome = error.code(), native_error = ?error.native_code(), elapsed_ms = started.elapsed().as_millis());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn request_close(
        &mut self,
        tab_id: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving.is_some() || self.pdf.is_some() || self.export_worker.is_some() {
            return;
        }
        let dirty = self
            .tabs
            .iter()
            .any(|tab| tab_id.is_none_or(|id| tab.id == id) && tab.draft.dirty());
        if !dirty {
            if let Some(id) = tab_id {
                self.close_tab(id, cx);
            } else {
                window.remove_window();
            }
            return;
        }
        if window.has_active_dialog(cx) {
            return;
        }
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let dialog = dialog.bg(crate::theme::overlay_background(cx));
            let owner = owner.clone();
            dialog
                .title("放弃未保存的更改？")
                .child("关闭后，未保存的草稿将丢失。")
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().trigger(|button| button.label("继续编辑").outline()),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("markdown-discard-draft")
                                    .label("放弃草稿")
                                    .danger()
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
                            ),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let owner = owner.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if let Some(id) = tab_id {
                                this.close_tab(id, cx);
                            } else {
                                window.remove_window();
                            }
                        });
                    });
                    true
                })
        });
    }

    pub(super) fn mode_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.active_tab();
        if tab.is_some_and(|tab| tab.source_preview.is_some()) {
            return div()
                .flex_none()
                .child(gpui_kit::component::label::Label::new("源码 · 只读"))
                .into_any_element();
        }
        let active = tab.map_or(Mode::Preview, |tab| tab.draft.mode);
        let disabled = tab.is_none() || self.saving.is_some();
        let modes = [
            ("markdown-mode-code", "代码", Mode::Code),
            ("markdown-mode-split", "分栏", Mode::Split),
            ("markdown-mode-preview", "预览", Mode::Preview),
        ];
        let owner = cx.weak_entity();
        let selector = ToggleGroup::new("markdown-reader-mode")
            .segmented()
            .outline()
            .small()
            .disabled(disabled)
            .children(modes.map(|(id, label, mode)| {
                Toggle::new(id)
                    .label(label)
                    .tooltip(label)
                    .checked(mode == active)
            }))
            .on_click(move |next, window, cx| {
                let Some((_, _, requested)) = modes
                    .iter()
                    .zip(next)
                    .find_map(|(mode, &checked)| (checked && mode.2 != active).then_some(*mode))
                else {
                    return;
                };
                let owner = owner.clone();
                window.defer(cx, move |window, cx| {
                    let _ = owner.update(cx, |this, cx| this.set_mode(requested, window, cx));
                });
            });
        div()
            .flex()
            .flex_none()
            .gap_2()
            .child(
                div()
                    .id("markdown-mode-selector-bounds")
                    .debug_selector(|| "markdown-mode-selector".into())
                    .child(selector),
            )
            .child(
                Button::new("markdown-save")
                    .label("保存")
                    .small()
                    .outline()
                    .disabled(!tab.is_some_and(|tab| tab.draft.dirty()) || self.saving.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .into_any_element()
    }

    pub(super) fn render_mode(
        &self,
        tab: &TabDocument,
        viewport: gpui_kit::Size<gpui_kit::Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(source) = &tab.source_preview {
            return source.render(tab.id, self.font, cx);
        }
        match tab.draft.mode {
            Mode::Preview => self.render_document(tab, viewport, cx).into_any_element(),
            Mode::Code | Mode::Split => {
                let source = tab.draft.source.as_ref().expect("active source editor");
                let content = div()
                    .id("markdown-source-editor")
                    .debug_selector(|| "markdown-source-editor".into())
                    .relative()
                    .size_full()
                    .min_h_0()
                    .child(
                        Editor::new(source)
                            .bordered(false)
                            .rounded_none()
                            .bg(presentation::paper(cx).background)
                            .text_size(px(self.font))
                            .line_height(gpui_kit::relative(1.5))
                            .h(gpui_kit::relative(1.))
                            .aria_label("Markdown 源码"),
                    )
                    .child(self.source_probe(tab, cx));
                if tab.draft.mode == Mode::Code {
                    return div().flex_1().min_h_0().child(content).into_any_element();
                }
                self.source_split(tab, viewport, content.into_any_element(), cx)
            }
        }
    }
}

fn suggest_save_as_name(current: &std::path::Path) -> String {
    let stem = current
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "document".into());
    let ext = current
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
        .unwrap_or("md");
    let parent = current.parent();
    for suffix in 0..100 {
        let name = if suffix == 0 {
            format!("{stem}-copy.{ext}")
        } else {
            format!("{stem}-copy-{}.{ext}", suffix + 1)
        };
        if parent.is_none_or(|dir| !dir.join(&name).exists()) {
            return name;
        }
    }
    format!("{stem}-copy.{ext}")
}

fn resolve_save_as_target(current: &std::path::Path, input: &str) -> Option<PathBuf> {
    if input.is_empty() || input.contains('\0') {
        return None;
    }
    let mut path = PathBuf::from(input);
    if !path.is_absolute() {
        let parent = current.parent()?;
        path = parent.join(path);
    }
    if path.extension().is_none() {
        path.set_extension("md");
    }
    Some(path)
}
