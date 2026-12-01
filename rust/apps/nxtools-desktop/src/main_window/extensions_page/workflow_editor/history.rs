use std::{cell::RefCell, rc::Rc};

use gpui_kit::component::{
    Sizable as _,
    alert::Alert,
    form::{Field, Form},
    input::{Input, InputState},
    select::{Select, SelectEvent, SelectItem, SelectState},
};
use gpui_kit::{
    App, AppContext as _, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div, px,
};
use tokio::task::AbortHandle;

use crate::extensions::workflow_trials::WorkflowInputItem;

use super::{WorkflowEditor, button};

#[derive(Clone)]
pub(super) struct HistoryChoice {
    pub(super) item_id: i64,
    pub(super) text: SharedString,
    label: SharedString,
}

impl PartialEq for HistoryChoice {
    fn eq(&self, other: &Self) -> bool {
        self.item_id == other.item_id
    }
}

impl SelectItem for HistoryChoice {
    type Value = Self;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self {
        self
    }
}

#[derive(Clone, Copy, Default)]
enum Status {
    #[default]
    Idle,
    Loading,
    Found(usize),
    Failed(&'static str),
}

#[derive(Default)]
struct Search {
    generation: u64,
    retired: bool,
    status: Status,
    active: Option<AbortHandle>,
}

impl Search {
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(active) = self.active.take() {
            active.abort();
        }
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.invalidate();
    }
}

pub(super) struct HistoryPicker {
    query: Entity<InputState>,
    choice: Entity<SelectState<Vec<HistoryChoice>>>,
    search: RefCell<Search>,
    _selection: Subscription,
}

impl HistoryPicker {
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Rc<Self> {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("按文字搜索剪贴板历史"));
        let choice = cx.new(|cx| SelectState::new(Vec::<HistoryChoice>::new(), None, window, cx));
        let selection = window.subscribe(
            &choice,
            cx,
            |_, _: &SelectEvent<Vec<HistoryChoice>>, window, _| window.refresh(),
        );
        Rc::new(Self {
            query,
            choice,
            search: RefCell::new(Search::default()),
            _selection: selection,
        })
    }

    pub(super) fn selected(&self, cx: &App) -> Option<HistoryChoice> {
        self.choice.read(cx).selected_value().cloned()
    }

    pub(super) fn retire(&self) {
        let mut search = self.search.borrow_mut();
        search.retired = true;
        search.invalidate();
    }

    pub(super) fn load_initial(
        self: &Rc<Self>,
        editor: WeakEntity<WorkflowEditor>,
        revision: u64,
        window: &mut Window,
        cx: &mut App,
    ) {
        if matches!(self.search.borrow().status, Status::Idle) {
            self.search(editor, revision, window, cx);
        }
    }

    fn search(
        self: &Rc<Self>,
        editor: WeakEntity<WorkflowEditor>,
        revision: u64,
        window: &mut Window,
        cx: &mut App,
    ) {
        let generation = {
            let mut search = self.search.borrow_mut();
            if search.retired {
                return;
            }
            search.invalidate();
            search.status = Status::Loading;
            search.generation
        };
        let query = self.query.read(cx).value().trim().to_owned();
        let picker = Rc::downgrade(self);
        window.refresh();
        window.defer(cx, move |window, cx| {
            let Some(form) = picker
                .upgrade()
                .filter(|form| form.is_current(generation, &editor, revision, cx))
            else {
                return;
            };
            let Some(owner) = editor.upgrade() else {
                return;
            };
            let result = owner
                .read(cx)
                .application
                .read(cx)
                .workflow_input_items(query, cx);
            match result {
                Ok(task) => {
                    form.search.borrow_mut().active = Some(task.abort_handle());
                    window
                        .spawn(cx, async move |cx| {
                            let result = task.await.unwrap_or(Err("历史查询中断，请重试。"));
                            let _ = cx.update(move |window, cx| {
                                if let Some(form) = picker.upgrade().filter(|form| {
                                    form.is_current(generation, &editor, revision, cx)
                                }) {
                                    form.apply_result(result, window, cx);
                                }
                            });
                        })
                        .detach();
                }
                Err(reason) => form.apply_result(Err(reason), window, cx),
            }
        });
    }

    fn is_current(
        &self,
        generation: u64,
        editor: &WeakEntity<WorkflowEditor>,
        revision: u64,
        cx: &App,
    ) -> bool {
        let search = self.search.borrow();
        !search.retired
            && search.generation == generation
            && editor.upgrade().is_some_and(|editor| {
                let editor = editor.read(cx);
                editor.dialog_open && editor.authoring_revision() == revision
            })
    }

    pub(super) fn apply_result(
        &self,
        result: Result<Vec<WorkflowInputItem>, &'static str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut search = self.search.borrow_mut();
        if search.retired {
            return;
        }
        search.active = None;
        match result {
            Ok(items) => {
                search.status = Status::Found(items.len());
                let selected = self.selected(cx);
                let mut options: Vec<_> = items
                    .into_iter()
                    .map(|item| HistoryChoice {
                        item_id: item.item_id,
                        label: preview_label(&item.text),
                        text: item.text.into(),
                    })
                    .collect();
                if let Some(mut selected) = selected.filter(|selected| !options.contains(selected))
                {
                    selected.label = format!("已选 · {}", preview_label(&selected.text)).into();
                    options.insert(0, selected);
                }
                self.choice
                    .update(cx, |choice, cx| choice.set_items(options, window, cx));
            }
            Err(reason) => search.status = Status::Failed(reason),
        }
        window.refresh();
    }

    pub(super) fn fields(
        self: &Rc<Self>,
        form: Form,
        editor: WeakEntity<WorkflowEditor>,
        revision: u64,
        required: bool,
        cx: &App,
    ) -> Form {
        let picker = self.clone();
        let hint = match self.search.borrow().status {
            Status::Idle => "可搜索最近的文本记录。".to_owned(),
            Status::Loading => "正在读取剪贴板历史…".to_owned(),
            Status::Found(0) if required => {
                "没有匹配的文本记录。请调整搜索，或先在剪贴板中保留一条文本记录。".into()
            }
            Status::Found(0) => "没有匹配的文本记录。可调整搜索，或使用自定义文本。".into(),
            Status::Found(count) => format!("显示 {count} 条文本记录；可缩小搜索范围。"),
            Status::Failed(_) => "上次选择保留；请重试或缩小搜索范围。".into(),
        };
        let error = match self.search.borrow().status {
            Status::Failed(reason) => Some(reason),
            _ => None,
        };
        let selected = self.selected(cx);
        let form = form.child(
            Field::new()
                .label("搜索剪贴板历史")
                .description(hint)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().min_w_0().flex_1().child(Input::new(&self.query)))
                        .child(button("workflow-history-search", "搜索").on_click(
                            move |_, window, cx| {
                                picker.search(editor.clone(), revision, window, cx)
                            },
                        )),
                ),
        );
        let form = if let Some(reason) = error {
            form.child(
                Field::new().child(Alert::error("workflow-history-query-error", reason).small()),
            )
        } else {
            form
        };
        let form = form.child(
            Field::new().label("文本记录").required(required).child(
                div()
                    .id("workflow-history-choice")
                    .debug_selector(|| "workflow-history-choice".into())
                    .child(
                        Select::new(&self.choice)
                            .cleanable(true)
                            .placeholder("选择一条文本记录"),
                    ),
            ),
        );
        if let Some(selected) = selected {
            form.child(
                Field::new().label("历史文本预览").child(
                    div()
                        .id("workflow-history-preview")
                        .debug_selector(|| "workflow-history-preview".into())
                        .max_h(px(92.))
                        .overflow_y_scroll()
                        .whitespace_normal()
                        .child(selected.text),
                ),
            )
        } else {
            form
        }
    }

    #[cfg(test)]
    pub(super) fn select_first(&self, window: &mut Window, cx: &mut App) {
        self.choice.update(cx, |choice, cx| {
            choice.set_selected_index(
                Some(gpui_kit::component::IndexPath::default().row(0)),
                window,
                cx,
            )
        });
        window.refresh();
    }
}

fn preview_label(text: &str) -> SharedString {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = compact.chars();
    let mut label: String = chars.by_ref().take(48).collect();
    if chars.next().is_some() {
        label.push('…');
    }
    if label.is_empty() {
        "（空白文本）".into()
    } else {
        label.into()
    }
}
