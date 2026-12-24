use super::*;
use gpui_kit::component::{
    ActiveTheme as _, Size, StyledExt as _,
    alert::Alert,
    button::Button,
    dialog::{DialogClose, DialogFooter},
    input::{Input, InputState},
    list::ListItem,
    tab::{Tab, TabBar},
    tag::Tag,
};
use gpui_kit::{Context, Entity, IntoElement, SharedString, Subscription, Window, div, px};
use nxtools_extensions::{
    DeclarativeAction, Handler, InstalledPackage, WORKFLOW_STARTERS_PACKAGE_ID,
    bundled_workflow_starter_preview, bundled_workflow_starter_readme,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StarterCategory {
    All,
    Clipboard,
    Downloads,
    QuickLaunch,
    Tools,
}

impl StarterCategory {
    const ALL: [Self; 5] = [
        Self::All,
        Self::Clipboard,
        Self::Downloads,
        Self::QuickLaunch,
        Self::Tools,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Clipboard => "剪贴板",
            Self::Downloads => "下载",
            Self::QuickLaunch => "速启",
            Self::Tools => "工具",
        }
    }

    fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(Self::All)
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|c| *c == self).unwrap_or(0)
    }

    fn matches_feature(self, feature: &str) -> bool {
        match self {
            Self::All => true,
            Self::Clipboard => feature == "clipboard",
            Self::Downloads => feature == "downloads",
            Self::QuickLaunch => feature == "quick_launch",
            Self::Tools => feature == "tools",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct StarterTemplate {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) feature: String,
    pub(super) feature_label: &'static str,
    pub(super) entry: String,
    pub(super) entry_label: &'static str,
    pub(super) step_count: usize,
    pub(super) summary: &'static str,
    pub(super) safety_note: &'static str,
    pub(super) handler: Handler,
}

pub(super) fn load_starters() -> Vec<StarterTemplate> {
    let Ok(preview) = bundled_workflow_starter_preview() else {
        return Vec::new();
    };
    preview
        .manifest
        .handlers
        .into_iter()
        .filter_map(|handler| {
            let DeclarativeAction::Workflow { definition } = &handler.action else {
                return None;
            };
            let feature_label = match handler.feature.as_str() {
                "clipboard" => "剪贴板",
                "downloads" => "下载",
                "quick_launch" => "速启",
                "tools" => "工具",
                _ => "其他",
            };
            let entry_label = match handler.entry.as_str() {
                "action" => "右键/条目动作",
                "resolve" => "下载链接解析",
                "command" => "速启命令",
                "provider" | "search" => "速启搜索候选",
                "committed" | "created" | "completed" | "failed" | "event" => "自动事件监听",
                _ => "扩展入口",
            };
            let summary = match handler.id.as_str() {
                "clipboard-clean" => "去除首尾空白并在需要时复制回剪贴板。",
                "resolve-link" => "将链接去掉跟踪参数或空白后返回给下载解析。",
                "pause-task" => "对满足条件或当前选中的下载任务发出暂停动作。",
                "keyword-copy" => "输入关键词触发，把整理后的文本直接复制到剪贴板。",
                "search-refine" => "输入时实时生成多条整理候选结果供回车执行。",
                "clipboard-committed" => "监听剪贴板写入事件；仅在显式开启触发器后运行。",
                "download-created" => "监听下载任务创建事件；默认关闭自动触发。",
                "download-completed" => "监听下载完成事件，可用于提醒或后处理。",
                "download-failed" => "监听下载失败事件，提示失败原因与后续处理。",
                "manual-text" => "从工具页或手动弹窗输入一段文本并立即查看处理结果。",
                _ => "内置无代码工作流入门示例。",
            };
            let is_event_entry = matches!(
                handler.entry.as_str(),
                "committed" | "created" | "completed" | "failed" | "event"
            );
            let safety_note = if is_event_entry {
                "自动触发默认关闭，需在示例包详情中显式开启"
            } else if handler.entry == "provider" {
                "普通搜索参与默认关闭，需在示例包详情中显式开启"
            } else {
                "无代码声明式流程，按副本编辑不会覆盖示例"
            };
            Some(StarterTemplate {
                id: handler.id.clone(),
                title: handler.title.clone(),
                feature: handler.feature.clone(),
                feature_label,
                entry: handler.entry.clone(),
                entry_label,
                step_count: definition.steps.len(),
                summary,
                safety_note,
                handler,
            })
        })
        .collect()
}

pub(super) fn filter_starters<'a>(
    starters: &'a [StarterTemplate],
    category: StarterCategory,
    query: &str,
) -> Vec<&'a StarterTemplate> {
    let needle = query.trim().to_lowercase();
    starters
        .iter()
        .filter(|starter| {
            if !category.matches_feature(&starter.feature) {
                return false;
            }
            if needle.is_empty() {
                return true;
            }
            starter.id.to_lowercase().contains(&needle)
                || starter.title.to_lowercase().contains(&needle)
                || starter.feature.to_lowercase().contains(&needle)
                || starter.feature_label.to_lowercase().contains(&needle)
                || starter.entry.to_lowercase().contains(&needle)
                || starter.entry_label.to_lowercase().contains(&needle)
                || starter.summary.to_lowercase().contains(&needle)
                || starter
                    .handler
                    .keywords
                    .iter()
                    .any(|kw| kw.to_lowercase().contains(&needle))
        })
        .collect()
}

struct StarterGalleryView {
    query: Entity<InputState>,
    category: StarterCategory,
    starters: Vec<StarterTemplate>,
    application: Entity<ExtensionApplication>,
    manager: gpui_kit::WeakEntity<ExtensionManagerView>,
    _subs: Vec<Subscription>,
}

impl StarterGalleryView {
    fn new(
        starters: Vec<StarterTemplate>,
        application: Entity<ExtensionApplication>,
        manager: gpui_kit::WeakEntity<ExtensionManagerView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索模板名称、场景或关键词（如 剪贴板 / 下载 / 事件）…")
        });
        let subs = vec![
            cx.observe(&query, |_, _, cx| cx.notify()),
            cx.observe(&application, |_, _, cx| cx.notify()),
        ];
        Self {
            query,
            category: StarterCategory::All,
            starters,
            application,
            manager,
            _subs: subs,
        }
    }
}

impl Render for StarterGalleryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query_text = self.query.read(cx).value().to_string();
        let category = self.category;
        let filtered = filter_starters(&self.starters, category, &query_text);
        let app_read = self.application.read(cx);
        let busy = app_read.busy;
        let installed = installed_starter_package(app_read);
        let is_installed = installed.is_some();
        let is_enabled = installed.as_ref().is_some_and(|p| p.enabled);

        let (border, muted, secondary) = {
            let theme = cx.theme();
            (theme.border, theme.muted_foreground, theme.secondary)
        };

        let status_banner = {
            let app_action = self.application.clone();
            let manager_action = self.manager.clone();
            div()
                .w_full()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(secondary.opacity(0.45))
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
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .child("内置入门工作流示例包"),
                                )
                                .child(if !is_installed {
                                    Tag::secondary().small().child("未安装")
                                } else if is_enabled {
                                    Tag::success().small().child("已启用（事件触发独立可控）")
                                } else {
                                    Tag::warning().small().child("已安装 · 已停用")
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(starter_readme_summary()),
                        ),
                )
                .child(if !is_installed {
                    Button::new("extension-starters-import")
                        .debug_selector(|| "extension-starters-import".into())
                        .label("导入示例包")
                        .outline()
                        .with_size(Size::Medium)
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let app = app_action.clone();
                            window.close_dialog(cx);
                            cx.defer(move |cx| {
                                if let Ok(preview) = bundled_workflow_starter_preview() {
                                    app.update(cx, |app, cx| {
                                        app.preview = Some((preview, "内置入门示例".into()));
                                        cx.notify();
                                    });
                                }
                            });
                        })
                        .into_any_element()
                } else if !is_enabled {
                    Button::new("extension-starters-enable")
                        .debug_selector(|| "extension-starters-enable".into())
                        .label("启用示例包")
                        .primary()
                        .with_size(Size::Medium)
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            let app = app_action.clone();
                            cx.defer(move |cx| {
                                app.update(cx, |app, cx| {
                                    app.set_enabled(WORKFLOW_STARTERS_PACKAGE_ID.into(), true, cx);
                                });
                            });
                        })
                        .into_any_element()
                } else {
                    Button::new("extension-starters-manage")
                        .debug_selector(|| "extension-starters-manage".into())
                        .label("配置触发器")
                        .outline()
                        .with_size(Size::Medium)
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let manager = manager_action.clone();
                            window.close_dialog(cx);
                            window.defer(cx, move |window, cx| {
                                let _ = manager.update(cx, |view, cx| {
                                    view.open_package(WORKFLOW_STARTERS_PACKAGE_ID.into());
                                    view.reconcile_detail_sheet(window, cx);
                                    cx.notify();
                                });
                            });
                        })
                        .into_any_element()
                })
        };

        let gallery_view = cx.entity();
        let tabs = TabBar::new("workflow-starters-categories")
            .small()
            .selected_index(category.index())
            .on_click(move |index, _, cx| {
                let cat = StarterCategory::from_index(*index);
                gallery_view.update(cx, |state, cx| {
                    state.category = cat;
                    cx.notify();
                });
            })
            .children(StarterCategory::ALL.iter().map(|cat| {
                let idx = cat.index();
                Tab::new()
                    .label(cat.label())
                    .debug_selector(move || format!("workflow-starters-tab-{idx}"))
            }));

        let list_container =
            if filtered.is_empty() {
                div()
                    .py_6()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(muted)
                    .child("没有匹配的内置入门模板，请尝试切换分类或清空搜索词。")
                    .into_any_element()
            } else {
                let mut rows = div().flex().flex_col().gap_2();
                for starter in filtered {
                    let starter_clone = starter.handler.clone();
                    let clone_title = format!("{}（副本）", starter.title);
                    let clone_desc = starter.summary.to_owned();
                    let app_clone = self.application.clone();
                    let app_edit = self.application.clone();
                    let pkg_edit = installed.clone();
                    let handler_id_edit = starter.id.clone();
                    let row_id = starter.id.clone();
                    let row =
                        ListItem::new(SharedString::from(format!(
                            "workflow-starter-item-{row_id}"
                        )))
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(border)
                        .child(
                            div()
                                .w_full()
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
                                        .gap_1()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_wrap()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .child(starter.title.clone()),
                                                )
                                                .child(
                                                    Tag::secondary()
                                                        .small()
                                                        .child(starter.feature_label),
                                                )
                                                .child(
                                                    Tag::secondary()
                                                        .outline()
                                                        .small()
                                                        .child(starter.entry_label),
                                                )
                                                .child(
                                                    Tag::secondary().outline().small().child(
                                                        format!("{} 步", starter.step_count),
                                                    ),
                                                ),
                                        )
                                        .child(div().text_xs().text_color(muted).child(format!(
                                            "{} {}",
                                            starter.summary, starter.safety_note
                                        ))),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_1p5()
                                        .when_some(pkg_edit, |actions, pkg| {
                                            actions.child(
                                                Button::new(SharedString::from(format!(
                                                    "extension-starter-edit-{row_id}"
                                                )))
                                                .debug_selector({
                                                    let id = row_id.clone();
                                                    move || format!("extension-starter-edit-{id}")
                                                })
                                                .label("编辑原示例")
                                                .small()
                                                .outline()
                                                .disabled(busy)
                                                .on_click(move |_, window, cx| {
                                                    let app = app_edit.clone();
                                                    let pkg = pkg.clone();
                                                    let handler_id = handler_id_edit.clone();
                                                    window.close_dialog(cx);
                                                    cx.defer(move |cx| {
                                                        let _ = workflow_window::open_for_handler(
                                                            app, pkg, handler_id, cx,
                                                        );
                                                    });
                                                }),
                                            )
                                        })
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "extension-starter-clone-{row_id}"
                                            )))
                                            .debug_selector({
                                                let id = row_id.clone();
                                                move || format!("extension-starter-clone-{id}")
                                            })
                                            .label("创建副本并编辑")
                                            .small()
                                            .primary()
                                            .disabled(busy)
                                            .on_click(move |_, window, cx| {
                                                let app = app_clone.clone();
                                                let handler = starter_clone.clone();
                                                let name = clone_title.clone();
                                                let desc = clone_desc.clone();
                                                window.close_dialog(cx);
                                                cx.defer(move |cx| {
                                                    let _ = workflow_window::open_from_template(
                                                        app, handler, name, desc, cx,
                                                    );
                                                });
                                            }),
                                        ),
                                ),
                        );
                    rows = rows.child(row);
                }
                rows.into_any_element()
            };

        div()
            .id("workflow-starters-dialog")
            .debug_selector(|| "workflow-starters-dialog".into())
            .flex()
            .flex_col()
            .gap_3()
            .child(status_banner)
            .child(tabs)
            .child(
                div()
                    .debug_selector(|| "workflow-starters-search".into())
                    .child(Input::new(&self.query).cleanable(true)),
            )
            .child(
                div()
                    .id("workflow-starters-scroll")
                    .max_h(px(340.))
                    .overflow_y_scroll()
                    .child(list_container),
            )
    }
}

struct StarterPickerView {
    query: Entity<InputState>,
    starters: Vec<StarterTemplate>,
    editor: gpui_kit::WeakEntity<workflow_editor::WorkflowEditor>,
    _sub: Subscription,
}

impl StarterPickerView {
    fn new(
        starters: Vec<StarterTemplate>,
        editor: gpui_kit::WeakEntity<workflow_editor::WorkflowEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索模板名称、场景或关键词（如 剪贴板 / 下载 / 事件）…")
        });
        let sub = cx.observe(&query, |_, _, cx| cx.notify());
        Self {
            query,
            starters,
            editor,
            _sub: sub,
        }
    }
}

impl Render for StarterPickerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query_text = self.query.read(cx).value().to_string();
        let filtered = filter_starters(&self.starters, StarterCategory::All, &query_text);
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let mut rows = div().flex().flex_col().gap_2();
        for starter in filtered {
            let editor_apply = self.editor.clone();
            let handler = starter.handler.clone();
            let title = starter.title.clone();
            let desc = starter.summary.to_owned();
            let row_id = starter.id.clone();
            rows = rows.child(
                ListItem::new(SharedString::from(format!("editor-starter-item-{row_id}")))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .w_full()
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
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .child(starter.title.clone()),
                                            )
                                            .child(
                                                Tag::secondary()
                                                    .small()
                                                    .child(starter.feature_label),
                                            )
                                            .child(
                                                Tag::secondary()
                                                    .outline()
                                                    .small()
                                                    .child(starter.entry_label),
                                            ),
                                    )
                                    .child(
                                        div().text_xs().text_color(muted).child(starter.summary),
                                    ),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "workflow-starter-apply-{row_id}"
                                )))
                                .debug_selector({
                                    let id = row_id.clone();
                                    move || format!("workflow-starter-apply-{id}")
                                })
                                .label("套用模板")
                                .small()
                                .primary()
                                .on_click(
                                    move |_, window, cx| {
                                        let editor = editor_apply.clone();
                                        let handler = handler.clone();
                                        let title = title.clone();
                                        let desc = desc.clone();
                                        window.close_dialog(cx);
                                        window.defer(cx, move |window, cx| {
                                            let _ = editor.update(cx, |editor, cx| {
                                                editor.dialog_open = false;
                                                editor.apply_starter_template(
                                                    handler, title, desc, window, cx,
                                                );
                                            });
                                        });
                                    },
                                ),
                            ),
                    ),
            );
        }
        div()
            .id("workflow-editor-starter-picker")
            .debug_selector(|| "workflow-editor-starter-picker".into())
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Alert::info(
                    "workflow-starter-picker-hint",
                    SharedString::from("套用模板会保留当前撤销记录（Ctrl+Z 可还原）。"),
                )
                .small(),
            )
            .child(Input::new(&self.query).cleanable(true))
            .child(
                div()
                    .id("workflow-editor-starter-scroll")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .child(rows),
            )
    }
}

fn starter_readme_summary() -> &'static str {
    bundled_workflow_starter_readme()
        .lines()
        .find(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        })
        .unwrap_or("无需编写代码即可试用剪贴板、下载、速启与工具工作流模板。")
}

fn installed_starter_package(app: &ExtensionApplication) -> Option<InstalledPackage> {
    app.packages
        .packages
        .iter()
        .find(|pkg| pkg.manifest.id == WORKFLOW_STARTERS_PACKAGE_ID)
        .cloned()
}

impl ExtensionManagerView {
    pub(crate) fn open_workflow_starters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.application.read(cx).busy || self.application.read(cx).preview.is_some() {
            return;
        }
        if self.detail_sheet_open {
            window.close_sheet(cx);
        }
        self.detail_sheet_open = false;
        self.selected_package = None;
        let application = self.application.clone();
        let manager = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let starters = load_starters();
            let gallery_view =
                cx.new(|cx| StarterGalleryView::new(starters, application, manager, window, cx));
            window.open_dialog(cx, move |dialog, _, cx| {
                let dialog = dialog.bg(crate::theme::overlay_background(cx));
                dialog
                    .w(px(760.))
                    .title("内置入门工作流模板库（10 个开箱即用示例）")
                    .child(gallery_view.clone())
                    .footer(
                        DialogFooter::new().child(DialogClose::new().trigger(|button| {
                            button
                                .label("关闭")
                                .outline()
                                .debug_selector(|| "workflow-starters-close".into())
                        })),
                    )
            });
        });
    }
}

impl workflow_editor::WorkflowEditor {
    pub(super) fn open_starter_template_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked() || self.dialog_open {
            return;
        }
        self.dialog_open = true;
        let editor = cx.weak_entity();
        let starters = load_starters();
        window.defer(cx, move |window, cx| {
            let picker_view =
                cx.new(|cx| StarterPickerView::new(starters, editor.clone(), window, cx));
            let close_editor = editor.clone();
            window.open_dialog(cx, move |dialog, _, cx| {
                let dialog = dialog.bg(crate::theme::overlay_background(cx));
                let on_close_editor = close_editor.clone();
                dialog
                    .w(px(660.))
                    .title("从内置入门模板开始")
                    .child(picker_view.clone())
                    .footer(
                        DialogFooter::new().child(DialogClose::new().trigger(|button| {
                            button
                                .label("取消")
                                .outline()
                                .debug_selector(|| "workflow-starter-picker-cancel".into())
                        })),
                    )
                    .on_close(move |_, window, cx| {
                        let editor = on_close_editor.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = editor.update(cx, |editor, cx| {
                                editor.dialog_open = false;
                                cx.notify();
                            });
                        });
                    })
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_starters_map_all_real_manifest_entries_and_event_warnings() {
        let starters = load_starters();
        assert_eq!(starters.len(), 10);
        for starter in &starters {
            assert_ne!(
                starter.entry_label, "扩展入口",
                "starter {} ({}) fell through to generic entry label",
                starter.id, starter.entry
            );
        }
        let provider = starters
            .iter()
            .find(|s| s.id == "search-refine")
            .expect("search-refine starter");
        assert_eq!(provider.entry, "provider");
        assert_eq!(provider.entry_label, "速启搜索候选");
        assert!(provider.safety_note.contains("显式开启"));

        for event_id in [
            "clipboard-committed",
            "download-created",
            "download-completed",
            "download-failed",
        ] {
            let starter = starters
                .iter()
                .find(|s| s.id == event_id)
                .unwrap_or_else(|| panic!("missing starter {event_id}"));
            assert_eq!(starter.entry_label, "自动事件监听");
            assert_eq!(
                starter.safety_note,
                "自动触发默认关闭，需在示例包详情中显式开启"
            );
        }
    }
}
