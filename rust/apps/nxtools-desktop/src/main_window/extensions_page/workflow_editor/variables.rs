use super::{
    WorkflowEditor, button,
    dialogs::{actions, scroll_body, textarea},
    input,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IndexPath, Sizable as _, StyledExt as _,
    alert::Alert,
    dialog::Dialog,
    form::{Field, Form},
    input::{Input, InputState, Textarea, TextareaState},
    list::ListItem,
    menu::{DropdownMenu as _, PopupMenuItem},
    select::{Select, SelectEvent, SelectState},
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};
use nxtools_extensions::workflow::{WorkflowValue, WorkflowValueType, WorkflowVariable};
use std::{cell::RefCell, rc::Rc};
use uuid::Uuid;

pub(super) type Choices = Entity<SelectState<Vec<SharedString>>>;

pub(super) fn choices(
    labels: Vec<SharedString>,
    selected: usize,
    window: &mut Window,
    cx: &mut App,
) -> Choices {
    cx.new(|cx| SelectState::new(labels, Some(IndexPath::default().row(selected)), window, cx))
}

pub(super) fn selected(select: &Choices, cx: &App) -> usize {
    select
        .read(cx)
        .selected_index(cx)
        .map_or(0, |index| index.row)
}

pub(super) fn refresh_selection(
    select: &Choices,
    window: &mut Window,
    cx: &mut App,
) -> Subscription {
    window.subscribe(
        select,
        cx,
        |_, _: &SelectEvent<Vec<SharedString>>, window, _| window.refresh(),
    )
}

pub(super) const TYPES: [WorkflowValueType; 4] = [
    WorkflowValueType::Text,
    WorkflowValueType::Boolean,
    WorkflowValueType::Number,
    WorkflowValueType::TextList,
];
pub(super) fn type_label(kind: WorkflowValueType) -> &'static str {
    match kind {
        WorkflowValueType::Text => "文本",
        WorkflowValueType::Boolean => "布尔",
        WorkflowValueType::Number => "整数",
        WorkflowValueType::TextList => "文本列表",
    }
}

pub(super) fn value_summary(value: &WorkflowValue) -> String {
    match value {
        WorkflowValue::Text(text) => {
            if text.is_empty() {
                "（空文本）".into()
            } else {
                text.clone()
            }
        }
        WorkflowValue::Boolean(value) => if *value { "是" } else { "否" }.into(),
        WorkflowValue::Number(value) => value.to_string(),
        WorkflowValue::TextList(items) => format!("{} 项 · {}", items.len(), items.join("；")),
    }
}

pub(super) struct ValueFields {
    text: Entity<TextareaState>,
    boolean: Choices,
    number: Entity<InputState>,
    list: Entity<TextareaState>,
    original_list: Vec<String>,
}
impl ValueFields {
    pub(super) fn new(value: &WorkflowValue, window: &mut Window, cx: &mut App) -> Self {
        let text = if let WorkflowValue::Text(value) = value {
            value.clone()
        } else {
            String::new()
        };
        let number = if let WorkflowValue::Number(value) = value {
            *value
        } else {
            0
        };
        let original_list = if let WorkflowValue::TextList(items) = value {
            items.clone()
        } else {
            Vec::new()
        };
        Self {
            text: textarea(text, window, cx),
            boolean: choices(
                vec!["否（false）".into(), "是（true）".into()],
                usize::from(matches!(value, WorkflowValue::Boolean(true))),
                window,
                cx,
            ),
            number: input(number.to_string(), window, cx),
            list: textarea(original_list.join("\n"), window, cx),
            original_list,
        }
    }
    pub(super) fn fields(&self, form: Form, kind: WorkflowValueType, label: &'static str) -> Form {
        let field = Field::new().label(label);
        form.child(match kind {
            WorkflowValueType::Text => field.child(Textarea::new(&self.text).h(px(76.))),
            WorkflowValueType::Boolean => field.child(Select::new(&self.boolean)),
            WorkflowValueType::Number => field.child(Input::new(&self.number)),
            WorkflowValueType::TextList => field
                .description("每行一项；留空表示空列表。")
                .child(Textarea::new(&self.list).h(px(88.))),
        })
    }
    pub(super) fn observe(&self, subs: &mut Vec<Subscription>, cx: &mut Context<WorkflowEditor>) {
        super::dialogs::observe_inline(&self.text, subs, cx);
        super::dialogs::observe_inline(&self.boolean, subs, cx);
        super::dialogs::observe_inline(&self.number, subs, cx);
        super::dialogs::observe_inline(&self.list, subs, cx);
    }

    pub(super) fn value(&self, kind: WorkflowValueType, cx: &App) -> Result<WorkflowValue, String> {
        Ok(match kind {
            WorkflowValueType::Text => WorkflowValue::Text(self.text.read(cx).value().to_string()),
            WorkflowValueType::Boolean => WorkflowValue::Boolean(selected(&self.boolean, cx) == 1),
            WorkflowValueType::Number => WorkflowValue::Number(
                self.number
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .map_err(|_| "请输入有效整数。")?,
            ),
            WorkflowValueType::TextList => {
                let raw = self.list.read(cx).value().to_string();
                let items = if raw == self.original_list.join("\n") {
                    self.original_list.clone()
                } else if raw.is_empty() {
                    Vec::new()
                } else {
                    raw.split('\n').map(str::to_owned).collect()
                };
                WorkflowValue::TextList(items)
            }
        })
    }
}

impl WorkflowEditor {
    pub(super) fn render_variables(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.variable_search.read(cx).value().trim().to_lowercase();
        let locked = self.locked() || self.dialog_open;
        let current = self.variable_selection;
        let mut list = div()
            .id("workflow-variable-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let mut matched = 0;
        for variable in
            self.definition().variables.iter().filter(|variable| {
                query.is_empty() || variable.name.to_lowercase().contains(&query)
            })
        {
            matched += 1;
            let id = variable.id;
            let name = variable.name.clone();
            list = list.child(
                ListItem::new(id.to_string())
                    .h(px(28.))
                    .py_0()
                    .selected(current == Some(id))
                    .debug_selector(move || format!("workflow-variable-{id}"))
                    .accessibility_label(format!("变量 {name}"))
                    .on_click(
                        cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                            this.variable_selection = Some(id);
                            if event.click_count() == 2 {
                                this.open_variable(Some(id), window, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .w_full()
                            .child(div().truncate().flex_1().child(name))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(type_label(variable.default.value_type())),
                            ),
                    ),
            );
        }
        if matched == 0 {
            list = list.child(
                div()
                    .py_4()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.definition().variables.is_empty() {
                        "暂无变量。新建变量后，可在步骤中选择输入或保存输出。"
                    } else {
                        "没有匹配的变量"
                    }),
            );
        }
        let mut panel = div()
            .id("workflow-variables")
            .debug_selector(|| "workflow-variables".into())
            .flex()
            .flex_col()
            .gap_1()
            .size_full()
            .min_h_0()
            .min_w_0()
            .p_2()
            .child(
                div()
                    .font_semibold()
                    .child(format!("变量 · {}", self.definition().variables.len())),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.variable_search)),
                    )
                    .child(
                        button("workflow-variable-add", "新建")
                            .debug_selector(|| "workflow-variable-add".into())
                            .disabled(locked || self.definition().variables.len() >= 64)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_variable(None, window, cx)
                            })),
                    ),
            )
            .children(
                self.operation_error
                    .clone()
                    .map(|error| Alert::error("workflow-variable-operation-error", error).small()),
            )
            .child(list);
        if current.is_some() {
            let view = cx.weak_entity();
            let index = self
                .definition()
                .variables
                .iter()
                .position(|variable| Some(variable.id) == current)
                .unwrap_or(0);
            let count = self.definition().variables.len();
            panel = panel.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("workflow-variable-edit", "编辑")
                            .debug_selector(|| "workflow-variable-edit".into())
                            .disabled(locked)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_variable(this.variable_selection, window, cx)
                            })),
                    )
                    .child(
                        button("workflow-variable-delete", "删除")
                            .debug_selector(|| "workflow-variable-delete".into())
                            .disabled(locked)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.delete_current_variable(cx)),
                            ),
                    )
                    .child(
                        button("workflow-variable-order", "排序")
                            .disabled(locked)
                            .dropdown_menu(move |menu, _, _| {
                                let mut menu = menu;
                                for (down, label, disabled) in [
                                    (false, "上移", index == 0),
                                    (true, "下移", index + 1 >= count),
                                ] {
                                    let view = view.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(label).disabled(disabled).on_click(
                                            move |_, _, cx| {
                                                let view = view.clone();
                                                cx.defer(move |cx| {
                                                    let _ = view.update(cx, |editor, cx| {
                                                        editor.move_current_variable(down, cx)
                                                    });
                                                });
                                            },
                                        ),
                                    );
                                }
                                menu
                            }),
                    ),
            );
        }
        panel
    }

    pub(super) fn open_variable(
        &mut self,
        id: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked() || self.dialog_open {
            return;
        }
        let variable = match id {
            Some(id) => match self
                .definition()
                .variables
                .iter()
                .find(|variable| variable.id == id)
            {
                Some(variable) => variable.clone(),
                None => return,
            },
            None => WorkflowVariable {
                id: Uuid::new_v4(),
                name: String::new(),
                default: WorkflowValue::Text(String::new()),
            },
        };
        self.variable_dialog = true;
        self.open_dialog(window, cx, move |view, window, cx| {
            let name = input(variable.name.clone(), window, cx);
            let index = TYPES
                .iter()
                .position(|kind| *kind == variable.default.value_type())
                .unwrap_or(0);
            let kind = choices(
                TYPES.map(|kind| type_label(kind).into()).to_vec(),
                index,
                window,
                cx,
            );
            let subscription = Rc::new(refresh_selection(&kind, window, cx));
            let values = Rc::new(ValueFields::new(&variable.default, window, cx));
            let error = Rc::new(RefCell::new(None::<String>));
            move |dialog: Dialog, window: &mut Window, cx: &mut App| {
                let _keep_subscription = &subscription;
                let value_type = TYPES[selected(&kind, cx)];
                let form = values.fields(
                    Form::new()
                        .child(
                            Field::new().label("变量名称").required(true).child(
                                div()
                                    .debug_selector(|| "workflow-variable-name".into())
                                    .child(Input::new(&name)),
                            ),
                        )
                        .child(Field::new().label("类型").child(Select::new(&kind))),
                    value_type,
                    "默认值",
                );
                let error_ok = error.clone();
                let values = values.clone();
                let name = name.clone();
                let view = view.clone();
                dialog
                    .title(if id.is_some() {
                        "编辑变量"
                    } else {
                        "添加变量"
                    })
                    .child(scroll_body("workflow-variable-body", window).child(form))
                    .footer(
                        div()
                            .flex()
                            .flex_col()
                            .children(error.borrow().clone().map(|error| {
                                Alert::error("workflow-variable-error", error).small()
                            }))
                            .child(actions(
                                "workflow-variable-save",
                                "保存变量",
                                "workflow-variable-cancel",
                                "取消",
                            )),
                    )
                    .on_ok(move |_, window, cx| {
                        let result = values.value(value_type, cx).and_then(|default| {
                            let variable = WorkflowVariable {
                                id: variable.id,
                                name: name.read(cx).value().trim().to_owned(),
                                default,
                            };
                            view.update(cx, |editor, cx| editor.commit_variable(variable, cx))
                                .unwrap_or_else(|_| Err("编辑器已关闭。".into()))
                        });
                        if let Err(error) = result {
                            *error_ok.borrow_mut() = Some(error);
                            window.refresh();
                            false
                        } else {
                            true
                        }
                    })
            }
        });
    }

    pub(super) fn commit_variable(
        &mut self,
        variable: WorkflowVariable,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.locked() {
            return Err("请先等待当前操作结束。".into());
        }
        let id = variable.id;
        self.checkpoint = self.snapshot(cx);
        self.draft.upsert_variable(variable).map_err(|_| {
            "变量名称、默认值或引用类型无效；名称不能重复。已引用的变量不能改为其他类型。"
                .to_owned()
        })?;
        self.variable_selection = Some(id);
        self.changed(cx);
        Ok(())
    }
    fn delete_current_variable(&mut self, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        if let Some(id) = self.variable_selection {
            self.checkpoint = self.snapshot(cx);
            match self.draft.delete_variable(id) {
                Ok(_) => {
                    self.variable_selection = None;
                    self.changed(cx);
                }
                Err(_) => {
                    self.operation_error =
                        Some("变量正在被步骤引用，请先移除对应的输入绑定或输出映射。".into());
                    cx.notify();
                }
            }
        }
    }
    fn move_current_variable(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        if let Some(id) = self.variable_selection
            && let Some(index) = self
                .definition()
                .variables
                .iter()
                .position(|variable| variable.id == id)
        {
            let target = if down {
                (index + 1).min(self.definition().variables.len().saturating_sub(1))
            } else {
                index.saturating_sub(1)
            };
            self.checkpoint = self.snapshot(cx);
            if self.draft.move_variable(id, target).is_ok() {
                self.changed(cx);
            }
        }
    }
}
