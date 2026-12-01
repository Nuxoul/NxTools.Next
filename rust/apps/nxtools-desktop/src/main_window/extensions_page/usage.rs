//! Read-only usage projections; actions retain their original application owners.
use super::*;
use nxtools_extensions::{Handler, InstalledPackage};

pub(super) fn purpose(package: &InstalledPackage) -> &str {
    package.manifest.description.trim()
}

pub(super) fn has_unfilled_settings(package: &InstalledPackage) -> bool {
    use nxtools_extensions::SettingType;
    package.manifest.runtime.is_some()
        && package.manifest.settings.iter().any(|setting| {
            if !setting
                .validation
                .as_ref()
                .is_some_and(|rules| rules.required)
            {
                return false;
            }
            let default = match &setting.field {
                SettingType::Text { default }
                | SettingType::File { default }
                | SettingType::Folder { default } => default,
                _ => return false,
            };
            package
                .settings
                .get(&setting.key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or(default)
                .trim()
                .is_empty()
        })
}

pub(super) fn readiness(package: &InstalledPackage) -> &'static str {
    if package.manifest.runtime.is_some() && !extensions_settings::current_trust(package) {
        "使用前需要确认信任"
    } else if package.enabled && has_unfilled_settings(package) {
        "请完成必填设置"
    } else if package.enabled {
        "已启用"
    } else {
        "已停用"
    }
}

pub(super) fn locations(package: &InstalledPackage) -> Vec<&'static str> {
    workspace::LOCATIONS
        .iter()
        .skip(1)
        .filter_map(|(label, feature)| {
            package
                .manifest
                .handlers
                .iter()
                .any(|handler| handler.feature == *feature)
                .then_some(*label)
        })
        .collect()
}

pub(super) fn is_event(handler: &Handler) -> bool {
    matches!(
        (handler.feature.as_str(), handler.entry.as_str()),
        ("downloads", "created" | "completed" | "failed") | ("clipboard", "committed")
    )
}

pub(super) fn entry_label(handler: &Handler) -> &'static str {
    match (handler.feature.as_str(), handler.entry.as_str()) {
        ("quick_launch", "command") => "关键词命令",
        ("quick_launch", "provider") => "搜索结果",
        ("clipboard", "action") | ("downloads", "action") => "手动动作",
        ("clipboard", "committed") => "新增记录后运行",
        ("downloads", "resolve") => "链接解析",
        ("downloads", "created") => "下载创建后运行",
        ("downloads", "completed") => "下载完成后运行",
        ("downloads", "failed") => "下载失败后运行",
        ("tools", "action") => "工具动作",
        _ => "扩展入口",
    }
}

pub(super) fn handler_heading(handler: &Handler) -> String {
    handler.title.clone()
}

pub(super) fn trigger(package: &InstalledPackage, handler: &Handler) -> String {
    match (handler.feature.as_str(), handler.entry.as_str()) {
        ("clipboard", "action") => "在剪贴板历史中选中条目，右键选择「扩展处理」。".into(),
        ("downloads", "action") => "选中下载任务，右键选择「扩展动作」。".into(),
        ("quick_launch", "command") => {
            let keywords = package.keywords(handler);
            if keywords.is_empty() {
                "设置关键词后，在速启中输入关键词使用。".into()
            } else {
                format!("在速启中输入 {}，可在空格后附查询。", keywords.join("、"))
            }
        }
        ("quick_launch", "provider") => {
            "在速启中搜索时提供结果，可在「触发方式」中选择参与。".into()
        }
        ("downloads", "resolve") if handler.url_matches.is_empty() => {
            "在「下载链接处理顺序」中指定后，添加下载链接时使用。".into()
        }
        ("downloads", "resolve") => "添加匹配的下载链接时自动处理。".into(),
        ("tools", "action") => "选择下方动作运行。".into(),
        ("downloads", "created") => "下载任务创建后运行。".into(),
        ("downloads", "completed") => "下载完成后运行。".into(),
        ("downloads", "failed") => "下载失败后运行。".into(),
        ("clipboard", "committed") => "剪贴板新增记录后运行。".into(),
        _ => "在「来源」查看此入口。".into(),
    }
}

fn input_summary(handler: &Handler) -> Option<String> {
    use nxtools_extensions::InputKind;
    let accepts = handler.accepts.as_ref()?;
    let kinds = accepts
        .kinds
        .iter()
        .map(|kind| match kind {
            InputKind::Text => "文本",
            InputKind::Files => "文件",
            InputKind::Image => "图片",
            InputKind::Download => "下载任务",
        })
        .collect::<Vec<_>>()
        .join("、");
    let kinds = if kinds.is_empty() {
        "条目"
    } else {
        kinds.as_str()
    };
    let mut summary = if accepts.min_items == 1 && accepts.max_items == 1 {
        format!("支持单条{kinds}")
    } else if accepts.min_items == accepts.max_items {
        format!("支持{kinds}，每次 {} 项", accepts.max_items)
    } else {
        format!(
            "支持{kinds}，每次 {}～{} 项",
            accepts.min_items, accepts.max_items
        )
    };
    if let Some(bytes) = accepts.max_bytes {
        if bytes.is_multiple_of(1024) {
            summary.push_str(&format!("，最大 {} KiB", bytes / 1024));
        } else {
            summary.push_str(&format!("，最大 {bytes} 字节"));
        }
    }
    Some(summary)
}

pub(super) fn copy(selector: impl Into<String>, text: impl Into<String>) -> AnyElement {
    let text = text.into();
    div()
        .debug_selector(|| format!("{}:{text}", selector.into()))
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .whitespace_normal()
        .text_sm()
        .child(text)
        .into_any_element()
}

impl ExtensionManagerView {
    pub(super) fn package_usage(
        &self,
        package: &InstalledPackage,
        cx: &Context<Self>,
    ) -> SettingGroup {
        let mut items = Vec::new();
        let description = purpose(package).to_owned();
        if !description.is_empty() {
            let view = cx.entity().downgrade();
            items.push(
                SettingItem::render(move |_, _, _| {
                    let long = description.chars().count() > 40 || description.lines().count() > 1;
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .debug_selector(|| {
                                    format!("extension-detail-purpose:{description}")
                                })
                                .text_sm()
                                .line_clamp(3)
                                .child(description.clone()),
                        )
                        .when(long, |content| {
                            content.child(
                                extensions_settings::view_button(
                                    "extension-description-open",
                                    "查看完整说明",
                                    false,
                                    view.clone(),
                                    |view, _, _| view.detail_initial_page = 4,
                                )
                                .small()
                                .ghost(),
                            )
                        })
                })
                .keywords([package.manifest.description.clone()]),
            );
        }
        let mut groups: Vec<Vec<Handler>> = Vec::new();
        for handler in package
            .manifest
            .handlers
            .iter()
            .filter(|handler| !matches!(handler.feature.as_str(), "quick_launch" | "tools"))
        {
            if let Some(group) = groups.iter_mut().find(|group| {
                let first = &group[0];
                first.feature == handler.feature
                    && first.entry == handler.entry
                    && (handler.feature != "downloads"
                        || handler.entry != "resolve"
                        || first.url_matches.is_empty() == handler.url_matches.is_empty())
            }) {
                group.push(handler.clone());
            } else {
                groups.push(vec![handler.clone()]);
            }
        }
        for handlers in groups {
            let first = &handlers[0];
            let instruction = trigger(package, first);
            let selector = format!("extension-detail-trigger-{}", first.id);
            let event = is_event(first);
            let resolver = first.feature == "downloads" && first.entry == "resolve";
            let chain = resolver && first.url_matches.is_empty();
            let shared_input = handlers
                .iter()
                .all(|handler| handler.accepts == first.accepts);
            let constraint = shared_input.then(|| input_summary(first)).flatten();
            let view = cx.entity().downgrade();
            let busy = self.application.read(cx).busy;
            items.push(SettingItem::render(move |_, _, _| {
                let mut content = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(copy(selector.clone(), instruction.clone()));
                if !resolver || handlers.len() > 1 {
                    for handler in &handlers {
                        content = content.child(div().text_sm().child(handler.title.clone()));
                        if !shared_input && let Some(summary) = input_summary(handler) {
                            content = content
                                .child(copy(format!("extension-input-{}", handler.id), summary));
                        }
                    }
                }
                if let Some(summary) = &constraint {
                    content = content.child(copy("extension-shared-input", summary.clone()));
                }
                if event {
                    content = content.child(extensions_settings::view_button(
                        "extension-triggers-open",
                        "设置触发方式",
                        busy,
                        view.clone(),
                        |view, _, _| view.detail_initial_page = 3,
                    ));
                }
                if chain {
                    content = content.child(extensions_settings::view_button(
                        "extension-resolver-chain-open",
                        "设置下载链接处理顺序",
                        busy,
                        view.clone(),
                        |view, window, cx| view.open_chain(window, cx),
                    ));
                }
                content
            }));
        }
        SettingGroup::new()
            .variant(gpui_kit::component::group_box::GroupBoxVariant::Normal)
            .items(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package() -> InstalledPackage {
        serde_json::from_value(serde_json::json!({
            "manifest":{"schema_version":1,"id":"usage.fixture","name":"Demo","version":"1",
                "handlers":[{"id":"action","title":"整理文本","feature":"clipboard","entry":"action",
                    "action":{"type":"script","entry_file":"fixture.py"}}]},
            "content_hash":"fixture","source":"owned fixture"
        })).expect("read-only fixture")
    }

    #[test]
    fn extension_usage_copy_uses_actual_entries_and_independent_intents() {
        let mut package = package();
        assert!(purpose(&package).is_empty());
        let mut handler = package.manifest.handlers[0].clone();
        assert_eq!(
            trigger(&package, &handler),
            "在剪贴板历史中选中条目，右键选择「扩展处理」。"
        );
        assert!(input_summary(&handler).is_none());
        handler.feature = "downloads".into();
        handler.entry = "completed".into();
        assert!(is_event(&handler));
        assert_eq!(trigger(&package, &handler), "下载完成后运行。");
        handler.feature = "quick_launch".into();
        handler.entry = "command".into();
        package
            .aliases
            .insert(handler.id.clone(), vec!["clean".into()]);
        assert!(trigger(&package, &handler).contains("clean"));
        assert!(!is_event(&handler));
        package.manifest.runtime = Some(nxtools_extensions::ScriptRuntime::once(
            nxtools_extensions::ScriptProgram::Python,
        ));
        assert_eq!(readiness(&package), "使用前需要确认信任");
    }

    #[test]
    fn extension_usage_resolver_keeps_matching_rules_out_of_instructions() {
        let package = package();
        let mut handler = package.manifest.handlers[0].clone();
        handler.feature = "downloads".into();
        handler.entry = "resolve".into();
        assert!(trigger(&package, &handler).contains("下载链接处理顺序"));
        handler.url_matches = vec![nxtools_extensions::UrlMatch {
            host: "example.test".into(),
            include_subdomains: true,
            path: "/watch/*".into(),
            priority: 0,
        }];
        assert_eq!(
            trigger(&package, &handler),
            "添加匹配的下载链接时自动处理。"
        );
        assert!(!trigger(&package, &handler).contains("example.test"));
    }
}
