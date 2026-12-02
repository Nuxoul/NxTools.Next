//! A catalog cell exposes the extension's purpose and one route into its details.
use super::*;
use gpui_kit::component::{
    ActiveTheme as _, StyledExt as _, label::Label, list::ListItem, tag::Tag,
};
use gpui_kit::{MouseButton, SharedString};
use nxtools_extensions::{DeclarativeAction, InstalledPackage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AttentionReason {
    Settings,
    Trust,
    Paused,
}

impl AttentionReason {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Settings => "待完成设置",
            Self::Trust => "待确认信任",
            Self::Paused => "自动触发已暂停",
        }
    }
}

impl ExtensionManagerView {
    pub(super) fn attention_reason(
        &self,
        package: &InstalledPackage,
        cx: &App,
    ) -> Option<AttentionReason> {
        if package.manifest.runtime.is_some() && !extensions_settings::current_trust(package) {
            Some(AttentionReason::Trust)
        } else if package.enabled && usage::has_unfilled_settings(package) {
            Some(AttentionReason::Settings)
        } else if package.enabled
            && package.manifest.handlers.iter().any(|handler| {
                usage::is_event(handler)
                    && self
                        .application
                        .read(cx)
                        .event_paused(&package.manifest.id, &handler.id)
            })
        {
            Some(AttentionReason::Paused)
        } else {
            None
        }
    }

    pub(super) fn catalog_cell(
        &self,
        package: &InstalledPackage,
        compact: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = package.manifest.id.clone();
        let configure = !package.manifest.settings.is_empty()
            && package
                .manifest
                .handlers
                .iter()
                .all(|handler| handler.feature == "downloads" && handler.entry == "resolve");
        let is_workflow = package.manifest.runtime.is_none()
            && package
                .manifest
                .handlers
                .iter()
                .any(|handler| matches!(handler.action, DeclarativeAction::Workflow { .. }));
        let runnable_tool_handler = (is_workflow && package.enabled)
            .then(|| {
                package.manifest.handlers.iter().find(|handler| {
                    handler.feature == "tools"
                        && matches!(handler.action, DeclarativeAction::Workflow { .. })
                })
            })
            .flatten()
            .map(|handler| handler.id.clone());
        let action = if configure { "设置" } else { "查看使用" };
        let reason = self.attention_reason(package, cx);
        let status = reason
            .map(AttentionReason::label)
            .unwrap_or(if package.enabled {
                "已启用"
            } else {
                "已停用"
            });
        let tag = if reason == Some(AttentionReason::Paused) {
            Tag::danger()
        } else if reason.is_some() {
            Tag::warning()
        } else if package.enabled {
            Tag::success()
        } else {
            Tag::secondary()
        };
        let locations = usage::locations(package);
        let icon = match locations.as_slice() {
            ["剪贴板"] => MaterialIcon::ContentPaste,
            ["下载"] => MaterialIcon::Download,
            ["速启"] => MaterialIcon::Search,
            _ => MaterialIcon::DataObject,
        };
        let location = if locations.len() > 2 {
            format!(
                "{}，另 {} 处",
                locations[..2].join("、"),
                locations.len() - 2
            )
        } else {
            locations.join("、")
        };
        let busy = self.application.read(cx).busy;
        let quick_edit_view = cx.entity().downgrade();
        let quick_edit_id = id.clone();
        let quick_run_app = self.application.downgrade();
        let quick_run_id = id.clone();
        let primary_color = cx.theme().primary;
        let border_color = cx.theme().border;
        let mut footer_actions = div().flex().items_center().flex_shrink_0().gap_2();
        if let Some(handler_id) = runnable_tool_handler {
            footer_actions = footer_actions.child(
                div()
                    .id(SharedString::from(format!("extension-quick-run-{id}")))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("extension-quick-run-{id}")
                    })
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(primary_color.opacity(0.45))
                    .bg(primary_color.opacity(0.10))
                    .text_xs()
                    .font_semibold()
                    .text_color(primary_color)
                    .cursor_pointer()
                    .hover(move |style| style.bg(primary_color.opacity(0.18)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        if busy {
                            return;
                        }
                        if let Some(application) = quick_run_app.upgrade() {
                            workspace::workflow_manual_input(
                                application,
                                quick_run_id.clone(),
                                handler_id.clone(),
                                window,
                                cx,
                            );
                        }
                    })
                    .child("运行"),
            );
        }
        if is_workflow {
            footer_actions = footer_actions.child(
                div()
                    .id(SharedString::from(format!("extension-quick-edit-{id}")))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("extension-quick-edit-{id}")
                    })
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(border_color)
                    .text_xs()
                    .font_semibold()
                    .text_color(primary_color)
                    .cursor_pointer()
                    .hover(move |style| style.bg(primary_color.opacity(0.12)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        if busy {
                            return;
                        }
                        let view = quick_edit_view.clone();
                        let id = quick_edit_id.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.open_workflow(Some(id), window, cx);
                            });
                        });
                    })
                    .child("编辑流程"),
            );
        }
        footer_actions = footer_actions.child(
            div()
                .debug_selector(move || format!("extension-catalog-action:{action}"))
                .flex_shrink_0()
                .text_sm()
                .text_color(primary_color)
                .child(Label::new(format!("{action} →"))),
        );
        let content = ListItem::new(format!("extension-package-{id}"))
            .w_full()
            .min_w_0()
            .p_0()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                Icon::new(icon)
                                    .size(px(20.0))
                                    .text_color(cx.theme().primary),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_clamp(1)
                                    .font_semibold()
                                    .child(Label::new(package.manifest.name.clone())),
                            )
                            .child(tag.small().child(status)),
                    )
                    .child(
                        div()
                            .debug_selector(|| {
                                format!(
                                    "extension-overview-purpose-{id}:{}",
                                    usage::purpose(package)
                                )
                            })
                            .text_sm()
                            .whitespace_normal()
                            .line_clamp(2)
                            .text_color(cx.theme().muted_foreground)
                            .child(usage::purpose(package).to_owned()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .pt_1()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .debug_selector(|| {
                                        format!("extension-locations-{id}:{location}")
                                    })
                                    .min_w_0()
                                    .text_xs()
                                    .line_clamp(1)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(location),
                            )
                            .child(footer_actions),
                    ),
            );
        let selector = format!("extension-manage-{id}");
        let view = cx.entity().downgrade();
        Button::new(selector.clone())
            .debug_selector(move || selector.clone())
            .outline()
            .disabled(self.application.read(cx).busy)
            .w_full()
            .min_w_0()
            .h_auto()
            .min_h(px(if compact { 100.0 } else { 114.0 }))
            .px_3()
            .py_2()
            .accessibility_label(format!("{}，{}，{}", package.manifest.name, status, action))
            .child(content)
            .on_click(move |_, window, cx| {
                let view = view.clone();
                let id = id.clone();
                window.defer(cx, move |window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        if configure {
                            view.open_settings(id, window, cx);
                        } else {
                            view.open_package(id);
                            view.reconcile_detail_sheet(window, cx);
                        }
                        cx.notify();
                    });
                });
            })
            .into_any_element()
    }
}
