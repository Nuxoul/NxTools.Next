//! One explicit history action. The original panel owns selection, cancellation and dispatch.
use super::*;
use crate::clipboard_worker::ClipboardCaptureWorkerHandle;
use crate::ui::metrics::{RADIUS_FLOATING, ordinary_rem};
use crate::ui::typography::{LINE_HEIGHT_LABEL, TEXT_LABEL, TEXT_TITLE, UI_MONO_FONT_FAMILY};
use gpui_kit::FontWeight;
use gpui_kit::component::{
    Disableable as _, label::Label, list::ListItem, spinner::Spinner, tag::Tag,
};
use nxtools_clipboard::quick_actions::smart_paste::usable;
use nxtools_clipboard::{MAX_QUICK_ACTION_TEXT_BYTES, action_text_payload};
use nxtools_protocol::ForegroundContext;
use std::cell::Cell;
use uuid::Uuid;

const STALE: &str = "记录、选择或目标窗口已改变，请重新打开智能粘贴";
const LIMIT: &str = "内容为空、含空字符或超过 2 MB，无法智能粘贴";
const PREVIEW_CHAR_LIMIT: usize = 1200;

fn loading_indicator(cx: &App) -> gpui_kit::AnyElement {
    if crate::ui::motion::motion_allowed(cx) {
        Spinner::new().xsmall().into_any_element()
    } else {
        Icon::new(MaterialIcon::ProgressActivity)
            .size(ordinary_rem(14.0))
            .into_any_element()
    }
}

fn option_icon(row: &OptionRow) -> MaterialIcon {
    match row.kind {
        Kind::Ocr => MaterialIcon::Image,
        Kind::Merge => MaterialIcon::History,
        Kind::Local => {
            if row.label.contains("Markdown")
                || row.label.contains("CSV")
                || row.label.contains("JSON")
            {
                MaterialIcon::DataObject
            } else if row.label.contains("路径") {
                MaterialIcon::Folder
            } else {
                MaterialIcon::TextFields
            }
        }
    }
}

fn transport_text(text: String, hwnd: i64, focus: i64) -> Result<String, &'static str> {
    use nxtools_protocol::{Envelope, MAX_FRAME_BYTES, Message, PasteTextCommand, PlatformCommand};
    const TOO_LARGE: &str = "结果超过 1 MiB 传输限制，请选择更短的结果或减少合并条目";
    if !usable(&text) {
        return Err(LIMIT);
    }
    // Even the longest JSON escape takes at most six bytes per input byte.
    if text.len() <= (MAX_FRAME_BYTES - 512) / 6 {
        return Ok(text);
    }
    if text.len() > MAX_FRAME_BYTES {
        return Err(TOO_LARGE);
    }
    let command = PlatformCommand::PasteText(PasteTextCommand {
        text: text.clone(),
        target_window_handle: hwnd,
        target_focus_window_handle: focus,
        paste_after_write: true,
    });
    Envelope::new(Message::PlatformCommand(command))
        .encode_line()
        .map_err(|_| TOO_LARGE)?;
    Ok(text)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Local,
    Merge,
    Ocr,
}

struct OptionRow {
    kind: Kind,
    label: String,
    output: Result<String, &'static str>,
}

pub(super) struct SmartPaste {
    id: Uuid,
    started: Instant,
    session: Uuid,
    generation: u64,
    target: ForegroundContext,
    item_id: i64,
    source: String,
    queue: Vec<i64>,
    rows: Vec<OptionRow>,
    selected: usize,
    scroll: ScrollHandle,
    message: Option<&'static str>,
    cancel: Rc<Cell<bool>>,
    ocr_pending: bool,
    sent: bool,
}

// Confirm against active rows, not a stale queue snapshot or a truncated summary.
pub(super) struct Dispatch {
    pub session: Uuid,
    pub queue: Vec<i64>,
    pub ocr: bool,
    item_id: i64,
    source: String,
    cancel: Rc<Cell<bool>>,
}

impl Dispatch {
    pub async fn recheck(&self, worker: &ClipboardCaptureWorkerHandle) -> anyhow::Result<()> {
        let current = if self.queue.is_empty() {
            let item = worker
                .active_item_async(self.item_id)
                .await
                .map_err(|_| anyhow::anyhow!(STALE))?;
            action_text_payload(&item, ClipboardAction::PlainText).unwrap_or_default()
        } else {
            merge(worker, &self.queue, &self.cancel)
                .await
                .map_err(|_| anyhow::anyhow!(STALE))?
        };
        anyhow::ensure!(!self.cancel.get() && current == self.source, STALE);
        Ok(())
    }
}

async fn merge(
    worker: &ClipboardCaptureWorkerHandle,
    ids: &[i64],
    cancel: &Cell<bool>,
) -> Result<String, &'static str> {
    let mut merged = String::new();
    for &id in ids {
        if cancel.get() {
            return Err(STALE);
        }
        let item = worker
            .active_item_async(id)
            .await
            .map_err(|_| "队列中有记录已失效，请重新选择")?;
        let text = action_text_payload(&item, ClipboardAction::PlainText).ok_or(LIMIT)?;
        if !merged.is_empty() {
            merged.push_str("\r\n");
        }
        if !usable(&text) || merged.len() + text.len() > MAX_QUICK_ACTION_TEXT_BYTES {
            return Err(LIMIT);
        }
        merged.push_str(&text);
    }
    Ok(merged)
}

impl ClipboardPanel {
    pub(super) fn open_smart_paste(
        &mut self,
        item_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.hover_preview_ready() {
            return;
        }
        let index = self
            .entries
            .borrow()
            .iter()
            .position(|item| item.id == item_id);
        let Some(index) = index else {
            self.set_operation_status_error(STALE.into(), cx);
            return;
        };
        self.dismiss_preview_for_input("smart_paste", cx);
        self.selected_entry_index = Some(index);
        self.focus_scope.focus(window, cx);
        let mut queue = Vec::new();
        if self.paste_queue.len > 1 && self.paste_queue.positions.contains_key(&item_id) {
            queue.extend(self.paste_queue.positions.keys().copied());
            queue.sort_unstable_by_key(|id| self.paste_queue.positions[id]);
        }
        let id = Uuid::new_v4();
        let cancel = Rc::new(Cell::new(false));
        let missing_target =
            self.target.window_handle == 0 || self.target.process_id == std::process::id();
        self.smart_paste = Some(SmartPaste {
            id,
            started: Instant::now(),
            session: self.session_id,
            generation: self.query_dispatch_generation,
            target: self.target.clone(),
            item_id,
            source: String::new(),
            queue: queue.clone(),
            rows: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            cancel: cancel.clone(),
            message: missing_target.then_some("原目标窗口不可用，请从目标窗口重新打开剪贴板"),
            ocr_pending: false,
            sent: false,
        });
        info!(event = "clipboard.smart_paste.started", correlation_id = %id,
            session_id = %self.session_id, selected_count = queue.len().max(1));
        cx.notify();
        if missing_target {
            warn!(event = "clipboard.smart_paste.rejected", correlation_id = %id, reason = "missing_target");
            return;
        }
        let worker = self.history_worker.clone();
        let background = cx.background_executor().clone();
        let hwnd = self.target.window_handle;
        let focus = self.target.focus_window_handle;
        cx.spawn(async move |panel, cx| {
            let result = async {
                let item = worker.active_item_async(item_id).await.map_err(|_| STALE)?;
                if cancel.get() { return Err(STALE); }
                let image = item.kind == ClipboardKind::Image;
                let (source, mut rows) = background.spawn(async move {
                    let source = action_text_payload(&item, ClipboardAction::PlainText).unwrap_or_default();
                    let rows = crate::clipboard::smart_paste::choices(&item).into_iter().map(|value| OptionRow {
                        kind: Kind::Local, label: value.label.into(),
                        output: transport_text(value.text, hwnd, focus),
                    }).collect::<Vec<_>>();
                    (source, rows)
                }).await;
                if rows.is_empty() { return Err(LIMIT); }
                if !queue.is_empty() {
                    rows.push(OptionRow {
                        kind: Kind::Merge, label: format!("按队列顺序合并 {} 项", queue.len()),
                        output: merge(&worker, &queue, &cancel).await
                            .and_then(|text| transport_text(text, hwnd, focus)),
                    });
                }
                Ok((source, rows, image))
            }.await;
            let _ = panel.update(cx, |panel, cx| {
                if !panel.smart_current(id) { return; }
                let Some(state) = panel.smart_paste.as_mut() else { return };
                match result {
                    Ok((source, mut rows, image)) => {
                        if image {
                            rows.insert(0, OptionRow {
                                kind: Kind::Ocr,
                                label: "识别图片文字（OCR）".into(),
                                output: Err("请在剪贴板设置中安装本地 OCR 扩展包"),
                            });
                        }
                        state.source = source;
                        state.rows = rows;
                        info!(event = "clipboard.smart_paste.transformed", correlation_id = %id,
                            choices = state.rows.len(), elapsed_ms = state.started.elapsed().as_millis() as u64);
                        if image {
                            panel.request_smart_ocr(cx);
                        }
                    }
                    Err(reason) => {
                        state.message = Some(reason);
                        warn!(event = "clipboard.smart_paste.rejected", correlation_id = %id,
                            reason, elapsed_ms = state.started.elapsed().as_millis() as u64);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn smart_current(&self, id: Uuid) -> bool {
        self.smart_paste.as_ref().is_some_and(|state| {
            self.is_open
                && !self.search_pending
                && self.query_error.is_none()
                && !state.cancel.get()
                && state.id == id
                && state.session == self.session_id
                && state.generation == self.query_dispatch_generation
                && state.target == self.target
                && self
                    .selected_entry_index
                    .and_then(|i| self.entries.borrow().get(i).map(|e| e.id))
                    == Some(state.item_id)
                && (state.queue.is_empty()
                    || (self.paste_queue.len == state.queue.len()
                        && state
                            .queue
                            .iter()
                            .enumerate()
                            .all(|(i, id)| self.paste_queue.positions.get(id) == Some(&(i + 1)))))
        })
    }

    pub(super) fn smart_paste_text(&self) -> Option<&str> {
        let state = self.smart_paste.as_ref()?;
        let row = state.rows.get(state.selected)?;
        if !self.smart_current(state.id) || (row.kind == Kind::Ocr && !self.ocr_available) {
            return None;
        }
        row.output.as_deref().ok()
    }

    fn select_smart(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.smart_paste.as_mut() else {
            return;
        };
        if self.pending_action.is_some() || state.rows.is_empty() || state.cancel.get() {
            return;
        }
        state.selected = index.min(state.rows.len() - 1);
        state.scroll.scroll_to_item(state.selected);
        self.focus_scope.focus(window, cx);
        self.request_smart_ocr(cx);
        cx.notify();
    }

    fn request_smart_ocr(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.smart_paste.as_mut() else {
            return;
        };
        let row = &mut state.rows[state.selected];
        if row.kind == Kind::Ocr && row.output.is_err() && !state.ocr_pending && self.ocr_available
        {
            row.output = Err("正在识别图片文字…");
            state.ocr_pending = true;
            let (id, session, path) = (state.id, state.session, PathBuf::from(&state.source));
            let panel = cx.entity().downgrade();
            let cancel = state.cancel.clone();
            schedule_entity_update(
                self.application.clone(),
                move |app, cx| {
                    if !cancel.get() {
                        app.prepare_smart_ocr(session, id, path, panel, cx);
                    }
                },
                cx,
            );
        }
    }

    pub(crate) fn receive_smart_ocr(
        &mut self,
        id: Uuid,
        result: Result<String, &'static str>,
        cx: &mut Context<Self>,
    ) {
        if !self.smart_current(id) {
            return;
        }
        let Some(state) = self.smart_paste.as_mut() else {
            return;
        };
        if !state.ocr_pending {
            return;
        }
        state.ocr_pending = false;
        if let Some(row) = state.rows.iter_mut().find(|row| row.kind == Kind::Ocr) {
            row.output = result.and_then(|text| {
                transport_text(
                    text,
                    state.target.window_handle,
                    state.target.focus_window_handle,
                )
            });
            info!(event = "clipboard.smart_paste.ocr", correlation_id = %id,
                success = row.output.is_ok(), elapsed_ms = state.started.elapsed().as_millis() as u64);
        }
        cx.notify();
    }

    fn confirm_smart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_action.is_some() {
            return;
        }
        let Some(text) = self.smart_paste_text() else {
            cx.notify();
            return;
        };
        let Some(state) = self.smart_paste.as_ref() else {
            return;
        };
        let Some(mut entry) = self
            .selected_entry_index
            .and_then(|index| self.entries.borrow().get(index).cloned())
        else {
            return;
        };
        entry.kind = ClipboardKind::Text;
        entry.text = text.to_owned();
        self.activate_entry_correlated(&entry, ClipboardAction::PlainText, window, state.id, cx);
        cx.notify();
    }

    pub(super) fn smart_dispatch(&self, id: Uuid) -> Option<Dispatch> {
        let state = self.smart_paste.as_ref()?;
        let row = state.rows.get(state.selected)?;
        if state.id != id {
            return None;
        }
        let text = self.smart_paste_text()?;
        let merged = row.kind == Kind::Merge;
        Some(Dispatch {
            session: state.session,
            item_id: state.item_id,
            cancel: state.cancel.clone(),
            queue: if merged {
                state.queue.clone()
            } else {
                Vec::new()
            },
            source: if merged {
                text.to_owned()
            } else {
                state.source.clone()
            },
            ocr: row.kind == Kind::Ocr,
        })
    }

    pub(super) fn smart_sent(&mut self, id: Uuid) {
        if let Some(state) = self.smart_paste.as_mut().filter(|state| state.id == id) {
            state.sent = true;
            info!(event = "clipboard.smart_paste.dispatched", correlation_id = %id,
                elapsed_ms = state.started.elapsed().as_millis() as u64);
        }
    }

    pub(super) fn invalidate_smart_route(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.smart_paste.as_mut() else {
            return;
        };
        if state.sent || state.cancel.replace(true) {
            return;
        }
        state.message = Some(STALE);
        let id = state.id;
        info!(event = "clipboard.smart_paste.invalidated", correlation_id = %id,
            reason = "target_or_queue_changed", elapsed_ms = state.started.elapsed().as_millis() as u64);
        if std::mem::take(&mut state.ocr_pending) {
            schedule_entity_update(
                self.application.clone(),
                move |app, _| app.cancel_smart_ocr(id),
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn end_smart_paste(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        let Some(state) = self.smart_paste.take() else {
            return;
        };
        state.cancel.set(true);
        let id = state.id;
        if state.ocr_pending {
            schedule_entity_update(
                self.application.clone(),
                move |app, _| app.cancel_smart_ocr(id),
                cx,
            );
        }
        info!(event = "clipboard.smart_paste.result", correlation_id = %id, reason,
            elapsed_ms = state.started.elapsed().as_millis() as u64);
        if self.is_open && !matches!(reason, "success" | "cancelled") {
            let source = self.notification_source;
            let session = state.session;
            let panel = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = source.update(cx, |_, window, app| {
                    if window.is_window_active() {
                        let _ = panel.update(app, |panel, cx| {
                            panel.focus_search_for_session(session, window, cx)
                        });
                    }
                });
            });
        }
        cx.notify();
    }

    fn cancel_smart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.smart_paste.as_ref() else {
            return;
        };
        if state.sent {
            return;
        }
        if self.pending_action.is_some_and(|(id, _, _)| id == state.id) {
            self.pending_action = None;
            self.pending_action_started_at = None;
            self.status = PanelStatus::Ready(String::new());
        }
        self.end_smart_paste("cancelled", cx);
        self.focus_search_input(window, cx);
    }

    pub(super) fn smart_key(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.smart_paste.as_ref() else {
            return;
        };
        if event.keystroke.modifiers.modified() {
            return;
        }
        let index = state.selected;
        let count = state.rows.len();
        match event.keystroke.key.as_str() {
            "escape" => self.cancel_smart(window, cx),
            "up" => self.select_smart(index.saturating_sub(1), window, cx),
            "down" => self.select_smart(index + 1, window, cx),
            "enter" if self.focus_scope.is_focused(window) || window.focused(cx).is_none() => {
                self.confirm_smart(window, cx);
            }
            digit
                if digit.len() == 1
                    && digit
                        .as_bytes()
                        .first()
                        .is_some_and(|byte| (b'1'..=b'9').contains(byte)) =>
            {
                let chosen = (digit.as_bytes()[0] - b'1') as usize;
                if chosen < count {
                    self.select_smart(chosen, window, cx);
                } else {
                    return;
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn render_smart_paste(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let state = self
            .smart_paste
            .as_ref()
            .expect("smart paste panel is open");
        let theme = self.theme;
        let busy = self.pending_action.is_some();
        let selected = state.selected;
        let current = self.smart_current(state.id);
        let available = self.smart_paste_text();
        let target_missing =
            state.target.window_handle == 0 || state.target.process_id == std::process::id();
        let target_label = if target_missing {
            "目标不可用".to_owned()
        } else {
            let name = state.target.process_name.trim();
            if name.is_empty() {
                "→ 目标窗口".to_owned()
            } else {
                format!("→ {name}")
            }
        };
        let target_badge = if target_missing {
            Tag::warning().xsmall().child(target_label)
        } else {
            Tag::secondary().xsmall().child(target_label)
        };

        let header = div()
            .debug_selector(|| "smart-paste-header".into())
            .flex_shrink_0()
            .h(ordinary_rem(38.0))
            .px_2p5()
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Button::new("smart-paste-back")
                            .debug_selector(|| "smart-paste-back".into())
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(MaterialIcon::ChevronLeft).size(ordinary_rem(14.0)))
                            .accessibility_label("返回剪贴板列表")
                            .tooltip("返回剪贴板列表 (Esc)")
                            .disabled(state.sent)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                panel.cancel_smart(window, cx);
                            })),
                    )
                    .child(
                        Icon::new(MaterialIcon::ContentPaste)
                            .size(ordinary_rem(14.0))
                            .text_color(theme.accent),
                    )
                    .child(
                        Label::new("智能粘贴")
                            .text_size(ordinary_rem(TEXT_TITLE))
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(124.0))
                    .overflow_hidden()
                    .child(target_badge),
            );

        let options_meta = if !state.queue.is_empty() {
            format!(
                "队列 {} 项 · {} 种方式",
                state.queue.len(),
                state.rows.len()
            )
        } else if !state.rows.is_empty() {
            format!("{} 种方式", state.rows.len())
        } else {
            "加载中".to_owned()
        };

        let rows = state.rows.iter().enumerate().map(|(i, row)| {
            let is_selected = i == selected;
            let ocr_missing = row.kind == Kind::Ocr && !self.ocr_available;
            let row_disabled = busy || ocr_missing;
            let row_unavailable =
                row.output.is_err() && !(row.kind == Kind::Ocr && state.ocr_pending);
            let icon_color = if row_disabled {
                theme.text_muted
            } else if is_selected {
                theme.accent
            } else {
                theme.icon_muted
            };
            let trailing: Option<gpui_kit::AnyElement> = if ocr_missing {
                Some(Tag::secondary().xsmall().child("未安装").into_any_element())
            } else if row.kind == Kind::Ocr && state.ocr_pending {
                Some(loading_indicator(cx))
            } else if row_unavailable {
                Some(Tag::warning().xsmall().child("不可用").into_any_element())
            } else if is_selected {
                Some(
                    Icon::new(MaterialIcon::Check)
                        .size(ordinary_rem(13.0))
                        .text_color(theme.accent)
                        .into_any_element(),
                )
            } else {
                None
            };
            ListItem::new(("smart-paste-option", i as u64))
                .debug_selector(move || format!("smart-paste-option-{i}"))
                .rounded(px(RADIUS_CONTROL))
                .px_2()
                .py_1()
                .accessibility_label(row.label.clone())
                .selected(is_selected)
                .disabled(row_disabled)
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(i < 9, |line| {
                            line.child(
                                div()
                                    .flex_none()
                                    .w(ordinary_rem(16.0))
                                    .h(ordinary_rem(16.0))
                                    .rounded(px(RADIUS_CONTROL))
                                    .bg(if is_selected {
                                        theme.accent_soft
                                    } else {
                                        theme.surface_raised
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(UI_MONO_FONT_FAMILY)
                                    .text_size(ordinary_rem(TEXT_META))
                                    .text_color(if is_selected {
                                        theme.accent
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(format!("{}", i + 1)),
                            )
                        })
                        .child(
                            Icon::new(option_icon(row))
                                .size(ordinary_rem(14.0))
                                .text_color(icon_color),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new(row.label.clone())
                                    .text_size(ordinary_rem(TEXT_BODY))
                                    .truncate(),
                            ),
                        )
                        .when_some(trailing, |line, badge| {
                            line.child(div().flex_none().child(badge))
                        }),
                )
                .on_click(
                    cx.listener(move |panel, _, window, cx| panel.select_smart(i, window, cx)),
                )
        });

        let options_section = div()
            .flex_shrink_0()
            .px_2p5()
            .pt_2()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_0p5()
                    .child(
                        div()
                            .text_size(ordinary_rem(TEXT_LABEL))
                            .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child("粘贴方式"),
                    )
                    .child(
                        div()
                            .text_size(ordinary_rem(TEXT_META))
                            .text_color(theme.text_muted)
                            .child(options_meta),
                    ),
            )
            .child(
                div()
                    .id("smart-paste-options")
                    .debug_selector(|| "smart-paste-options".into())
                    .w_full()
                    .max_h(px(144.0))
                    .p_1()
                    .rounded(px(RADIUS_FLOATING))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .overflow_y_scroll()
                    .track_scroll(&state.scroll)
                    .child(div().flex().flex_col().gap_0p5().children(rows)),
            );

        let (preview_metrics, preview_card_body) = if let Some(message) = state.message {
            (
                None,
                div()
                    .p_2()
                    .child(Alert::warning("smart-paste-message", message).small())
                    .into_any_element(),
            )
        } else if !current {
            (
                None,
                div()
                    .p_2()
                    .child(Alert::warning("smart-paste-stale", STALE).small())
                    .into_any_element(),
            )
        } else if busy {
            (
                None,
                div()
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(ordinary_rem(TEXT_BODY))
                    .text_color(theme.text_secondary)
                    .child(loading_indicator(cx))
                    .child("正在粘贴到目标窗口…")
                    .into_any_element(),
            )
        } else if let Some(text) = available {
            let char_count = text.chars().count();
            let line_count = if text.is_empty() {
                0
            } else {
                text.lines().count().max(1)
            };
            let sample: String = text.chars().take(PREVIEW_CHAR_LIMIT).collect();
            let truncated = sample.len() < text.len();
            let metrics = format!("{char_count} 字 · {line_count} 行");
            let body = div()
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(("smart-paste-preview", selected as u64))
                        .debug_selector(|| "smart-paste-preview-body".into())
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px_2p5()
                        .py_2()
                        .text_size(ordinary_rem(TEXT_BODY))
                        .line_height(ordinary_rem(LINE_HEIGHT_BODY))
                        .text_color(theme.text)
                        .whitespace_normal()
                        .child(sample),
                )
                .when(truncated, |card| {
                    card.child(
                        div()
                            .flex_shrink_0()
                            .px_2p5()
                            .py_1()
                            .border_t_1()
                            .border_color(theme.border_subtle)
                            .bg(theme.surface_raised)
                            .text_size(ordinary_rem(TEXT_META))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "仅预览前 {PREVIEW_CHAR_LIMIT} 字 · 粘贴时发送完整 {char_count} 字"
                            )),
                    )
                })
                .into_any_element();
            (Some(metrics), body)
        } else if state.rows.is_empty() || state.ocr_pending {
            let label = if state.ocr_pending {
                "正在识别图片文字…"
            } else {
                "正在准备预览…"
            };
            (
                None,
                div()
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(ordinary_rem(TEXT_BODY))
                    .text_color(theme.text_secondary)
                    .child(loading_indicator(cx))
                    .child(label)
                    .into_any_element(),
            )
        } else {
            let reason = state
                .rows
                .get(selected)
                .and_then(|row| row.output.as_ref().err().copied())
                .unwrap_or("本地 OCR 扩展包不可用");
            let alert = if reason.contains("OCR") {
                Alert::info("smart-paste-row-status", reason).small()
            } else {
                Alert::warning("smart-paste-row-status", reason).small()
            };
            (None, div().p_2().child(alert).into_any_element())
        };

        let preview_section = div()
            .flex_1()
            .min_h_0()
            .px_2p5()
            .pt_2()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_0p5()
                    .child(
                        div()
                            .text_size(ordinary_rem(TEXT_LABEL))
                            .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child("结果预览"),
                    )
                    .when_some(preview_metrics, |bar, metrics| {
                        bar.child(
                            div()
                                .font_family(UI_MONO_FONT_FAMILY)
                                .text_size(ordinary_rem(TEXT_META))
                                .text_color(theme.text_muted)
                                .child(metrics),
                        )
                    }),
            )
            .child(
                div()
                    .debug_selector(|| "smart-paste-preview-card".into())
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .rounded(px(RADIUS_FLOATING))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .overflow_hidden()
                    .child(preview_card_body),
            );

        let footer = div()
            .debug_selector(|| "smart-paste-footer".into())
            .flex_shrink_0()
            .mt_2()
            .px_2p5()
            .py_2()
            .border_t_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(ordinary_rem(TEXT_META))
                    .text_color(theme.text_muted)
                    .child("↑↓/1-9 选择 · Enter 粘贴"),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("smart-paste-cancel")
                            .debug_selector(|| "smart-paste-cancel".into())
                            .label("取消")
                            .outline()
                            .disabled(state.sent)
                            .on_click(
                                cx.listener(|panel, _, window, cx| panel.cancel_smart(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("smart-paste-confirm")
                            .debug_selector(|| "smart-paste-confirm".into())
                            .label("粘贴")
                            .primary()
                            .disabled(busy || available.is_none())
                            .on_click(
                                cx.listener(|panel, _, window, cx| panel.confirm_smart(window, cx)),
                            ),
                    ),
            );

        let content = div()
            .id("smart-paste")
            .track_focus(&self.focus_scope)
            .size_full()
            .flex()
            .flex_col()
            .text_color(theme.text)
            .child(header)
            .child(options_section)
            .child(preview_section)
            .child(footer);
        panel_window_frame(theme, content, popup_surface::corners(window, cx))
    }
}

#[test]
fn smart_paste_checks_encoded_frame_not_only_raw_text_bytes() {
    let sample = "中".repeat(100_000);
    assert_eq!(
        transport_text(sample.clone(), 42, 43).expect("fits frame"),
        sample
    );
    let escaped = "\"".repeat(nxtools_protocol::MAX_FRAME_BYTES / 2);
    assert!(transport_text(escaped, 42, 43).is_err());
}
