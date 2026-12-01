//! A catalog cell exposes the extension's purpose and one route into its details.
use super::*;
use gpui_kit::component::{
    ActiveTheme as _, StyledExt as _, label::Label, list::ListItem, tag::Tag,
};
use nxtools_extensions::InstalledPackage;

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
                            .child(
                                div()
                                    .debug_selector(move || {
                                        format!("extension-catalog-action:{action}")
                                    })
                                    .flex_shrink_0()
                                    .text_sm()
                                    .text_color(cx.theme().primary)
                                    .child(Label::new(format!("{action} →"))),
                            ),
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
