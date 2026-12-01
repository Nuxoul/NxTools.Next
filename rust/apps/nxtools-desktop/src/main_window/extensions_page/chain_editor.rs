use super::*;
use gpui_kit::component::{
    ActiveTheme as _, Sizable, Size, StyledExt as _, menu::PopupMenuItem, toolbar::Toolbar,
};
use gpui_kit::{EntityId, KeyDownEvent, Render};

struct ProcedureState {
    focus: FocusHandle,
    selected: Option<HandlerReference>,
    help: Option<String>,
}

#[derive(Clone)]
struct ResolverDrag {
    owner: EntityId,
    host: String,
    route: Vec<HandlerReference>,
    reference: HandlerReference,
}

struct ResolverDragLabel(String);
impl Render for ResolverDragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ListItem::new("extension-chain-drag-label")
            .selected(true)
            .bg(cx.theme().background)
            .child(self.0.clone())
    }
}

#[derive(Clone, Copy)]
enum RouteCommand {
    Up,
    Down,
    Remove,
}

fn move_reference(
    route: &mut Vec<HandlerReference>,
    reference: &HandlerReference,
    before: usize,
) -> bool {
    let Some(from) = route.iter().position(|item| item == reference) else {
        return false;
    };
    if before > route.len() || before == from || before == from + 1 {
        return false;
    }
    let item = route.remove(from);
    route.insert(if before > from { before - 1 } else { before }, item);
    true
}

fn change_route(
    route: &mut Vec<HandlerReference>,
    reference: &HandlerReference,
    command: RouteCommand,
) -> bool {
    let Some(index) = route.iter().position(|item| item == reference) else {
        return false;
    };
    match command {
        RouteCommand::Up if index > 0 => move_reference(route, reference, index - 1),
        RouteCommand::Down if index + 1 < route.len() => {
            move_reference(route, reference, index + 2)
        }
        RouteCommand::Remove => {
            route.remove(index);
            true
        }
        _ => false,
    }
}

fn resolver_candidates(registry: &PackageRegistry) -> Vec<HandlerReference> {
    let mut references = Vec::new();
    for package in &registry.packages {
        for handler in &package.manifest.handlers {
            if handler.feature == "downloads" && handler.entry == "resolve" {
                let reference = HandlerReference {
                    package_id: package.manifest.id.clone(),
                    handler_id: handler.id.clone(),
                };
                if !references.contains(&reference) {
                    references.push(reference);
                }
            }
        }
    }
    references
}

fn resolver_package<'a>(
    registry: &'a PackageRegistry,
    reference: &HandlerReference,
) -> Option<&'a InstalledPackage> {
    registry.packages.iter().find(|package| {
        package.manifest.id == reference.package_id
            && package.manifest.handlers.iter().any(|handler| {
                handler.id == reference.handler_id
                    && handler.feature == "downloads"
                    && handler.entry == "resolve"
            })
    })
}

fn resolver_eligible(package: &InstalledPackage, reference: &HandlerReference) -> bool {
    current_trust(package)
        || package.manifest.handlers.iter().any(|handler| {
            handler.id == reference.handler_id
                && crate::extensions::service::builtin_workflow_role(package, handler)
                    == Some(nxtools_extensions::workflow::WorkflowRole::DownloadResolve)
        })
}

fn availability(registry: &PackageRegistry, reference: &HandlerReference) -> &'static str {
    match resolver_package(registry, reference) {
        None => "处理器已移除或不再支持解析，可移除或替换",
        Some(package) if !resolver_eligible(package, reference) => "未信任，请先在扩展中确认信任",
        Some(package) if !package.enabled => "未启用，可配置顺序；测试前需启用",
        Some(_) => "可用",
    }
}

fn drop_matches(drag: &ResolverDrag, owner: EntityId, draft: &ChainDraft) -> bool {
    drag.owner == owner
        && drag.host == draft.host
        && drag.route == draft.route
        && draft.custom
        && draft.testing.is_none()
        && draft.route.contains(&drag.reference)
}

fn procedure_state(owner: EntityId, window: &mut Window, cx: &mut App) -> Entity<ProcedureState> {
    window.use_keyed_state(
        format!("extension-chain-procedure-{owner:?}"),
        cx,
        |_, cx| ProcedureState {
            help: None,
            focus: cx.focus_handle(),
            selected: None,
        },
    )
}

fn site(value: &str) -> Result<(String, url::Url), String> {
    let value = value.trim();
    let candidate = if value.contains("://") {
        value.to_owned()
    } else {
        format!("https://{value}/")
    };
    let url = url::Url::parse(&candidate)
        .map_err(|_| "请输入有效的网站域名或 HTTP(S) 示例链接".to_owned())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("请输入不含用户名和密码的 HTTP(S) 链接".into());
    }
    let host = url
        .host_str()
        .filter(|_| !value.is_empty())
        .ok_or_else(|| "请输入网站或示例链接".to_owned())?
        .to_ascii_lowercase();
    Ok((host, url))
}

fn name(registry: &PackageRegistry, reference: &HandlerReference) -> String {
    registry
        .packages
        .iter()
        .find(|package| package.manifest.id == reference.package_id)
        .and_then(|package| {
            package
                .manifest
                .handlers
                .iter()
                .find(|handler| handler.id == reference.handler_id)
                .map(|handler| format!("{} · {}", package.manifest.name, handler.title))
        })
        .unwrap_or_else(|| reference_label(reference))
}

impl ExtensionManagerView {
    /// Restore the original route after the existing package settings Sheet closes.
    pub(in crate::main_window::extensions_page) fn resume_chain_after_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut draft) = self.parked_chain_draft.take() else {
            return false;
        };
        let selected = draft
            .choice
            .read(cx)
            .selected_index(cx)
            .and_then(|index| draft.candidates.get(index.row))
            .cloned();
        let registry = &self.application.read(cx).packages;
        draft.candidates = resolver_candidates(registry);
        let labels = draft
            .candidates
            .iter()
            .map(|reference| {
                format!(
                    "{} · {}",
                    name(registry, reference),
                    availability(registry, reference)
                )
            })
            .collect::<Vec<_>>();
        let selected = selected
            .and_then(|reference| {
                draft
                    .candidates
                    .iter()
                    .position(|candidate| candidate == &reference)
            })
            .map(|index| IndexPath::default().row(index));
        draft.choice = cx.new(|cx| SelectState::new(labels, selected, window, cx));
        self.chain_draft = Some(draft);
        self.draft_error = None;
        self.chain_host
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
        true
    }

    fn chain_package_settings(
        &mut self,
        reference: &HandlerReference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.application.read(cx).busy
            || self
                .chain_draft
                .as_ref()
                .is_none_or(|draft| draft.testing.is_some())
        {
            return;
        }
        if !self
            .application
            .read(cx)
            .packages
            .packages
            .iter()
            .any(|package| {
                package.manifest.id == reference.package_id && !package.manifest.settings.is_empty()
            })
        {
            return;
        }
        self.parked_chain_draft = self.chain_draft.take();
        self.open_settings(reference.package_id.clone(), window, cx);
        cx.notify();
    }

    fn chain_command(
        &mut self,
        reference: &HandlerReference,
        command: RouteCommand,
        cx: &mut Context<Self>,
    ) {
        if self.application.read(cx).busy {
            return;
        }
        if let Some(draft) = &mut self.chain_draft
            && draft.custom
            && draft.testing.is_none()
            && change_route(&mut draft.route, reference, command)
        {
            draft.test_result = None;
            self.draft_error = None;
            cx.notify();
        }
    }

    fn chain_drop_target(
        &self,
        index: usize,
        busy: bool,
        owner: EntityId,
        focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let line = cx.theme().primary;
        div()
            .id(("extension-chain-insert", index))
            .debug_selector(move || format!("extension-chain-insert-{index}"))
            .w_full()
            .h(px(12.))
            .flex_shrink_0()
            .border_t_2()
            .border_color(gpui_kit::transparent_black())
            .when(!busy, |target| {
                target
                    .drag_over::<ResolverDrag>(move |style, drag, _, _| {
                        if drag.owner == owner {
                            style.border_color(line)
                        } else {
                            style
                        }
                    })
                    .on_drop(cx.listener(move |view, drag: &ResolverDrag, window, cx| {
                        if view.application.read(cx).busy {
                            return;
                        }
                        if let Some(draft) = &mut view.chain_draft
                            && drop_matches(drag, owner, draft)
                            && move_reference(&mut draft.route, &drag.reference, index)
                        {
                            draft.test_result = None;
                            view.draft_error = None;
                            focus.focus(window, cx);
                            cx.notify();
                        }
                    }))
            })
    }
    pub(super) fn initialize_chain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.resume_chain_after_settings(window, cx) {
            return;
        }
        let registry = &self.application.read(cx).packages;
        let candidates = resolver_candidates(registry);
        let labels = candidates
            .iter()
            .map(|reference| {
                format!(
                    "{} · {}",
                    name(registry, reference),
                    availability(registry, reference)
                )
            })
            .collect::<Vec<_>>();
        let choice = cx.new(|cx| SelectState::new(labels, None, window, cx));
        self.chain_draft = Some(ChainDraft {
            route: Vec::new(),
            candidates,
            choice,
            host: String::new(),
            custom: false,
            testing: None,
            test_result: None,
        });
        self.draft_error = None;
        self.chain_host.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
    }

    #[cfg(debug_assertions)]
    pub(in crate::main_window::extensions_page) fn initialize_chain_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.initialize_chain(window, cx);
        self.chain_host.update(cx, |input, cx| {
            input.set_value(
                "https://github.com/example/project/releases/download/v1/example.zip",
                window,
                cx,
            )
        });
        self.load_chain_site(cx);
        if let Some(draft) = &mut self.chain_draft {
            draft.custom = true;
            draft.route = draft.candidates.iter().take(1).cloned().collect();
        }
    }

    pub(crate) fn load_chain_site(&mut self, cx: &mut Context<Self>) {
        let (host, _) = match site(&self.chain_host.read(cx).value()) {
            Ok(site) => site,
            Err(error) => {
                self.draft_error = Some(error);
                return;
            }
        };
        let registry = &self.application.read(cx).packages;
        if let Some(draft) = &mut self.chain_draft {
            draft.custom = registry.resolver_chains.contains_key(&host);
            draft.route = registry
                .resolver_chains
                .get(&host)
                .cloned()
                .unwrap_or_default();
            draft.host = host;
            draft.test_result = None;
        }
        self.draft_error = None;
    }

    fn save_chain_draft(&mut self, cx: &mut Context<Self>) {
        let (host, _) = match site(&self.chain_host.read(cx).value()) {
            Ok(site) => site,
            Err(error) => {
                self.draft_error = Some(error);
                return;
            }
        };
        let Some(draft) = self.chain_draft.as_ref() else {
            return;
        };
        if !draft.host.is_empty() && draft.host != host {
            self.draft_error = Some("网站已改变，请先读取该网站配置再编辑".into());
            return;
        }
        if draft.custom && draft.route.is_empty() {
            self.draft_error = Some("请添加处理步骤，或切换为默认处理".into());
            return;
        }
        let route = if draft.custom {
            draft.route.clone()
        } else {
            Vec::new()
        };
        let owner = self.application.downgrade();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |app, cx| app.set_resolver_chain(host, route, cx));
        });
        self.draft_error = None;
    }

    fn test_chain_draft(&mut self, cx: &mut Context<Self>) {
        let (host, url) = match site(&self.chain_host.read(cx).value()) {
            Ok(site) => site,
            Err(error) => {
                self.draft_error = Some(error);
                return;
            }
        };
        let Some(draft) = self.chain_draft.as_mut() else {
            return;
        };
        if draft.testing.is_some() {
            return;
        }
        if !draft.host.is_empty() && draft.host != host {
            self.draft_error = Some("网站已改变，请先读取该网站配置再测试".into());
            return;
        }
        let app = self.application.read(cx);
        let Some(service) = app.resolver_test_service() else {
            self.draft_error = Some("扩展运行通道不可用".into());
            return;
        };
        let id = uuid::Uuid::new_v4();
        let (cancel, cancellation) = tokio::sync::watch::channel(false);
        let task = service.test_resolver(
            app.packages.clone(),
            url.to_string(),
            draft.route.clone(),
            draft.custom,
            cancellation,
        );
        draft.testing = Some((id, cancel));
        draft.test_result = None;
        self.draft_error = None;
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .unwrap_or(Err(nxtools_download::DownloadResolutionError::Rejected))
                .map_err(|error| match error {
                    nxtools_download::DownloadResolutionError::Cancelled => "解析已取消".to_owned(),
                    nxtools_download::DownloadResolutionError::IdentityChanged => {
                        "扩展状态已改变，请重新读取配置".to_owned()
                    }
                    _ => {
                        "解析未完成，请检查处理器启用、信任和设置；不会自动跳过失败步骤".to_owned()
                    }
                });
            let _ = this.update(cx, |view, cx| {
                if let Some(draft) = &mut view.chain_draft
                    && draft
                        .testing
                        .as_ref()
                        .is_some_and(|(pending, _)| *pending == id)
                {
                    draft.testing = None;
                    draft.test_result = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(in crate::main_window::extensions_page) fn render_chain(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let draft = self.chain_draft.as_ref().expect("chain editor");
        let registry = self.application.read(cx).packages.clone();
        let busy = self.application.read(cx).busy || draft.testing.is_some();
        let view = cx.entity().downgrade();
        let header = Toolbar::new("extension-chain-header")
            .with_size(Size::Medium)
            .w_full()
            .p_0()
            .content(
                div()
                    .flex_1()
                    .text_xl()
                    .font_semibold()
                    .child("下载链接处理顺序"),
            )
            .content(
                div()
                    .flex()
                    .gap_2()
                    .child(view_button(
                        "extension-chain-test",
                        "测试解析",
                        busy,
                        view.clone(),
                        |view, _, cx| view.test_chain_draft(cx),
                    ))
                    .child(view_button(
                        "extension-chain-stop",
                        "停止解析",
                        draft.testing.is_none(),
                        view.clone(),
                        |view, _, _| {
                            if let Some((_, cancel)) = view
                                .chain_draft
                                .as_ref()
                                .and_then(|draft| draft.testing.as_ref())
                            {
                                let _ = cancel.send(true);
                            }
                        },
                    ))
                    .child(
                        view_button(
                            "extension-chain-save",
                            "保存顺序",
                            busy,
                            view.clone(),
                            |view, _, cx| view.save_chain_draft(cx),
                        )
                        .primary(),
                    )
                    .child(view_button(
                        "extension-chain-cancel",
                        "返回扩展",
                        self.application.read(cx).busy,
                        view.clone(),
                        |view, _, _| {
                            if let Some(draft) = view.chain_draft.take()
                                && let Some((_, cancel)) = draft.testing
                            {
                                let _ = cancel.send(true);
                            }
                            view.draft_error = None;
                        },
                    )),
            );
        let saved = registry
            .resolver_chains
            .keys()
            .chain(registry.resolver_preferences.keys())
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        let saved_view = view.clone();
        let saved_menu = Button::new("extension-chain-saved")
            .label("已保存的网站")
            .outline()
            .disabled(busy || saved.is_empty())
            .dropdown_menu(move |mut menu, _, _| {
                for host in &saved {
                    let host = host.clone();
                    let manager = saved_view.clone();
                    menu = menu.item(
                        gpui_kit::component::menu::PopupMenuItem::new(host.clone()).on_click(
                            move |_, window, cx| {
                                let manager = manager.clone();
                                let host = host.clone();
                                window.defer(cx, move |window, cx| {
                                    let _ = manager.update(cx, |view, cx| {
                                        view.chain_host.update(cx, |input, cx| {
                                            input.set_value(host, window, cx)
                                        });
                                        view.load_chain_site(cx);
                                        cx.notify();
                                    });
                                });
                            },
                        ),
                    );
                }
                menu
            });
        let form = Form::new().child(
            Field::new().label("网站或示例链接").child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.chain_host)
                                .aria_label("网站或示例链接")
                                .disabled(busy),
                        ),
                    )
                    .child(view_button(
                        "extension-chain-load",
                        "读取配置",
                        busy,
                        view.clone(),
                        |view, _, cx| view.load_chain_site(cx),
                    ))
                    .child(saved_menu),
            ),
        );
        let toggle_view = view.clone();
        let custom = Switch::new("extension-chain-custom")
            .label("自定义处理步骤")
            .checked(draft.custom)
            .disabled(busy)
            .on_change(move |checked, _, cx| {
                let view = toggle_view.clone();
                let checked = *checked;
                cx.defer(move |cx| {
                    let _ = view.update(cx, |view, cx| {
                        if let Some(draft) = &mut view.chain_draft {
                            draft.custom = checked;
                            draft.test_result = None;
                        }
                        cx.notify();
                    });
                });
            });
        let matched = site(&self.chain_host.read(cx).value())
            .ok()
            .map(|(host, url)| {
                if draft.custom {
                    format!("适用网站：{host} · 自定义 {} 步", draft.route.len())
                } else {
                    let mut defaults = registry.clone();
                    defaults.resolver_chains.remove(&host);
                    match defaults.resolver_route(&url) {
                        Ok(route) if route.is_empty() => {
                            format!("适用网站：{host} · 默认不改写链接")
                        }
                        Ok(route) => format!(
                            "适用网站：{host} · 默认：{}",
                            route
                                .iter()
                                .map(|reference| name(&registry, reference))
                                .collect::<Vec<_>>()
                                .join(" → ")
                        ),
                        Err(_) => {
                            format!("适用网站：{host} · 默认处理器冲突或不可用，请选择自定义步骤")
                        }
                    }
                }
            })
            .unwrap_or_else(|| "填写网站或示例链接，只读取匹配信息，不会执行扩展".into());
        let mut body = div()
            .id("extension-chain-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(form)
            .child(custom)
            .child(matched)
            .child(
                div()
                    .text_sm()
                    .child("输入链接 → 按顺序处理（未处理则继续，失败则停止） → 最终链接"),
            );
        if draft.custom {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Select::new(&draft.choice)
                                .placeholder("选择要添加的解析步骤")
                                .accessibility_label("可选解析处理器")
                                .disabled(busy),
                        ),
                    )
                    .child(view_button(
                        "extension-chain-add",
                        "添加步骤",
                        busy || draft.route.len() >= 8,
                        view.clone(),
                        |view, _, cx| {
                            if view.application.read(cx).busy { return; }
                            let Some(draft) = view.chain_draft.as_mut() else {
                                return;
                            };
                            if draft.testing.is_some() || !draft.custom { return; }
                            let reference = draft
                                .choice
                                .read(cx)
                                .selected_index(cx)
                                .and_then(|index| draft.candidates.get(index.row))
                                .cloned();
                            if let Some(reference) = reference {
                                if !resolver_package(&view.application.read(cx).packages, &reference).is_some_and(|package| resolver_eligible(package, &reference)) {
                                    view.draft_error = Some("此处理器尚未信任或已不可用，请先在扩展中确认信任；已启用不是添加步骤的前提".into());
                                    return;
                                }
                                if draft.route.len() < 8 && !draft.route.contains(&reference) {
                                    draft.route.push(reference);
                                    draft.test_result = None;
                                } else {
                                    view.draft_error =
                                        Some("最多 8 步，且不能重复同一处理器".into());
                                }
                            } else {
                                view.draft_error = Some("请选择处理器".into());
                            }
                        },
                    )),
            );
            let owner = cx.entity_id();
            let procedure = procedure_state(owner, window, cx);
            let focus = procedure.read(cx).focus.clone();
            let selected = procedure.read(cx).selected.clone();
            let key_state = procedure.clone();
            let route_len = draft.route.len();
            let mut rows = div()
                .id("extension-chain-procedure")
                .debug_selector(|| "extension-chain-procedure".into())
                .track_focus(&focus)
                .tab_stop(true)
                .flex()
                .flex_col()
                .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                    let state = key_state.read(cx);
                    if !state.focus.is_focused(window) {
                        return;
                    }
                    let modifiers = event.keystroke.modifiers;
                    if !modifiers.control || modifiers.alt || modifiers.shift || modifiers.platform
                    {
                        return;
                    }
                    let command = match event.keystroke.key.as_str() {
                        "up" => RouteCommand::Up,
                        "down" => RouteCommand::Down,
                        _ => return,
                    };
                    let Some(reference) = state.selected.clone() else {
                        return;
                    };
                    cx.stop_propagation();
                    view.chain_command(&reference, command, cx);
                }));
            if draft.route.is_empty() {
                rows = rows.child("尚未添加处理步骤。也可切回默认处理。");
            }
            for (index, reference) in draft.route.iter().enumerate() {
                let label = format!(
                    "{}. {} · {}",
                    index + 1,
                    name(&registry, reference),
                    availability(&registry, reference)
                );
                let mut actions = div().flex().gap_2();
                for (suffix, label, command, boundary) in [
                    ("up", "上移", RouteCommand::Up, index == 0),
                    ("down", "下移", RouteCommand::Down, index + 1 == route_len),
                    ("remove", "移除", RouteCommand::Remove, false),
                ] {
                    let selector = format!("extension-chain-{suffix}-{index}");
                    let scope = window
                        .use_keyed_state(format!("scope-{selector}"), cx, |_, cx| cx.focus_handle())
                        .read(cx)
                        .clone();
                    self.control_scopes
                        .borrow_mut()
                        .insert(selector.clone(), scope.clone());
                    let reference = reference.clone();
                    let action_focus = focus.clone();
                    actions = actions.child(
                        div()
                            .id(format!("scope-root-{selector}"))
                            .track_focus(&scope)
                            .tab_stop(false)
                            .child(view_button(
                                selector,
                                label,
                                busy || boundary,
                                view.clone(),
                                move |view, window, cx| {
                                    action_focus.focus(window, cx);
                                    view.chain_command(&reference, command, cx);
                                },
                            )),
                    );
                }
                let row_state = procedure.clone();
                let click_reference = reference.clone();
                let drag_state = procedure.clone();
                let drag_reference = reference.clone();
                let drag_label = name(&registry, reference);
                let menu_view = view.clone();
                let menu_reference = reference.clone();
                let menu_state = procedure.clone();
                let settings_available = registry.packages.iter().any(|package| {
                    package.manifest.id == reference.package_id
                        && !package.manifest.settings.is_empty()
                });
                let help = format!(
                    "{}：接收上一步链接，输出交给下一步；未处理时继续，失败时停止。设置由扩展全局共享，不能在此覆盖参数。",
                    name(&registry, reference)
                );
                let row = ListItem::new(format!(
                    "extension-chain-stage-{}-{}",
                    reference.package_id, reference.handler_id
                ))
                .debug_selector(move || format!("extension-chain-stage-{index}"))
                .accessibility_label(label.clone())
                .selected(selected.as_ref() == Some(reference))
                .on_click(move |_, window, cx| {
                    row_state.update(cx, |state, cx| {
                        state.selected = Some(click_reference.clone());
                        state.focus.focus(window, cx);
                        cx.notify();
                    });
                })
                .when(!busy, |row| {
                    row.on_drag(
                        ResolverDrag {
                            owner,
                            host: draft.host.clone(),
                            route: draft.route.clone(),
                            reference: reference.clone(),
                        },
                        move |_, _, window, cx| {
                            drag_state.update(cx, |state, cx| {
                                state.selected = Some(drag_reference.clone());
                                state.focus.focus(window, cx);
                                cx.notify();
                            });
                            cx.new(|_| ResolverDragLabel(drag_label.clone()))
                        },
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(label)
                        .child(actions),
                )
                .context_menu(move |mut menu, window, cx| {
                    let selection = menu_reference.clone();
                    menu_state.update(cx, |state, cx| {
                        state.selected = Some(selection);
                        state.focus.focus(window, cx);
                        cx.notify();
                    });
                    for (label, command, boundary) in [
                        ("上移", RouteCommand::Up, index == 0),
                        ("下移", RouteCommand::Down, index + 1 == route_len),
                        ("移除", RouteCommand::Remove, false),
                    ] {
                        let manager = menu_view.clone();
                        let reference = menu_reference.clone();
                        let focus = menu_state.read(cx).focus.clone();
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .disabled(busy || boundary)
                                .on_click(move |_, window, cx| {
                                    let manager = manager.clone();
                                    let reference = reference.clone();
                                    let focus = focus.clone();
                                    window.defer(cx, move |window, cx| {
                                        let _ = manager.update(cx, |view, cx| {
                                            focus.focus(window, cx);
                                            view.chain_command(&reference, command, cx);
                                        });
                                    });
                                }),
                        );
                    }
                    let manager = menu_view.clone();
                    let reference = menu_reference.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new("扩展全局设置（保留顺序）")
                            .disabled(busy || !settings_available)
                            .on_click(move |_, window, cx| {
                                let manager = manager.clone();
                                let reference = reference.clone();
                                window.defer(cx, move |window, cx| {
                                    let _ = manager.update(cx, |view, cx| {
                                        view.chain_package_settings(&reference, window, cx)
                                    });
                                });
                            }),
                    );
                    let state = menu_state.clone();
                    let help = help.clone();
                    menu.item(
                        PopupMenuItem::new("处理器帮助").on_click(move |_, window, cx| {
                            let state = state.clone();
                            let help = help.clone();
                            window.defer(cx, move |window, cx| {
                                state.update(cx, |state, cx| {
                                    state.help = Some(help);
                                    state.focus.focus(window, cx);
                                    cx.notify();
                                });
                            });
                        }),
                    )
                });
                rows = rows
                    .child(self.chain_drop_target(index, busy, owner, focus.clone(), cx))
                    .child(row);
            }
            rows = rows.child(self.chain_drop_target(draft.route.len(), busy, owner, focus, cx));
            body = body
                .child("拖动步骤到插入线调整顺序；选中步骤后按 Ctrl+↑ / Ctrl+↓，或右键查看操作。")
                .child(rows);
            if let Some(help) = &procedure.read(cx).help {
                body = body.child(Alert::new("extension-chain-help", help.clone()).small());
            }
        }
        body = body.child("处理器设置由扩展全局共享；此处只编排顺序。默认处理保留已有单处理器偏好。测试只解析，不探测、不创建下载任务。");
        if let Some(result) = &draft.test_result {
            body = match result {
                Ok(result) => body.child(
                    Alert::success(
                        "extension-chain-result",
                        format!(
                            "{} · 完成 {} 个处理阶段\n{}",
                            if result.changed {
                                "链接已改写"
                            } else {
                                "链接未改变"
                            },
                            result.stages,
                            result.url
                        ),
                    )
                    .small(),
                ),
                Err(error) => {
                    body.child(Alert::error("extension-chain-result", error.clone()).small())
                }
            };
        }
        if let Some(error) = &self.draft_error {
            body = body.child(Alert::error("extension-chain-error", error.clone()).small());
        }
        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(header)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn website_and_example_link_share_the_same_route_key() {
        assert_eq!(site("Example.Test").expect("domain").0, "example.test");
        assert_eq!(
            site("https://Example.Test/path?q=1").expect("link").0,
            "example.test"
        );
        assert!(site("file:///C:/example").is_err());
        assert!(site("https://user:password@example.test/").is_err());
        assert!(site("").is_err());
    }
}

#[cfg(test)]
#[path = "chain_editor_tests.rs"]
mod route_tests;

#[cfg(test)]
mod workflow_admission_tests {
    use super::*;
    #[test]
    fn builtin_resolver_can_be_added_while_disabled_without_script_trust() {
        let bytes = br#"{"schema_version":1,"id":"fixture.workflow-resolver","name":"Resolver","version":"1","handlers":[{"id":"resolve","title":"Resolve","feature":"downloads","entry":"resolve","action":{"type":"workflow","definition":{"version":1,"steps":[],"result":{"kind":"not_handled"}}}}]}"#;
        let mut registry = PackageRegistry::default();
        registry
            .install(
                nxtools_extensions::ImportPreview::from_json(bytes).expect("workflow registration"),
                "owned".into(),
                false,
            )
            .expect("install");
        let reference = resolver_candidates(&registry).pop().expect("candidate");
        let package = resolver_package(&registry, &reference).expect("current handler");
        assert!(package.trust.is_none());
        assert!(resolver_eligible(package, &reference));
        assert_eq!(
            availability(&registry, &reference),
            "未启用，可配置顺序；测试前需启用"
        );
        registry
            .set_enabled("fixture.workflow-resolver", true, &[])
            .expect("enable builtin");
        assert_eq!(availability(&registry, &reference), "可用");
    }
}
