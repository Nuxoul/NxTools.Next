//! Business workspace: released Toolbar/Form/ListItem/Empty; Settings is reserved for detail.
//! No replacement list/search controller: the stable InputState filters immutable package projections.
use super::*;
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{
    ActiveTheme as _, IndexPath, Size, StyledExt as _,
    menu::PopupMenuItem,
    select::Select,
    tab::{Tab, TabBar},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkspaceTab {
    Installed,
    Attention,
    Activity,
}

impl WorkspaceTab {
    const ALL: [Self; 3] = [Self::Installed, Self::Attention, Self::Activity];
}

pub(super) const LOCATIONS: [(&str, &str); 5] = [
    ("所有使用位置", ""),
    ("剪贴板", "clipboard"),
    ("下载", "downloads"),
    ("速启", "quick_launch"),
    ("其他工具", "tools"),
];

impl ExtensionManagerView {
    pub(super) fn render_workspace(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let state = self.application.read(cx);
        let busy = state.busy;
        let packages = state.packages.packages.clone();
        let preview = state.preview.is_some();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let view = cx.entity().downgrade();
        let owner = self.application.downgrade();
        let pending = packages
            .iter()
            .filter_map(|package| self.attention_reason(package, cx))
            .collect::<Vec<_>>();
        let selected_tab = WorkspaceTab::ALL
            .iter()
            .position(|tab| *tab == self.workspace_tab)
            .unwrap_or(0);
        let tab_view = view.clone();
        let tabs = TabBar::new("extension-workspace-tabs")
            .underline()
            .small()
            .selected_index(selected_tab)
            .children([
                Tab::new().label(format!("已安装 {}", packages.len())),
                Tab::new().label(format!("待处理 {}", pending.len())),
                Tab::new().label("调用记录"),
            ])
            .on_click(move |index, _, cx| {
                let Some(tab) = WorkspaceTab::ALL.get(*index).copied() else {
                    return;
                };
                let view = tab_view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |view, cx| view.select_workspace_tab(tab, cx));
                });
            });
        let manage_view = view.clone();
        let manage = Button::new("extension-management")
            .debug_selector(|| "extension-management".into())
            .label("更多")
            .outline()
            .with_size(Size::Medium)
            .disabled(busy || preview)
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                for (index, label) in [
                    (0, "运行环境"),
                    (1, "下载链接处理顺序"),
                    (2, "打开扩展目录"),
                    (3, "扩展数据管理"),
                    (4, "内置入门模板库"),
                ] {
                    let manager = manage_view.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let manager = manager.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = manager.update(cx, |view, cx| {
                                match index {
                                    0 => view.open_environment(None, window, cx),
                                    1 => view.open_chain(window, cx),
                                    2 => {
                                        let owner = view.application.downgrade();
                                        cx.defer(move |cx| {
                                            let _ =
                                                owner.update(cx, |app, cx| app.open_directory(cx));
                                        });
                                    }
                                    3 => view.open_storage(None, cx),
                                    _ => view.open_workflow_starters(window, cx),
                                }
                                cx.notify();
                            });
                        });
                    }));
                }
                menu
            });
        let toolbar = Toolbar::new("extension-workspace-toolbar")
            .with_size(Size::Medium)
            .w_full()
            .h_auto()
            .p_0()
            .content(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_xl().font_semibold().child("扩展")),
            )
            .content(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        extensions_settings::view_button(
                            "extension-create-workflow",
                            "新建功能",
                            busy || preview,
                            view.clone(),
                            |view, window, cx| view.open_workflow(None, window, cx),
                        )
                        .primary()
                        .with_size(Size::Medium),
                    )
                    .child(manage)
                    .child(
                        extensions_settings::view_button(
                            "extension-import-open",
                            "导入扩展",
                            busy || preview,
                            view.clone(),
                            |view, window, cx| view.start_workspace_import(window, cx),
                        )
                        .outline()
                        .with_size(Size::Medium),
                    ),
            );
        let workspace = div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(toolbar)
            .child(tabs);
        let mut body = div()
            .id("extension-workspace-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.workspace_scroll)
            .flex()
            .flex_col()
            .gap_3();
        let has_preview = preview;
        if self.import_open && !preview {
            let path = self.path.clone();
            let preview_path = path.clone();
            let preview_owner = owner.clone();
            let pick = owner.clone();
            body = body.child(
                div()
                    .flex_shrink_0()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child("手动检查 ZIP 路径")
                            .child(extensions_settings::view_button(
                                "extension-import-collapse",
                                "收起",
                                busy,
                                view.clone(),
                                |view, _, _| view.import_open = false,
                            )),
                    )
                    .gap_3()
                    .child(
                        Form::new().child(
                            Field::new().label("ZIP 扩展包").child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .debug_selector(|| {
                                                "extension-import-path-control".into()
                                            })
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                Input::new(&path)
                                                    .aria_label("ZIP 扩展包路径")
                                                    .disabled(busy),
                                            ),
                                    )
                                    .child(
                                        extensions_settings::view_button(
                                            "extension-pick-file",
                                            "选择 ZIP",
                                            busy,
                                            view.clone(),
                                            move |_, window, cx| {
                                                let owner = pick.clone();
                                                let source_window_handle =
                                                    crate::ui::native_window_handle(window)
                                                        .unwrap_or_default();
                                                cx.defer(move |cx| {
                                                    let _ = owner.update(cx, |app, cx| {
                                                        app.pick_manifest(source_window_handle, cx)
                                                    });
                                                });
                                            },
                                        )
                                        .with_size(gpui_kit::component::Size::Medium),
                                    )
                                    .child(
                                        Button::new("extension-import-preview")
                                            .debug_selector(|| "extension-import-preview".into())
                                            .label("检查扩展包")
                                            .disabled(busy)
                                            .on_click(move |_, _, cx| {
                                                let path = PathBuf::from(
                                                    preview_path.read(cx).value().as_ref(),
                                                );
                                                let owner = preview_owner.clone();
                                                cx.defer(move |cx| {
                                                    let _ = owner.update(cx, |app, cx| {
                                                        app.preview_path(path, cx)
                                                    });
                                                });
                                            }),
                                    ),
                            ),
                        ),
                    ),
            );
        }
        if self.workspace_tab == WorkspaceTab::Activity {
            return workspace
                .child(body.child(self.render_activity(window, cx)))
                .into_any_element();
        }
        let location = self
            .location
            .read(cx)
            .selected_index(cx)
            .map_or(0, |index| index.row);
        let feature = LOCATIONS.get(location).map_or("", |(_, feature)| *feature);
        let filtered = packages
            .iter()
            .filter(|package| {
                (feature.is_empty()
                    || package
                        .manifest
                        .handlers
                        .iter()
                        .any(|h| h.feature == feature))
                    && (self.workspace_tab != WorkspaceTab::Attention
                        || self.attention_reason(package, cx).is_some())
                    && package_matches(package, &query)
            })
            .collect::<Vec<_>>();
        let count = filtered.len();
        body = body.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .flex_shrink_0()
                .child(
                    div()
                        .debug_selector(|| "extension-catalog-search".into())
                        .flex_1()
                        .max_w(px(365.0))
                        .min_w(px(240.0))
                        .child(
                            Input::new(&self.search)
                                .aria_label("搜索扩展")
                                .prefix(gpui_kit::component::IconName::Search),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .flex_shrink_0()
                        .child(format!("{count} 项")),
                )
                .child(
                    Select::new(&self.location)
                        .with_size(Size::Medium)
                        .w(px(136.0)),
                )
                .child(
                    extensions_settings::view_button(
                        "extension-workflow-starters-open",
                        "内置模板",
                        busy || preview,
                        view.clone(),
                        |view, window, cx| view.open_workflow_starters(window, cx),
                    )
                    .outline()
                    .with_size(Size::Medium),
                ),
        );
        if count > 0 {
            let catalog_view = cx.entity().downgrade();
            let compact = window.viewport_size().height <= px(510.0);
            body = body.child(
                div()
                    .id("extension-catalog-grid")
                    .debug_selector(|| "extension-catalog-grid".into())
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .grid()
                    .relative()
                    .grid_cols(self.catalog_columns)
                    .child(
                        gpui_kit::canvas(
                            move |bounds, _, cx| {
                                let columns = if bounds.size.width >= px(780.0) {
                                    3
                                } else if bounds.size.width >= px(520.0) {
                                    2
                                } else {
                                    1
                                };
                                if catalog_view
                                    .upgrade()
                                    .is_some_and(|view| view.read(cx).catalog_columns != columns)
                                {
                                    let view = catalog_view.clone();
                                    cx.defer(move |cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            view.catalog_columns = columns;
                                            cx.notify();
                                        });
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .gap_2()
                    .children(
                        filtered
                            .into_iter()
                            .map(|package| self.catalog_cell(package, compact, cx)),
                    ),
            );
        }
        if count == 0 && !self.import_open && !has_preview {
            let empty = packages.is_empty();
            let clear = !query.is_empty() || location != 0;
            body = body.child(
                Empty::new()
                    .header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child(if empty {
                                "尚未安装扩展"
                            } else if clear {
                                "没有匹配的扩展"
                            } else {
                                "目前没有待处理事项"
                            }))
                            .description(EmptyDescription::new().child(if empty {
                                "导入本地 ZIP 扩展包。"
                            } else if clear {
                                "换个关键词，或清除筛选。"
                            } else {
                                "所有扩展均无需处理。"
                            })),
                    )
                    .child(extensions_settings::view_button(
                        "extension-empty-action",
                        if empty {
                            "导入第一个扩展"
                        } else if clear {
                            "清除筛选"
                        } else {
                            "返回已安装"
                        },
                        busy,
                        view.clone(),
                        move |view, window, cx| {
                            if empty {
                                view.start_workspace_import(window, cx);
                            } else if clear {
                                view.clear_catalog_filters(window, cx);
                            } else {
                                view.select_workspace_tab(WorkspaceTab::Installed, cx);
                            }
                        },
                    )),
            );
        }
        workspace.child(body).into_any_element()
    }

    fn select_workspace_tab(&mut self, tab: WorkspaceTab, cx: &mut Context<Self>) {
        if self.workspace_tab != tab {
            self.workspace_tab = tab;
            self.workspace_scroll
                .set_offset(gpui_kit::point(px(0.0), px(0.0)));
            cx.notify();
        }
    }

    fn clear_catalog_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.location.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
        });
    }

    fn start_workspace_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.import_open = true;
        let owner = self.application.downgrade();
        let hwnd = crate::ui::native_window_handle(window).unwrap_or_default();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |app, cx| app.pick_manifest(hwnd, cx));
        });
    }

    pub(super) fn package_commands(
        &self,
        package: &nxtools_extensions::InstalledPackage,
        busy: bool,
        cx: &Context<Self>,
    ) -> SettingGroup {
        let package = package.clone();
        let view = cx.entity().downgrade();
        let owner = self.application.downgrade();
        let aliases = self.aliases.clone();
        let target = self.alias_target.clone();
        SettingGroup::new()
            .variant(gpui_kit::component::group_box::GroupBoxVariant::Normal)
            .item(
                SettingItem::render(move |_, _, _| {
                    let mut content = div().w_full().min_w_0().flex().flex_col().gap_3();
                    for handler in package.manifest.handlers.iter().filter(|handler| {
                        matches!(handler.feature.as_str(), "quick_launch" | "tools")
                    }) {
                        let mut row = div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when(handler.feature != "tools", |row| {
                                row.child(usage::handler_heading(handler))
                            })
                            .child(usage::copy(
                                format!("extension-detail-trigger-{}", handler.id),
                                usage::trigger(&package, handler),
                            ));
                        if handler.feature == "quick_launch" {
                            let package_id = package.manifest.id.clone();
                            let handler_id = handler.id.clone();
                            let keywords = package.keywords(handler).join(" ");
                            row = row.when(!keywords.is_empty(), |row| {
                                row.child(format!("关键词：{keywords}"))
                            });
                            if target.as_ref() == Some(&(package_id.clone(), handler_id.clone())) {
                                let input = aliases.clone();
                                row = row.child(
                                    Form::new()
                                        .child(
                                            Field::new().label("新关键词").child(
                                                Input::new(&aliases)
                                                    .aria_label("扩展命令关键词")
                                                    .disabled(busy),
                                            ),
                                        )
                                        .footer(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap_2()
                                                .child(extensions_settings::view_button(
                                                    "extension-save-aliases",
                                                    "保存关键词",
                                                    busy,
                                                    view.clone(),
                                                    move |view, _, cx| {
                                                        let aliases = input
                                                            .read(cx)
                                                            .value()
                                                            .split_whitespace()
                                                            .map(str::to_owned)
                                                            .collect();
                                                        let owner = view.application.downgrade();
                                                        let id = package_id.clone();
                                                        let handler = handler_id.clone();
                                                        cx.defer(move |cx| {
                                                            let _ = owner.update(cx, |app, cx| {
                                                                app.set_aliases(
                                                                    id, handler, aliases, cx,
                                                                )
                                                            });
                                                        });
                                                    },
                                                ))
                                                .child(extensions_settings::view_button(
                                                    "extension-cancel-aliases",
                                                    "取消编辑",
                                                    busy,
                                                    view.clone(),
                                                    |view, _, _| view.alias_target = None,
                                                )),
                                        ),
                                );
                            } else {
                                row = row.child(extensions_settings::view_button(
                                    format!("extension-edit-{}-{}", package_id, handler_id),
                                    "修改关键词",
                                    busy,
                                    view.clone(),
                                    move |view, window, cx| {
                                        view.alias_target =
                                            Some((package_id.clone(), handler_id.clone()));
                                        view.aliases.update(cx, |input, cx| {
                                            input.set_value(keywords.clone(), window, cx);
                                            input.focus(window, cx);
                                        });
                                    },
                                ));
                            }
                            if handler.entry == "provider" {
                                row = row.child(extensions_settings::view_button(
                                    format!("extension-provider-trigger-{}", handler.id),
                                    "设置触发方式",
                                    busy,
                                    view.clone(),
                                    |view, _, _| view.detail_initial_page = 3,
                                ));
                            }
                        }
                        if handler.feature == "tools" {
                            let choices = match &handler.action {
                                nxtools_extensions::DeclarativeAction::Items { items } => items
                                    .iter()
                                    .map(|item| (Some(item.id.clone()), item.title.clone()))
                                    .collect::<Vec<_>>(),
                                _ => vec![(None, handler.title.clone())],
                            };
                            for (item, title) in choices {
                                let id = package.manifest.id.clone();
                                let handler_id = handler.id.clone();
                                if matches!(
                                    handler.action,
                                    nxtools_extensions::DeclarativeAction::Workflow { .. }
                                ) {
                                    let application = owner.clone();
                                    row = row.child(extensions_settings::view_button(
                                        format!("extension-run-{}-{}-action", id, handler_id),
                                        title,
                                        busy || !package.enabled,
                                        view.clone(),
                                        move |_, window, cx| {
                                            if let Some(application) = application.upgrade() {
                                                workflow_manual_input(
                                                    application,
                                                    id.clone(),
                                                    handler_id.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    ));
                                    continue;
                                }
                                row = row.child(extensions_settings::app_button(
                                    format!(
                                        "extension-run-{}-{}-{}",
                                        id,
                                        handler_id,
                                        item.as_deref().unwrap_or("action")
                                    ),
                                    title,
                                    busy || !package.enabled,
                                    owner.clone(),
                                    move |app, cx| {
                                        app.execute_tool_action(
                                            &id,
                                            &handler_id,
                                            item.as_deref(),
                                            cx,
                                        )
                                    },
                                ));
                            }
                        }
                        content = content.child(row);
                    }
                    content
                })
                .keywords(["命令", "工具", "关键词"]),
            )
    }
}

pub(super) fn feature_label(feature: &str) -> &str {
    match feature {
        "quick_launch" => "快速启动",
        "clipboard" => "剪贴板",
        "downloads" => "下载",
        "tools" => "工具",
        other => other,
    }
}

fn package_matches(package: &nxtools_extensions::InstalledPackage, query: &str) -> bool {
    query.is_empty()
        || package.manifest.name.to_lowercase().contains(query)
        || package.manifest.id.to_lowercase().contains(query)
        || package.manifest.description.to_lowercase().contains(query)
        || package.manifest.handlers.iter().any(|handler| {
            handler.title.to_lowercase().contains(query)
                || feature_label(&handler.feature).contains(query)
                || handler.feature.contains(query)
                || usage::entry_label(handler).contains(query)
                || usage::trigger(package, handler)
                    .to_lowercase()
                    .contains(query)
                || package
                    .keywords(handler)
                    .iter()
                    .any(|keyword| keyword.to_lowercase().contains(query))
        })
}

pub(super) fn workflow_manual_input(
    application: Entity<ExtensionApplication>,
    package_id: String,
    handler_id: String,
    window: &mut Window,
    cx: &mut App,
) {
    use gpui_kit::component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogAction, DialogClose, DialogFooter},
        input::{Textarea, TextareaState},
    };
    let text = cx.new(|cx| TextareaState::new(window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        let dialog = dialog.bg(crate::theme::overlay_background(cx));
        let submitted = text.clone();
        let application = application.clone();
        let package_id = package_id.clone();
        let handler_id = handler_id.clone();
        dialog
            .title("运行手动功能")
            .child(
                Form::new().child(
                    Field::new().label("本次输入").child(
                        div()
                            .debug_selector(|| "workflow-manual-input".into())
                            .child(Textarea::new(&text).h(px(120.))),
                    ),
                ),
            )
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| {
                        button
                            .label("取消")
                            .outline()
                            .debug_selector(|| "workflow-manual-cancel".into())
                    }))
                    .child(
                        DialogAction::new().child(
                            Button::new("workflow-manual-run")
                                .label("运行")
                                .primary()
                                .with_size(Size::Medium)
                                .debug_selector(|| "workflow-manual-run".into()),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| {
                let input = submitted.read(cx).value().to_string();
                let application = application.clone();
                let package_id = package_id.clone();
                let handler_id = handler_id.clone();
                window.defer(cx, move |_, cx| {
                    application.update(cx, |app, cx| {
                        app.invoke_manual(
                            package_id,
                            handler_id,
                            "tools",
                            serde_json::json!({"input": input}),
                            cx,
                        )
                    });
                });
                true
            })
    });
}

#[cfg(test)]
mod workflow_manual_tests {
    use super::*;
    use gpui_kit::{TestAppContext, WeakEntity};

    #[gpui_kit::test]
    fn workflow_manual_dialog_cancel_does_not_dispatch(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let application = cx.new(|_| {
            ExtensionApplication::new(
                nxtools_core::AppConfig::default(),
                Default::default(),
                None,
                WeakEntity::new_invalid(),
            )
        });
        let owner = application.clone();
        let (_, window) = cx.add_window_view(move |window, cx| {
            let manager = cx.new(|cx| ExtensionManagerView::new(owner, window, cx));
            gpui_kit::base::Root::new(manager, window, cx)
        });
        window.update(|window, cx| {
            workflow_manual_input(
                application.clone(),
                "fixture.manual".into(),
                "run".into(),
                window,
                cx,
            )
        });
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("workflow-manual-input").is_some());
        assert!(!window.read(|cx| application.read(cx).has_pending_manual()));
        let cancel = window
            .debug_bounds("workflow-manual-cancel")
            .expect("official cancel");
        window.simulate_click(cancel.center(), gpui_kit::Modifiers::default());
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("workflow-manual-input").is_none());
        assert!(!window.read(|cx| application.read(cx).has_pending_manual()));
    }
}
