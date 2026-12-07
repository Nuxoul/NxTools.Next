//! Management content hosted by the keyed FeatureSettingsWindow.
use std::path::PathBuf;

use crate::icons::MaterialIcon;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    dialog::{Confirm, Dialog, DialogAction, DialogClose, DialogContent, DialogFooter},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    form::{Field, Form},
    input::{Input, InputState},
    label::Label,
    list::ListItem,
    menu::{DropdownMenu as _, PopupMenuItem},
    switch::Switch,
    tag::Tag,
};
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, SharedString, Subscription, WeakEntity, Window, div,
    prelude::*, px,
};
use nxtools_core::{DesktopBasket, DesktopEdge};
use nxtools_protocol::{ShellOpenAction, desktop_management::DesktopEnvironment};
use uuid::Uuid;

use super::application::{DesktopManagementApplication, Edit};

#[derive(Clone, Copy)]
enum Decision {
    Create,
    Rename(Uuid),
    Restore(Uuid),
    Unregister(Uuid),
}

impl Decision {
    fn title(self) -> &'static str {
        match self {
            Self::Create => "新建收纳筐",
            Self::Rename(_) => "重命名收纳筐",
            Self::Restore(_) => "还原文件并移除收纳筐？",
            Self::Unregister(_) => "取消登记并保留目录？",
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::Create => "创建并显示",
            Self::Rename(_) => "保存",
            Self::Restore(_) => "还原并移除",
            Self::Unregister(_) => "保留目录并取消登记",
        }
    }
}

#[derive(Clone)]
struct Draft {
    id: Uuid,
    decision: Decision,
    name: Option<Entity<InputState>>,
    root: Option<Entity<InputState>>,
    directory: PathBuf,
    display: String,
    desktop: Option<PathBuf>,
}

#[derive(Clone, Copy)]
enum PendingOperation {
    Edit(Uuid),
    Restore(Uuid),
}

struct Pending {
    operation: PendingOperation,
    dispatched: bool,
}

#[derive(Clone, Copy)]
enum RowAction {
    Open,
    Rename,
    Refresh,
    Restore,
    RemoveEmpty,
    Unregister,
}

pub(crate) struct DesktopManagementManager {
    owner: WeakEntity<DesktopManagementApplication>,
    draft: Option<Draft>,
    pending: Option<Pending>,
    error: Option<String>,
    close_requested: bool,
    picker: Option<Uuid>,
    _subscription: Subscription,
}

impl DesktopManagementManager {
    pub(crate) fn new(owner: Entity<DesktopManagementApplication>, cx: &mut Context<Self>) -> Self {
        let view = cx.weak_entity();
        let subscription = cx.observe(&owner, move |_, _, cx| {
            let view = view.clone();
            cx.defer(move |cx| {
                let _ = view.update(cx, |this, cx| {
                    this.reconcile(cx);
                    cx.notify();
                });
            });
        });
        Self {
            owner: owner.downgrade(),
            draft: None,
            pending: None,
            error: None,
            close_requested: false,
            picker: None,
            _subscription: subscription,
        }
    }

    fn reconcile(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.as_ref().filter(|pending| pending.dispatched) else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            self.pending = None;
            self.error = Some("桌面管理已关闭，请重新打开管理窗口。".into());
            return;
        };
        let application = owner.read(cx);
        let result = match pending.operation {
            PendingOperation::Edit(id) => application
                .last_edit()
                .filter(|(completed, _)| *completed == id)
                .map(|(_, success)| success),
            PendingOperation::Restore(basket) if !application.busy() => Some(
                !application
                    .settings()
                    .baskets
                    .iter()
                    .any(|item| item.id == basket),
            ),
            PendingOperation::Restore(_) => None,
        };
        if let Some(success) = result {
            self.pending = None;
            if success {
                self.error = None;
                self.close_requested = self.draft.is_some();
            } else {
                self.error = Some(
                    application
                        .error()
                        .unwrap_or("操作未完成，收纳筐与现有文件仍然保留。请检查目录后重试。")
                        .to_owned(),
                );
            }
        }
    }

    fn open_directory(&self, path: PathBuf, cx: &mut Context<Self>) {
        let owner = self.owner.clone();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |owner, cx| {
                // Use ordinary Shell Open so both Windows Explorer and third-party
                // file managers (e.g. Directory Opus) open the folder reliably.
                owner.open(path, ShellOpenAction::Open, cx);
            });
        });
    }

    fn edit(&mut self, edit: Edit, cx: &mut Context<Self>) {
        let correlation = Uuid::new_v4();
        self.pending = Some(Pending {
            operation: PendingOperation::Edit(correlation),
            dispatched: false,
        });
        self.error = None;
        let owner = self.owner.clone();
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            let result = owner.update(cx, |owner, cx| owner.edit(edit, correlation, cx));
            let _ = view.update(cx, |this, cx| {
                this.dispatched(result.is_ok(), cx);
            });
        });
        cx.notify();
    }

    fn dispatched(&mut self, available: bool, cx: &mut Context<Self>) {
        if available {
            if let Some(pending) = &mut self.pending {
                pending.dispatched = true;
            }
            self.reconcile(cx);
        } else {
            self.pending = None;
            self.error = Some("桌面管理已关闭，请重新打开管理窗口。".into());
        }
        cx.notify();
    }

    fn decide(&mut self, decision: Decision, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() || self.draft.is_some() {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let application = owner.read(cx);
        if application.busy() {
            return;
        }
        let environment = application.environment().cloned();
        let basket = match decision {
            Decision::Create => None,
            Decision::Rename(id) | Decision::Restore(id) | Decision::Unregister(id) => {
                let Some(basket) = application
                    .settings()
                    .baskets
                    .iter()
                    .find(|item| item.id == id)
                else {
                    return;
                };
                Some(basket.clone())
            }
        };
        let (directory, display, desktop) = if let Some(basket) = &basket {
            (
                basket.directory.clone(),
                basket.display_device_name.clone(),
                environment
                    .as_ref()
                    .map(|env| PathBuf::from(&env.desktop_directory)),
            )
        } else {
            let Some(environment) = environment else {
                self.error = Some("尚未取得 Windows 文档目录和显示器信息，请稍后再试。".into());
                cx.notify();
                return;
            };
            let default_root = environment
                .documents_directory
                .as_ref()
                .map(|path| super::storage::default_content_root(std::path::Path::new(path)));
            (
                default_root.unwrap_or_default(),
                environment.cursor_device_name,
                Some(PathBuf::from(environment.desktop_directory)),
            )
        };
        let name = match decision {
            Decision::Create | Decision::Rename(_) => {
                let value = basket
                    .as_ref()
                    .map(|basket| basket.name.clone())
                    .unwrap_or_default();
                Some(cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("例如：常用软件、临时文件")
                        .default_value(value)
                }))
            }
            _ => None,
        };
        let root = matches!(decision, Decision::Create).then(|| {
            let initial_root = if directory.as_os_str().is_empty() {
                String::new()
            } else {
                super::storage::shell_path_string(&directory)
            };
            cx.new(|cx| {
                let state = InputState::new(window, cx).placeholder("例如 D:\\NxTools\\Baskets");
                if initial_root.is_empty() {
                    state
                } else {
                    state.default_value(initial_root)
                }
            })
        });
        let draft = Draft {
            id: Uuid::new_v4(),
            decision,
            name,
            root,
            directory,
            display,
            desktop,
        };
        let id = draft.id;
        self.draft = Some(draft);
        self.error = None;
        let view = cx.weak_entity();
        // Root owns the overlay and focus; never update it while this view is leased.
        window.defer(cx, move |window, cx| {
            window.open_dialog(cx, move |dialog, _, cx| {
                let dialog = dialog.bg(crate::theme::overlay_background(cx));
                let Some(view) = view.upgrade() else {
                    return dialog;
                };
                let manager = view.read(cx);
                let Some(draft) = manager.draft.as_ref().filter(|draft| draft.id == id) else {
                    return dialog;
                };
                manager.build_dialog(dialog, draft, &view, cx)
            });
        });
        cx.notify();
    }

    fn choose_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.draft.as_ref().and_then(|draft| draft.root.clone()) else {
            return;
        };
        let Some(source_hwnd) = crate::ui::native_window_handle(window) else {
            return;
        };
        let current = PathBuf::from(root.read(cx).value().as_str());
        let id = Uuid::new_v4();
        self.picker = Some(id);
        let owner = self.owner.clone();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |owner, cx| {
                owner.pick_directory(id, source_hwnd, current, cx)
            });
        });
        cx.notify();
    }

    fn build_dialog(&self, dialog: Dialog, draft: &Draft, view: &Entity<Self>, cx: &App) -> Dialog {
        let busy = self.pending.is_some()
            || self
                .owner
                .upgrade()
                .is_some_and(|owner| owner.read(cx).busy());
        let mut form = Form::vertical().with_size(Size::Medium);
        if let Some(name) = &draft.name {
            form = form.child(
                Field::new().label("显示名称").required(true).child(
                    Input::new(name)
                        .aria_label("收纳筐名称")
                        .with_size(Size::Medium)
                        .disabled(busy),
                ),
            );
        }
        if let Some(root) = &draft.root {
            let current_root = root.read(cx).value();
            let in_onedrive = is_onedrive_path(std::path::Path::new(current_root.trim()));
            let mut root_controls = div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    Input::new(root)
                        .aria_label("独立内容根目录")
                        .with_size(Size::Medium)
                        .disabled(busy),
                )
                .child(
                    Button::new("desktop-management-choose-root")
                        .label("选择目录…")
                        .outline()
                        .with_size(Size::Medium)
                        .disabled(busy)
                        .on_click({
                            let view = view.downgrade();
                            move |_, window, cx| {
                                let view = view.clone();
                                window.defer(cx, move |window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.choose_directory(window, cx)
                                    });
                                });
                            }
                        }),
                );
            if in_onedrive {
                root_controls = root_controls.child(
                    div()
                        .w_full()
                        .flex_none()
                        .debug_selector(|| "desktop-management-onedrive-hint".into())
                        .child(
                            Alert::warning(
                                "desktop-management-onedrive-hint",
                                "检测到所选路径位于 OneDrive 同步目录内，收纳文件可能触发云同步或占用云空间；建议改选本地非同步目录。",
                            )
                            .small(),
                        ),
                );
            }
            form = form.child(
                Field::new()
                    .label("独立存储根目录")
                    .required(true)
                    .description("可直接使用默认路径、手动输入绝对路径或点击选择目录；仅在点击创建后分配唯一短编号子目录。")
                    .child(root_controls),
            );
        } else if matches!(
            draft.decision,
            Decision::Restore(_) | Decision::Unregister(_)
        ) {
            form = form.child(
                Field::new().label("实际目录").child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child(super::storage::shell_path_string(&draft.directory)),
                ),
            );
        }
        let mut body = div().w_full().min_w_0().flex().flex_col().gap_3();
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .w_full()
                    .flex_none()
                    .debug_selector(|| "desktop-management-dialog-error-region".into())
                    .child(Alert::error("desktop-management-dialog-error", error.clone()).small()),
            );
        }
        if self.pending.is_some() {
            body = body.child(
                Alert::info(
                    "desktop-management-dialog-busy",
                    "正在处理，请等待实际操作和设置保存完成…",
                )
                .small(),
            );
        }
        if self
            .owner
            .upgrade()
            .is_some_and(|owner| owner.read(cx).pending_move.is_some())
        {
            let owner = self.owner.clone();
            body = body.child(
                Button::new("desktop-management-cancel-move")
                    .label("停止移动")
                    .outline()
                    .with_size(Size::Medium)
                    .on_click(move |_, _, cx| {
                        let owner = owner.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |owner, cx| owner.cancel_move(cx));
                        });
                    }),
            );
        }
        body = body.child(form);
        match draft.decision {
            Decision::Create => {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child("名称仅用于界面显示；系统会自动创建唯一短编号文件夹，重命名不会移动文件。"),
                );
            }
            Decision::Rename(_) => {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child("仅修改显示名称，实际目录和文件位置保持不变。"),
                );
            }
            Decision::Restore(_) => {
                let warning = format!(
                    "将筐内文件按移入前的原文件夹还原（原目录不存在或未记录来源的条目将回退至桌面：{}）。仅在全部还原且目录为空后移除收纳筐；遇到冲突或取消时会保留原文件。",
                    draft
                        .desktop
                        .as_ref()
                        .map(|path| super::storage::shell_path_string(path))
                        .unwrap_or_else(|| "尚未取得桌面路径".into()),
                );
                body = body
                    .child(Alert::warning("desktop-management-decision-warning", warning).small());
            }
            Decision::Unregister(_) => {
                body = body.child(
                    Alert::warning(
                        "desktop-management-decision-warning",
                        "仅从桌面管理中取消登记，实际目录及其中全部文件保持不变。",
                    )
                    .small(),
                );
            }
        }
        let submit = view.downgrade();
        let cancel = view.downgrade();
        let close = view.downgrade();
        let id = draft.id;
        dialog
            .bg(crate::theme::overlay_background(cx))
            .title(draft.decision.title())
            .w(px(420.0))
            .close_button(false)
            .overlay_closable(false)
            .keyboard(!busy)
            .child(DialogContent::new().child(body))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| {
                        button
                            .label("取消")
                            .outline()
                            .with_size(Size::Medium)
                            .disabled(busy)
                    }))
                    .child(
                        DialogAction::new().child(
                            Button::new("desktop-management-dialog-submit")
                                .label(draft.decision.action())
                                .primary()
                                .with_size(Size::Medium)
                                .disabled(
                                    busy || matches!(draft.decision, Decision::Restore(_))
                                        && draft.desktop.is_none(),
                                )
                                .on_click(|event, window, cx| {
                                    if event.is_keyboard() {
                                        window.dispatch_action(
                                            Box::new(Confirm { secondary: false }),
                                            cx,
                                        );
                                    }
                                }),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| {
                let submit = submit.clone();
                window.defer(cx, move |window, cx| {
                    let _ = submit.update(cx, |this, cx| this.submit(id, window, cx));
                });
                false
            })
            .on_cancel(move |_, _, cx| {
                cancel.upgrade().is_none_or(|view| {
                    let manager = view.read(cx);
                    manager.pending.is_none()
                })
            })
            .on_close(move |_, _, cx| {
                let close = close.clone();
                cx.defer(move |cx| {
                    let _ = close.update(cx, |this, cx| {
                        if this.draft.as_ref().is_some_and(|draft| draft.id == id)
                            && this.pending.is_none()
                        {
                            this.draft = None;
                            this.error = None;
                            cx.notify();
                        }
                    });
                });
            })
    }

    fn submit(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some()
            || self
                .owner
                .upgrade()
                .is_none_or(|owner| owner.read(cx).busy())
        {
            return;
        }
        let Some(draft) = self.draft.clone().filter(|draft| draft.id == id) else {
            return;
        };
        let name = draft
            .name
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned());
        if name.as_ref().is_some_and(|name| name.is_empty()) {
            self.error = Some("请输入收纳筐名称。".into());
            cx.notify();
            return;
        }
        match draft.decision {
            Decision::Create => {
                let root = draft
                    .root
                    .as_ref()
                    .map(|input| PathBuf::from(input.read(cx).value().trim()))
                    .unwrap_or(draft.directory);
                if !root.is_absolute() {
                    self.error = Some("请输入独立内容根目录的绝对路径。".into());
                    cx.notify();
                    return;
                }
                self.edit(
                    Edit::Create {
                        name: name.unwrap_or_default(),
                        root,
                        display_device_name: draft.display,
                    },
                    cx,
                );
            }
            Decision::Rename(basket) => self.edit(
                Edit::Rename {
                    basket,
                    name: name.unwrap_or_default(),
                },
                cx,
            ),
            Decision::Unregister(basket) => self.edit(Edit::Unregister(basket), cx),
            Decision::Restore(basket) => {
                let Some(source_hwnd) = crate::ui::native_window_handle(window) else {
                    self.error = Some("无法取得管理窗口句柄，请重新打开窗口后重试。".into());
                    cx.notify();
                    return;
                };
                self.pending = Some(Pending {
                    operation: PendingOperation::Restore(basket),
                    dispatched: false,
                });
                self.error = None;
                let owner = self.owner.clone();
                let view = cx.weak_entity();
                cx.defer(move |cx| {
                    let result =
                        owner.update(cx, |owner, cx| owner.restore(basket, source_hwnd, cx));
                    let _ = view.update(cx, |this, cx| this.dispatched(result.is_ok(), cx));
                });
                cx.notify();
            }
        }
    }

    fn row_action(
        &mut self,
        action: RowAction,
        basket: DesktopBasket,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(action, RowAction::Open) {
            self.open_directory(basket.directory, cx);
            return;
        }
        if self.pending.is_some()
            || self.draft.is_some()
            || self
                .owner
                .upgrade()
                .is_none_or(|owner| owner.read(cx).busy())
        {
            return;
        }
        match action {
            RowAction::Open => {}
            RowAction::Rename => self.decide(Decision::Rename(basket.id), window, cx),
            RowAction::Restore => self.decide(Decision::Restore(basket.id), window, cx),
            RowAction::Unregister => self.decide(Decision::Unregister(basket.id), window, cx),
            RowAction::RemoveEmpty => self.edit(Edit::RemoveEmpty(basket.id), cx),
            RowAction::Refresh => {
                let owner = self.owner.clone();
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |owner, cx| owner.refresh(basket.id, cx));
                });
            }
        }
    }
}

impl Render for DesktopManagementManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((id, path)) = self
            .owner
            .upgrade()
            .and_then(|owner| owner.read(cx).directory_selection.clone())
            && self.picker == Some(id)
        {
            self.picker = None;
            if let Some(path) = path
                && let Some(input) = self.draft.as_ref().and_then(|draft| draft.root.clone())
            {
                window.defer(cx, move |window, cx| {
                    input.update(cx, |input, cx| {
                        input.set_value(path.to_string_lossy().into_owned(), window, cx)
                    })
                });
            }
        }
        if self.close_requested {
            self.close_requested = false;
            let view = cx.weak_entity();
            let id = self.draft.as_ref().map(|draft| draft.id);
            window.defer(cx, move |window, cx| {
                window.close_dialog(cx);
                let _ = view.update(cx, |this, cx| {
                    if this.draft.as_ref().map(|draft| draft.id) == id {
                        this.draft = None;
                        cx.notify();
                    }
                });
            });
        }
        let mut body = div()
            .id("desktop-management-manager")
            .w_full()
            .min_w_0()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.45))
            .flex()
            .flex_col()
            .gap_3();
        let Some(owner) = self.owner.upgrade() else {
            return body
                .child(Alert::error(
                    "desktop-management-unavailable",
                    "桌面管理已关闭，请重新打开管理窗口。",
                ))
                .into_any_element();
        };
        let application = owner.read(cx);
        let environment = application.environment().cloned();
        let environment_failed = environment.is_none() && application.error().is_some();
        let error = self
            .error
            .clone()
            .or_else(|| application.error().map(str::to_owned));
        let busy = application.busy() || self.pending.is_some() || self.draft.is_some();
        let rows: Vec<_> = application
            .settings()
            .baskets
            .iter()
            .map(|basket| {
                let snapshot = application.snapshots().get(&basket.id);
                let (status, read_failed) = match snapshot {
                    Some(snapshot) if snapshot.loading => ("读取中…".to_owned(), false),
                    Some(snapshot) if snapshot.error.is_some() => ("读取失败".to_owned(), true),
                    Some(snapshot) if snapshot.entries.is_empty() => ("空".to_owned(), false),
                    Some(snapshot) => (format!("{} 项", snapshot.entries.len()), false),
                    None => ("待刷新".to_owned(), false),
                };
                let empty = snapshot.is_some_and(|snapshot| {
                    !snapshot.loading && snapshot.error.is_none() && snapshot.entries.is_empty()
                });
                (
                    basket.clone(),
                    status,
                    read_failed,
                    snapshot.and_then(|snapshot| snapshot.error.clone()),
                    empty,
                )
            })
            .collect();
        let root_path = environment
            .as_ref()
            .and_then(|env| env.documents_directory.as_ref())
            .map(|documents| super::storage::default_content_root(std::path::Path::new(documents)));
        let openable_root = root_path.as_ref().map(|default_root| {
            if default_root.exists() {
                default_root.clone()
            } else {
                rows.iter()
                    .find_map(|(basket, ..)| {
                        basket
                            .directory
                            .parent()
                            .filter(|parent| parent.exists())
                            .map(PathBuf::from)
                    })
                    .unwrap_or_else(|| default_root.clone())
            }
        });
        if let Some(error) = error {
            body = body.child(Alert::error("desktop-management-error", error).small());
        }
        if environment.is_none() {
            if environment_failed {
                body = body.child(
                    Alert::warning(
                        "desktop-management-environment-unavailable",
                        "Windows 环境信息不可用，暂时无法新建收纳筐或移回桌面；仍可打开已有目录。",
                    )
                    .small(),
                );
            } else {
                body = body.child(
                    Alert::info(
                        "desktop-management-environment-loading",
                        "正在获取桌面与显示器信息…",
                    )
                    .small(),
                );
            }
        } else if root_path.is_none() {
            body = body.child(
                Alert::warning(
                    "desktop-management-documents-missing",
                    "未检测到 Windows 文档目录，新建收纳筐时请手动指定独立存储根目录。",
                )
                .small(),
            );
        }

        let mut header_left = div().flex().items_center().gap_2().min_w_0().child(
            Label::new("收纳筐")
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground),
        );
        if !rows.is_empty() {
            header_left =
                header_left.child(Tag::secondary().small().child(format!("{} 个", rows.len())));
        }
        let mut header_actions = div().flex().items_center().gap_2().flex_shrink_0();
        if let Some(root) = &openable_root {
            let open = root.clone();
            let tooltip_text = if rows.is_empty() {
                "新建收纳筐后自动创建存储目录".to_owned()
            } else {
                format!(
                    "打开存储根目录：{}",
                    super::storage::shell_path_string(root)
                )
            };
            header_actions = header_actions.child(
                Button::new("desktop-management-open-root")
                    .icon(Icon::new(MaterialIcon::Folder).size(px(14.0)))
                    .label("存储目录")
                    .tooltip(tooltip_text)
                    .outline()
                    .with_size(Size::Small)
                    .disabled(rows.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_directory(open.clone(), cx);
                    })),
            );
        }
        header_actions = header_actions.child(
            Button::new("desktop-management-create")
                .icon(Icon::new(MaterialIcon::Add).size(px(14.0)))
                .label("新建收纳筐")
                .primary()
                .with_size(Size::Small)
                .disabled(busy || environment.is_none())
                .on_click(
                    cx.listener(|this, _, window, cx| this.decide(Decision::Create, window, cx)),
                ),
        );
        let auto_sync_shortcuts = application.settings().auto_sync_desktop_shortcuts;
        let sync_busy = application.shortcut_sync_busy();
        let has_baskets = !application.settings().baskets.is_empty();
        let can_scan_shortcuts = application.settings().enabled
            && has_baskets
            && environment.is_some()
            && !busy
            && !sync_busy;
        let shortcut_sync_card = div()
            .id("desktop-management-shortcut-sync-row")
            .debug_selector(|| "desktop-management-shortcut-sync-row".into())
            .w_full()
            .px_3()
            .py_2p5()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border.opacity(0.65))
            .bg(cx.theme().secondary.opacity(0.28))
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        Label::new("自动同步更新重创的桌面快捷方式")
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground),
                    )
                    .child(
                        Label::new(
                            "软件更新在桌面重新生成已收纳的快捷方式时，自动同步更新收纳筐版本并将桌面重复项移至回收站。",
                        )
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(
                        Button::new("desktop-management-scan-shortcuts")
                            .label(if sync_busy { "扫描中…" } else { "立即扫描" })
                            .tooltip("立即检查用户桌面与公共桌面是否存在已收纳的重复快捷方式")
                            .outline()
                            .with_size(Size::Small)
                            .disabled(!can_scan_shortcuts)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let owner = this.owner.clone();
                                cx.defer(move |cx| {
                                    let _ = owner.update(cx, |app, cx| {
                                        app.trigger_shortcut_sync(true, cx);
                                    });
                                });
                            })),
                    )
                    .child(
                        Switch::new("desktop-management-auto-sync-shortcuts")
                            .checked(auto_sync_shortcuts)
                            .disabled(busy)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.edit(Edit::SetAutoSyncShortcuts(*checked), cx);
                            })),
                    ),
            );
        body = body.child(
            div()
                .id("desktop-management-header-bar")
                .debug_selector(|| "desktop-management-header-bar".into())
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(header_left)
                .child(header_actions),
        );
        body = body.child(shortcut_sync_card);

        if rows.is_empty() {
            body = body.child(
                Empty::new()
                    .py_6()
                    .px_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.45))
                    .header(
                        EmptyHeader::new()
                            .media(
                                EmptyMedia::new()
                                    .with_variant(EmptyMediaVariant::Icon)
                                    .child(Icon::new(MaterialIcon::Folder).size(px(20.0))),
                            )
                            .title(EmptyTitle::new().child("还没有收纳筐"))
                            .description(EmptyDescription::new().child(
                                "将桌面常用文件与快捷方式收进屏幕边缘抽屉，随时呼出，停用不删文件。",
                            )),
                    ),
            );
        } else {
            let view = cx.entity().downgrade();
            let mut list = div().w_full().min_w_0().flex().flex_col().gap_2();
            for (basket, status, read_failed, read_error, empty) in rows {
                let edge = match basket.edge {
                    DesktopEdge::Left => "左侧停靠",
                    DesktopEdge::Right => "右侧停靠",
                    DesktopEdge::Top => "顶部停靠",
                    DesktopEdge::Bottom => "底部停靠",
                };
                let display_label =
                    format_display_label(&basket.display_device_name, environment.as_ref());
                let clean_path = super::storage::shell_path_string(&basket.directory);
                let status_tag = if read_failed {
                    Tag::danger().small().child(status)
                } else {
                    Tag::secondary().small().child(status)
                };
                let open_target = basket.clone();
                let menu_target = basket.clone();
                let menu_view = view.clone();
                let env_ready = environment.is_some();
                let main_row = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .size(px(32.0))
                                    .rounded(cx.theme().radius_tokens().md)
                                    .bg(cx.theme().secondary)
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(MaterialIcon::FolderFilled)
                                            .size(px(16.0))
                                            .text_color(cx.theme().foreground),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .min_w_0()
                                            .child(
                                                Label::new(basket.name.clone())
                                                    .text_sm()
                                                    .font_semibold()
                                                    .truncate(),
                                            )
                                            .child(status_tag),
                                    )
                                    .child(
                                        Label::new(format!("{display_label} · {edge}"))
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .truncate(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "desktop-management-{}-open",
                                    basket.id,
                                )))
                                .icon(Icon::new(MaterialIcon::Folder).size(px(14.0)))
                                .label("打开目录")
                                .tooltip(format!("打开目录：{clean_path}"))
                                .accessibility_label("打开目录")
                                .outline()
                                .with_size(Size::Small)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.row_action(
                                            RowAction::Open,
                                            open_target.clone(),
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "desktop-management-{}-more",
                                    basket.id,
                                )))
                                .label("更多")
                                .icon(Icon::new(MaterialIcon::ExpandMore).size(px(14.0)))
                                .accessibility_label("更多操作")
                                .outline()
                                .with_size(Size::Small)
                                .disabled(busy)
                                .dropdown_menu(
                                    move |menu, _, _| {
                                        let make_item =
                                        |label: &'static str, action: RowAction, disabled: bool| {
                                            let view = menu_view.clone();
                                            let target = menu_target.clone();
                                            PopupMenuItem::new(label).disabled(disabled).on_click(
                                                move |_, window, cx| {
                                                    let view = view.clone();
                                                    let target = target.clone();
                                                    window.defer(cx, move |window, cx| {
                                                        let _ = view.update(cx, |this, cx| {
                                                            this.row_action(
                                                                action, target, window, cx,
                                                            );
                                                        });
                                                    });
                                                },
                                            )
                                        };
                                        menu.item(make_item("重命名…", RowAction::Rename, false))
                                            .item(make_item("刷新目录", RowAction::Refresh, false))
                                            .separator()
                                            .item(make_item(
                                                "还原文件并移除…",
                                                RowAction::Restore,
                                                !env_ready,
                                            ))
                                            .item(make_item(
                                                "移除空筐",
                                                RowAction::RemoveEmpty,
                                                !empty,
                                            ))
                                            .item(make_item(
                                                "取消登记（保留目录）…",
                                                RowAction::Unregister,
                                                false,
                                            ))
                                    },
                                ),
                            ),
                    );
                let mut card = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(main_row);
                if let Some(error) = read_error {
                    card = card.child(
                        Alert::error(
                            SharedString::from(format!(
                                "desktop-management-read-error-{}",
                                basket.id
                            )),
                            error,
                        )
                        .small(),
                    );
                }
                list = list.child(
                    ListItem::new(SharedString::from(format!(
                        "desktop-management-basket-{}",
                        basket.id,
                    )))
                    .accessibility_label(format!("收纳筐：{}", basket.name))
                    .w_full()
                    .px_3()
                    .py_2p5()
                    .rounded(cx.theme().radius_tokens().lg)
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.6))
                    .bg(cx.theme().secondary.opacity(0.28))
                    .child(card),
                );
            }
            body = body.child(list);
            if root_path.is_some() {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("收纳内容独立保存（按唯一短编号存放），重命名或停用不影响原文件。"),
                );
            }
        }
        body.into_any_element()
    }
}

fn is_onedrive_path(path: &std::path::Path) -> bool {
    path.components().any(|component| {
        let std::path::Component::Normal(segment) = component else {
            return false;
        };
        let lower = segment.to_string_lossy().to_ascii_lowercase();
        lower == "onedrive" || lower.starts_with("onedrive ") || lower.starts_with("onedrive-")
    })
}

fn format_display_label(device_name: &str, environment: Option<&DesktopEnvironment>) -> String {
    if let Some(env) = environment
        && let Some((index, display)) = env
            .displays
            .iter()
            .enumerate()
            .find(|(_, d)| d.device_name.eq_ignore_ascii_case(device_name))
    {
        return if display.is_primary {
            "主屏".to_owned()
        } else {
            format!("显示器 {}", index + 1)
        };
    }
    let upper = device_name.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix(r"\\.\DISPLAY")
        && !rest.is_empty()
        && rest.bytes().all(|byte| byte.is_ascii_digit())
    {
        return format!("显示器 {rest}");
    }
    if device_name.trim().is_empty() {
        "主屏".to_owned()
    } else {
        device_name.to_owned()
    }
}

#[cfg(test)]
mod tests;
