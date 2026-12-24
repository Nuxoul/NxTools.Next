mod capacity;
mod group2;
mod group3;
pub(super) use capacity::CapacityEditor;
pub(super) use group2::ClipboardGroup2Editor;

use super::*;
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage, Settings};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use tracing::error;

pub(crate) fn custom_command_selection_after_removal(
    remaining_item_count: usize,
    removed_index: usize,
) -> Option<usize> {
    (remaining_item_count > 0).then(|| removed_index.min(remaining_item_count - 1))
}

#[derive(Clone, Copy)]
pub(crate) struct PendingCustomCommandProgramPicker {
    pub(crate) correlation_id: uuid::Uuid,
    pub(crate) command_index: usize,
    pub(crate) draft_generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HotkeyRecordingTarget {
    Clipboard,
    QuickLaunch,
}
#[derive(Debug, Clone, Copy)]
pub(crate) enum ClipboardCaptureLimitKind {
    TextBytes,
    ImageBytes,
    ImagePixels,
}

fn update_clipboard_capture_limit(
    application: &mut crate::clipboard::ClipboardApplication,
    kind: ClipboardCaptureLimitKind,
    value: u64,
) {
    let settings = application.clipboard_settings();
    let (text, image, pixels) = match kind {
        ClipboardCaptureLimitKind::TextBytes => {
            (value, settings.max_image_bytes, settings.max_image_pixels)
        }
        ClipboardCaptureLimitKind::ImageBytes => {
            (settings.max_text_bytes, value, settings.max_image_pixels)
        }
        ClipboardCaptureLimitKind::ImagePixels => {
            (settings.max_text_bytes, settings.max_image_bytes, value)
        }
    };
    application.set_clipboard_capture_limits(text, image, pixels);
}
#[derive(Default, Clone)]
pub(crate) struct ClipboardOverview {
    pub(crate) total: usize,
    pub(crate) text: usize,
    pub(crate) images: usize,
    pub(crate) files: usize,
    pub(crate) has_snapshot: bool,
    pub(crate) loading: bool,
    pub(crate) error: bool,
}

impl ClipboardOverview {
    fn metadata(&self) -> String {
        if !self.has_snapshot {
            return if self.error {
                "历史统计暂不可用"
            } else if self.loading {
                "正在加载历史统计…"
            } else {
                "历史统计尚未加载"
            }
            .to_owned();
        }
        let summary = format!(
            "共 {} 条 · 文本 {} · 图片 {} · 文件 {}",
            self.total, self.text, self.images, self.files
        );
        if self.error {
            format!("{summary} · 刷新失败")
        } else {
            summary
        }
    }
}

impl MainWindow {
    pub(crate) fn clipboard_overview(&self) -> ClipboardOverview {
        self.clipboard_overview.clone()
    }

    pub(crate) fn request_clipboard_overview(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "profiling-tracy")]
        let _span = tracing::info_span!(
            "gpui.clipboard.request_overview",
            window_visible = self.window_visible,
            active_module = ?self.shell.active_module()
        )
        .entered();
        if self.clipboard_overview_loading {
            self.clipboard_overview_dirty = true;
            return;
        }
        let Some(worker) = self
            .clipboard
            .upgrade()
            .map(|application| application.read(cx).clipboard_worker_handle())
        else {
            self.clipboard_overview_dirty = false;
            self.clipboard_overview.loading = false;
            self.clipboard_overview.error = true;
            cx.notify();
            return;
        };
        self.clipboard_overview_loading = true;
        self.clipboard_overview_dirty = false;
        self.clipboard_overview_generation =
            self.clipboard_overview_generation.wrapping_add(1).max(1);
        let generation = self.clipboard_overview_generation;
        self.clipboard_overview.loading = true;
        let main_window = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = worker.counts_async().await;
            let _ = main_window.update(cx, |main_window, cx| {
                if main_window.clipboard_overview_generation != generation {
                    return;
                }
                main_window.clipboard_overview_loading = false;
                match result {
                    Ok(counts) => {
                        main_window.clipboard_overview = ClipboardOverview {
                            total: counts.total,
                            text: counts.text,
                            images: counts.images,
                            files: counts.files,
                            has_snapshot: true,
                            loading: false,
                            error: false,
                        };
                    }
                    Err(error) => {
                        error!(%error, "failed to load clipboard counts");
                        main_window.clipboard_overview.loading = false;
                        main_window.clipboard_overview.error = true;
                    }
                }
                // Rendering the page requests again while the overview is still dirty.
                if main_window.presents(MainModule::Clipboard) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn clipboard_settings(&self, cx: &App) -> ClipboardSettings {
        self.clipboard
            .upgrade()
            .map(|application| application.read(cx).clipboard_settings())
            .unwrap_or_default()
    }

    pub(crate) fn select_custom_command_draft(
        &mut self,
        index: usize,
        command: CustomCommandSettings,
        source_window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.selected_custom_command = Some(index);
        self.custom_command_draft_generation = self.custom_command_draft_generation.wrapping_add(1);
        self.pending_custom_command_program_picker = None;
        self.custom_command_run_as_admin = command.run_as_admin;
        self.custom_command_run_silently = command.run_silently;
        let fields = [
            (&self.custom_command_keyword, command.keyword),
            (&self.custom_command_title, command.title),
            (&self.custom_command_program, command.program),
            (&self.custom_command_arguments, command.argument_template),
            (
                &self.custom_command_working_directory,
                command.working_directory,
            ),
        ]
        .map(|(input, value)| (input.clone(), value));
        cx.defer(move |cx| {
            let _ = source_window.update(cx, |_, window, cx| {
                for (input, value) in fields {
                    input.update(cx, |state, cx| state.set_value(value, window, cx));
                }
            });
        });
        cx.notify();
    }

    pub(crate) fn save_selected_custom_command(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_custom_command else {
            return;
        };
        let enabled = self
            .quick_launch
            .upgrade()
            .and_then(|application| {
                application
                    .read(cx)
                    .settings()
                    .custom_commands
                    .get(index)
                    .map(|command| command.enabled)
            })
            .unwrap_or(false);
        let command = CustomCommandSettings {
            enabled,
            keyword: self.custom_command_keyword.read(cx).value().to_string(),
            title: self.custom_command_title.read(cx).value().to_string(),
            program: self.custom_command_program.read(cx).value().to_string(),
            argument_template: self.custom_command_arguments.read(cx).value().to_string(),
            working_directory: self
                .custom_command_working_directory
                .read(cx)
                .value()
                .to_string(),
            run_as_admin: self.custom_command_run_as_admin,
            run_silently: self.custom_command_run_silently,
        };
        let quick_launch = self.quick_launch.clone();
        cx.defer(move |cx| {
            let _ = quick_launch.update(cx, |application, cx| {
                application.update_custom_command(index, command, cx);
            });
        });
        cx.notify();
    }
}

impl MainWindow {
    pub(crate) fn render_modifier_action_selector(
        &self,
        modifier: ClipboardClickModifier,
        current: ClipboardClickAction,
    ) -> AnyElement {
        let clipboard = self.clipboard.clone();
        Button::new(match modifier {
            ClipboardClickModifier::Control => "clipboard-modifier-control",
            ClipboardClickModifier::Alt => "clipboard-modifier-alt",
            ClipboardClickModifier::Shift => "clipboard-modifier-shift",
        })
        .debug_selector(move || match modifier {
            ClipboardClickModifier::Control => "clipboard-modifier-control".into(),
            ClipboardClickModifier::Alt => "clipboard-modifier-alt".into(),
            ClipboardClickModifier::Shift => "clipboard-modifier-shift".into(),
        })
        .outline()
        .label(click_action_label(current))
        .dropdown_caret(true)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _window, _cx| {
            ClipboardClickAction::ALL.into_iter().fold(
                menu.min_w(px(154.0)).max_w(px(154.0)),
                |menu, action| {
                    let clipboard = clipboard.clone();
                    let label = click_action_label(action);
                    menu.item(
                        PopupMenuItem::new(label)
                            .checked(action == current)
                            .on_click(move |_event, _window, cx| {
                                let clipboard = clipboard.clone();
                                cx.defer(move |cx| {
                                    let _ = clipboard.update(cx, |application, _| {
                                        application.set_clipboard_modifier_action(modifier, action);
                                    });
                                });
                            }),
                    )
                },
            )
        })
        .into_any_element()
    }

    pub(crate) fn render_retention_stepper(
        &mut self,
        id: &'static str,
        value: usize,
        step: usize,
        edits_days: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = if edits_days {
            "自动清理天数"
        } else {
            "最大普通记录"
        };
        let display = if edits_days {
            format!("{value} 天")
        } else {
            format!("{value} 条")
        };
        div()
            .id(id)
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new(gpui_kit::SharedString::from(format!("{id}-minus")))
                    .small()
                    .outline()
                    .icon(gpui_kit::component::IconName::Minus)
                    .accessibility_label(format!("减少{label}"))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        cx.stop_propagation();
                        let clipboard = this.clipboard.clone();
                        cx.defer(move |cx| {
                            let _ = clipboard.update(cx, |application, _| {
                                let settings = application.clipboard_settings();
                                if edits_days {
                                    application.set_clipboard_retention(
                                        settings.max_items,
                                        settings.retention_days.saturating_sub(step as u32),
                                    );
                                } else {
                                    application.set_clipboard_retention(
                                        settings.max_items.saturating_sub(step),
                                        settings.retention_days,
                                    );
                                }
                            });
                        });
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .min_w(px(76.0))
                    .text_sm()
                    .font_family(UI_MONO_FONT_FAMILY)
                    .text_center()
                    .child(display),
            )
            .child(
                Button::new(gpui_kit::SharedString::from(format!("{id}-plus")))
                    .small()
                    .outline()
                    .icon(MaterialIcon::Add)
                    .accessibility_label(format!("增加{label}"))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        cx.stop_propagation();
                        let clipboard = this.clipboard.clone();
                        cx.defer(move |cx| {
                            let _ = clipboard.update(cx, |application, _| {
                                let settings = application.clipboard_settings();
                                if edits_days {
                                    application.set_clipboard_retention(
                                        settings.max_items,
                                        settings.retention_days.saturating_add(step as u32),
                                    );
                                } else {
                                    application.set_clipboard_retention(
                                        settings.max_items.saturating_add(step),
                                        settings.retention_days,
                                    );
                                }
                            });
                        });
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_capture_limit_stepper(
        &mut self,
        id: &'static str,
        value: u64,
        step: u64,
        kind: ClipboardCaptureLimitKind,
        display_value: String,
        suffix: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = match kind {
            ClipboardCaptureLimitKind::TextBytes => "文本大小上限",
            ClipboardCaptureLimitKind::ImageBytes => "图片文件上限",
            ClipboardCaptureLimitKind::ImagePixels => "图片像素上限",
        };
        let clipboard = self.clipboard.clone();
        let value_label = format!("{display_value} {suffix}");
        let minus_clipboard = clipboard.clone();
        let plus_clipboard = clipboard;
        div()
            .id(id)
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new(gpui_kit::SharedString::from(format!("{id}-minus")))
                    .small()
                    .outline()
                    .icon(gpui_kit::component::IconName::Minus)
                    .accessibility_label(format!("减少{label}"))
                    .on_click(cx.listener(move |_, _event, _window, cx| {
                        cx.stop_propagation();
                        let clipboard = minus_clipboard.clone();
                        cx.defer(move |cx| {
                            let _ = clipboard.update(cx, |application, _| {
                                update_clipboard_capture_limit(
                                    application,
                                    kind,
                                    value.saturating_sub(step),
                                );
                            });
                        });
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .min_w(px(86.0))
                    .text_sm()
                    .font_family(UI_MONO_FONT_FAMILY)
                    .text_center()
                    .child(value_label),
            )
            .child(
                Button::new(gpui_kit::SharedString::from(format!("{id}-plus")))
                    .small()
                    .outline()
                    .icon(MaterialIcon::Add)
                    .accessibility_label(format!("增加{label}"))
                    .on_click(cx.listener(move |_, _event, _window, cx| {
                        cx.stop_propagation();
                        let clipboard = plus_clipboard.clone();
                        cx.defer(move |cx| {
                            let _ = clipboard.update(cx, |application, _| {
                                update_clipboard_capture_limit(
                                    application,
                                    kind,
                                    value.saturating_add(step),
                                );
                            });
                        });
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    pub(crate) fn defer_hotkey_recording(
        &self,
        target: HotkeyRecordingTarget,
        recording: bool,
        cx: &mut Context<Self>,
    ) {
        let clipboard = self.clipboard.clone();
        let quick_launch = self.quick_launch.clone();
        cx.defer(move |cx| match target {
            HotkeyRecordingTarget::Clipboard => {
                let _ = clipboard.update(cx, |application, _| {
                    application.set_clipboard_hotkey_recording(recording);
                });
            }
            HotkeyRecordingTarget::QuickLaunch => {
                let _ = quick_launch.update(cx, |application, _| {
                    application.set_hotkey_recording(recording);
                });
            }
        });
    }

    pub(crate) fn defer_recorded_hotkey(
        &self,
        target: HotkeyRecordingTarget,
        hotkey: ClipboardHotKey,
        cx: &mut Context<Self>,
    ) {
        let clipboard = self.clipboard.clone();
        let quick_launch = self.quick_launch.clone();
        cx.defer(move |cx| match target {
            HotkeyRecordingTarget::Clipboard => {
                let _ = clipboard.update(cx, |application, _| {
                    application.set_clipboard_hotkey(hotkey);
                });
            }
            HotkeyRecordingTarget::QuickLaunch => {
                let _ = quick_launch.update(cx, |application, _| {
                    application.set_hotkey(hotkey);
                });
            }
        });
    }

    pub(crate) fn defer_all_hotkey_recording(&self, recording: bool, cx: &mut Context<Self>) {
        let clipboard = self.clipboard.clone();
        let quick_launch = self.quick_launch.clone();
        cx.defer(move |cx| {
            let _ = clipboard.update(cx, |application, _| {
                application.set_clipboard_hotkey_recording(recording);
            });
            let _ = quick_launch.update(cx, |application, _| {
                application.set_hotkey_recording(recording);
            });
        });
    }

    pub(crate) fn handle_hotkey_recording(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(target) = self.recording_hotkey else {
            return;
        };
        if event.keystroke.key.eq_ignore_ascii_case("escape") {
            self.recording_hotkey = None;
            self.defer_all_hotkey_recording(false, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let clipboard_ready = self
            .clipboard
            .upgrade()
            .is_none_or(|application| application.read(cx).clipboard_hotkey_recording_ready());
        let quick_launch_ready = self
            .quick_launch
            .upgrade()
            .is_none_or(|application| application.read(cx).hotkey_recording_ready());
        let recording_ready = clipboard_ready && quick_launch_ready;
        if !recording_ready {
            cx.stop_propagation();
            return;
        }
        let Some(hotkey) = hotkey_from_key_down(event) else {
            return;
        };
        self.defer_recorded_hotkey(target, hotkey, cx);
        let other = match target {
            HotkeyRecordingTarget::Clipboard => HotkeyRecordingTarget::QuickLaunch,
            HotkeyRecordingTarget::QuickLaunch => HotkeyRecordingTarget::Clipboard,
        };
        self.defer_hotkey_recording(other, false, cx);
        self.recording_hotkey = None;
        cx.stop_propagation();
        cx.notify();
    }
}

impl MainWindow {
    pub(crate) fn render_clipboard(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let metadata = self.clipboard_overview().metadata();
        let settings = self.clipboard_settings(cx);
        let owner = cx.entity().downgrade();
        let item =
            |slot: usize, title: &'static str, help: &'static str, visible: bool, wide: bool| {
                let owner = owner.clone();
                let render = move |_: &gpui_kit::component::setting::RenderOptions,
                                   window: &mut Window,
                                   cx: &mut App| {
                    let control = owner
                        .update(cx, |main, cx| {
                            main.render_clipboard_control(slot, window, cx)
                        })
                        .unwrap_or_else(|_| div().into_any_element());
                    div()
                        .debug_selector(move || format!("clipboard-setting-{slot}"))
                        .w_full()
                        .min_w_0()
                        .when(!wide, |row| row.flex().items_center().justify_end())
                        .child(control)
                };
                if wide {
                    SettingItem::render(render).keywords([title, help])
                } else {
                    SettingItem::render(move |options, window, cx| {
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(crate::ui::components::settings::aligned_setting_row(
                                format!("clipboard-row-{slot}"),
                                title,
                                if visible { "" } else { help },
                                format!("clipboard-setting-{slot}-help"),
                                crate::ui::metrics::ordinary_rem(300.0),
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .child(render(options, window, cx))
                                    .into_any_element(),
                            ))
                            .when(visible, |row| {
                                row.child(
                                    div().text_sm().text_color(theme.text_secondary).child(help),
                                )
                            })
                    })
                    .keywords([title, help])
                }
            };
        let height_owner = self.clipboard.clone();
        let height_reader = self.clipboard.clone();
        let height_setting = SettingItem::new(
            "文本卡最大高度",
            gpui_kit::component::setting::SettingField::number_input(
                gpui_kit::component::setting::NumberFieldOptions {
                    min: f64::from(nxtools_core::CLIPBOARD_TEXT_CARD_MIN_HEIGHT),
                    max: f64::from(nxtools_core::CLIPBOARD_TEXT_CARD_MAX_HEIGHT),
                    step: 1.0,
                },
                move |cx| {
                    height_reader
                        .upgrade()
                        .map(|owner| {
                            f64::from(owner.read(cx).clipboard_settings().text_card_max_height)
                        })
                        .unwrap_or(f64::from(
                            nxtools_core::default_clipboard_text_card_max_height(),
                        ))
                },
                move |value, cx| {
                    if value.is_finite()
                        && value.fract() == 0.0
                        && (f64::from(nxtools_core::CLIPBOARD_TEXT_CARD_MIN_HEIGHT)
                            ..=f64::from(nxtools_core::CLIPBOARD_TEXT_CARD_MAX_HEIGHT))
                            .contains(&value)
                    {
                        let owner = height_owner.clone();
                        let height = value as u32;
                        cx.defer(move |cx| {
                            let _ = owner
                                .update(cx, |owner, cx| owner.set_text_card_max_height(height, cx));
                        });
                    }
                },
            ),
        );
        let image_owner = self.clipboard.clone();
        let image_mode = settings.image_view_mode;
        let image_choices = nxtools_core::ClipboardImageViewMode::ALL
            .into_iter()
            .map(|mode| {
                (
                    gpui_kit::SharedString::from(mode.label()),
                    gpui_kit::SharedString::from(mode.label()),
                )
            })
            .collect();
        let image_mode_summary = nxtools_core::ClipboardImageViewMode::ALL
            .into_iter()
            .map(|mode| format!("{}：{}", mode.label(), mode.description()))
            .collect::<Vec<_>>()
            .join("；");
        let image_setting = SettingItem::new(
            "视图模式",
            gpui_kit::component::setting::SettingField::scrollable_dropdown(
                image_choices,
                move |_| gpui_kit::SharedString::from(image_mode.label()),
                move |value: gpui_kit::SharedString, cx| {
                    if let Some(mode) = nxtools_core::ClipboardImageViewMode::ALL
                        .into_iter()
                        .find(|mode| mode.label() == value.as_ref())
                    {
                        let owner = image_owner.clone();
                        cx.defer(move |cx| {
                            let _ =
                                owner.update(cx, |owner, cx| owner.set_image_view_mode(mode, cx));
                        });
                    }
                },
            ),
        );
        let pages = [
            SettingPage::new("呼出与快捷操作")
                .icon(Icon::new(MaterialIcon::Settings))
                .resettable(false)
                .group(
                    SettingGroup::new().title("热键与点击动作").items([
                        item(0, "全局呼出热键", "热键 Windows 注册", false, true),
                        item(
                            1,
                            "Ctrl + 单击",
                            "按住 Ctrl 点击历史条目时执行",
                            false,
                            false,
                        ),
                        item(2, "Alt + 单击", "按住 Alt 点击历史条目时执行", false, false),
                        item(
                            3,
                            "Shift + 单击",
                            "按住 Shift 点击历史条目时执行",
                            false,
                            false,
                        ),
                    ]),
                ),
            SettingPage::new("保留与隐私")
                .icon(Icon::new(MaterialIcon::History))
                .resettable(false)
                .group(SettingGroup::new().title("历史保留").items([
                    item(
                        4,
                        "最大普通记录",
                        "100–100000；收藏和置顶不计入淘汰队列",
                        false,
                        false,
                    ),
                    item(
                        5,
                        "自动清理天数",
                        "1–3650 天；过期记录先进入回收状态，不立即物理删除",
                        false,
                        false,
                    ),
                    item(14, "历史容量上限", "存储空间 容量限制 预览", false, true),
                ]))
                .group(SettingGroup::new().title("捕获上限").items([
                    item(
                        6,
                        "文本大小上限",
                        "按 UTF-8 字节计算；超限文本跳过，不截断保存",
                        false,
                        false,
                    ),
                    item(
                        7,
                        "图片文件上限",
                        "输出文件大小；超限图片跳过并保留其他格式",
                        false,
                        false,
                    ),
                    item(
                        8,
                        "图片像素上限",
                        "宽 × 高；超限图片跳过并保留其他格式",
                        false,
                        false,
                    ),
                ]))
                .group(SettingGroup::new().title("隐私过滤").items([item(
                    9,
                    "应用黑名单",
                    "在全局设置中为每个应用分别禁用剪贴板或速启",
                    false,
                    false,
                )])),
            SettingPage::new("压缩包与存储")
                .icon(Icon::new(MaterialIcon::Folder))
                .resettable(false)
                .group(SettingGroup::new().title("导出与导入").items([item(
                    10,
                    "历史压缩包",
                    "便携 .nxtclip；图片与原生格式随包迁移",
                    false,
                    false,
                )]))
                .group(SettingGroup::new().title("数据库与存储").items([
                    item(11, "数据库维护", "在线备份；压缩前自动备份", false, false),
                    item(12, "存储位置", "迁移", false, true),
                ])),
            SettingPage::new("历史显示")
                .icon(Icon::new(MaterialIcon::TextFields))
                .resettable(false)
                .group(
                    SettingGroup::new()
                        .title("文本密度")
                        .item(height_setting)
                        .footer(|_, _| {
                            "整张文本卡片的最大高度为 120–320 DIP（默认 160）；短文本按内容自然收缩，不影响完整原文。"
                        }),
                ),
            SettingPage::new("图片预览")
                .icon(Icon::new(MaterialIcon::Image))
                .resettable(false)
                .group(
                    SettingGroup::new()
                        .title("大图浮窗")
                        .item(image_setting)
                        .footer(move |_, _| image_mode_summary.clone()),
                ),
            SettingPage::new("粘贴队列")
                .icon(Icon::new(MaterialIcon::ContentPaste))
                .resettable(false)
                .group(
                    SettingGroup::new()
                        .title("顶部胶囊与行为")
                        .items([
                            item(
                                15,
                                "显示顶部胶囊",
                                "有待粘贴条目时在屏幕顶边居中展示三态胶囊（极简进度 / 悬停预览 / 点击展开）",
                                false,
                                false,
                            ),
                            item(
                                16,
                                "倒序粘贴（LIFO）",
                                "优先粘贴最后入队的条目",
                                false,
                                false,
                            ),
                            item(
                                17,
                                "循环粘贴",
                                "粘贴到最后一项后自动回到起点继续循环",
                                false,
                                false,
                            ),
                            item(
                                18,
                                "完成后保留队列",
                                "全部粘贴完成后不自动清空，便于复查或重放",
                                false,
                                false,
                            ),
                            item(
                                19,
                                "主动收集与队列热键",
                                "启用 Ctrl+Shift+C 收集当前选区入队（不污染历史）、Ctrl+Shift+V 粘贴下一项、Ctrl+Shift+B 回退上一项",
                                false,
                                false,
                            ),
                        ]),
                ),
            SettingPage::new("进阶效率")
                .icon(Icon::new(MaterialIcon::Terminal))
                .resettable(false)
                .group(
                    SettingGroup::new().title("预览与粘贴适配").items([
                        item(
                            20,
                            "预览触发方式",
                            "支持悬停自动预览、指向/选中按空格开关预览，或彻底关闭浮窗",
                            false,
                            false,
                        ),
                        item(
                            21,
                            "粘贴按键模式",
                            "自动检测热键冲突并为 PuTTY / mintty / Xshell / SecureCRT / MobaXterm 等终端切换 Shift+Insert",
                            false,
                            false,
                        ),
                        item(
                            38,
                            "图片无法粘贴时自动转路径",
                            "终端与纯文本控件 0ms 直出路径；其余软件通过 Windows 延迟渲染探测，未消费图片时自动补贴本地路径（Shift+Enter / Alt+Q Shift+点击可随时强制贴路径）",
                            false,
                            false,
                        ),
                        item(
                            22,
                            "序号粘贴生效范围",
                            "控制 Ctrl+1..9/0 按序号快速粘贴的生效时机",
                            false,
                            false,
                        ),
                    ]),
                )
                .group(
                    SettingGroup::new().title("进阶呼出方式").items([
                        item(
                            23,
                            "按住滚动便捷粘贴",
                            "按住 Alt+Q 呼出轻量浮窗，连按/方向键选条、Tab 切历史/收藏，松开修饰键即粘贴",
                            false,
                            false,
                        ),
                        item(
                            24,
                            "双击单侧修饰键呼出",
                            "支持左/右/任意 Ctrl、Shift、Alt 双击抬起呼出主窗",
                            false,
                            false,
                        ),
                        item(
                            25,
                            "鼠标中键长按呼出",
                            "按住鼠标中键（可配修饰键）超过阈值呼出剪贴板主窗",
                            false,
                            false,
                        ),
                    ]),
                ),
            SettingPage::new("清理与过滤")
                .icon(Icon::new(MaterialIcon::Delete))
                .resettable(false)
                .group(
                    SettingGroup::new()
                        .title("按应用独立过滤（禁监听 / 禁热键 / 禁失焦隐藏 / 贴图转路径）")
                        .items([item(
                            26,
                            "细粒度应用规则",
                            "按前台进程分别控制剪贴板监听、全局热键、主窗自动隐藏，或固定将图片粘贴为本地路径",
                            false,
                            true,
                        )]),
                )
                .group(
                    SettingGroup::new()
                        .title("自定义清理规则与失效文件清理")
                        .items([item(
                            27,
                            "清理规则与预览",
                            "先预览命中与受保护条数，再安全移入回收站；可固定进弹窗顶栏快捷菜单",
                            false,
                            true,
                        )]),
                ),
            SettingPage::new("文字识别")
                .icon(Icon::new(MaterialIcon::ManageSearch))
                .resettable(false)
                .group(
                    SettingGroup::new()
                        .title("离线 OCR 扩展包")
                        .item(item(
                            13,
                            "图片文字识别 (PP-OCRv5)",
                            "按需下载离线运行时与中英文模型；未安装时不显示右键入口",
                            false,
                            true,
                        ))
                        .footer(|_, _| {
                            "安装后可在剪贴板图片条目的右键菜单中使用「识别文字」手动提取文字并复制到剪贴板；不会在后台自动识别。"
                        }),
                ),
            SettingPage::new("界面与素材")
                .icon(Icon::new(MaterialIcon::Dashboard))
                .resettable(false)
                .group(
                    SettingGroup::new().title("卡片显示与视觉层次").items([
                        item(
                            28,
                            "卡片显示预设",
                            "在标准、纯净、紧凑与完整 4 套卡片显示方案之间快速切换",
                            false,
                            false,
                        ),
                        item(
                            29,
                            "信息行显示",
                            "控制卡片底部来源/时间/字数信息行的显隐；悬停模式支持 160ms 平滑展开动画",
                            false,
                            false,
                        ),
                        item(
                            30,
                            "右上角标识",
                            "控制卡片右上角来源应用图标与快捷键数字的显示时机",
                            false,
                            false,
                        ),
                        item(
                            31,
                            "内联操作胶囊",
                            "控制编辑 / 贴屏 / 纯文本 / 收藏 / 置顶 / 删除快捷胶囊的显示时机",
                            false,
                            false,
                        ),
                        item(
                            32,
                            "状态轻边线",
                            "使用轻量边线区分置顶条目与已粘贴条目，降低列表扫视成本",
                            false,
                            false,
                        ),
                    ]),
                )
                .group(
                    SettingGroup::new().title("布局、滚动与素材库").items([
                        item(
                            33,
                            "列表分栏模式",
                            "支持单栏、左右分栏（历史 | 收藏）与上下分栏，可拖动分隔线并双击归中",
                            false,
                            false,
                        ),
                        item(
                            34,
                            "热度滚动条",
                            "默认隐藏，滚轮滚动或移近右侧时展开 7 级频次热力轨，悬停/点击快速跳转常用区段",
                            false,
                            false,
                        ),
                        item(
                            35,
                            "平滑鼠标滚轮",
                            "对普通鼠标滚轮启用指数衰减平滑插值，并基于 TouchPhase 自动避让精确触控板手势",
                            false,
                            false,
                        ),
                        item(
                            36,
                            "素材标签页（Emoji / 符号 / 图库）",
                            "开启内嵌 Twemoji 表情、Unicode 符号分类与本地分组图库/表情包面板",
                            false,
                            false,
                        ),
                        item(
                            37,
                            "宽扁窗口自动横向卡片流",
                            "当剪贴板窗口拉伸为宽扁形贴边布局时自动切换为横向卡片流",
                            false,
                            false,
                        ),
                    ]),
                ),
        ];
        let clipboard = self.clipboard.clone();
        let status = clipboard.upgrade().map_or_else(
            || "剪贴板不可用".to_owned(),
            |application| {
                application
                    .read(cx)
                    .feature_configuration_status()
                    .to_owned()
            },
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                ModuleHeader::new(
                    "clipboard-module-header",
                    "clipboard-module-header-title",
                    "clipboard-module-header-metadata",
                    "剪贴板",
                    metadata,
                )
                .render(self.theme),
            )
            .child(
                div()
                    .debug_selector(|| "clipboard-feature-enable".into())
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(self.theme.border_subtle)
                    .child(
                        Switch::new("clipboard-enabled")
                            .label("启用剪贴板")
                            .checked(settings.enabled)
                            .on_change(move |requested, _, cx| {
                                let requested = *requested;
                                let application = clipboard.clone();
                                cx.defer(move |cx| {
                                    let _ = application.update(cx, |application, cx| {
                                        application.set_feature_enabled(requested, cx);
                                    });
                                });
                            }),
                    )
                    .child(
                        div()
                            .id("clipboard-feature-status")
                            .flex_1()
                            .min_w_0()
                            .h(px(22.0))
                            .debug_selector(|| "clipboard-feature-status".into())
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(if settings.enabled {
                                Tag::success().small().child("已启用")
                            } else {
                                Tag::secondary().small().child("已停用")
                            })
                            .when(
                                !status.is_empty()
                                    && status
                                        != if settings.enabled {
                                            "已启用"
                                        } else {
                                            "已停用"
                                        },
                                |row| {
                                    row.child(
                                        div()
                                            .text_xs()
                                            .text_color(self.theme.text_muted)
                                            .child(status),
                                    )
                                },
                            ),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "clipboard-settings-workspace".into())
                    .flex_1()
                    .min_h_0()
                    .child(
                        Settings::new("clipboard-official-settings")
                            .state(&self.clipboard_settings_state)
                            .sidebar_width(px(196.0))
                            .sidebar_size_range(px(180.0)..px(240.0))
                            .with_group_variant(GroupBoxVariant::Fill)
                            .pages(pages),
                    ),
            )
            .into_any_element()
    }
    fn render_clipboard_control(
        &mut self,
        slot: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = self.clipboard_settings(cx);
        let configuration_status = self
            .clipboard
            .upgrade()
            .map(|application| {
                application
                    .read(cx)
                    .clipboard_configuration_status()
                    .to_owned()
            })
            .unwrap_or_else(|| "不可用".into());
        let management_busy = self
            .clipboard
            .upgrade()
            .is_some_and(|application| application.read(cx).clipboard_management_busy());
        let storage_directory = self
            .clipboard
            .upgrade()
            .map(|application| application.read(cx).clipboard_storage_directory())
            .unwrap_or_else(|| "不可用".into());
        let hotkey_update_pending = self
            .clipboard
            .upgrade()
            .is_some_and(|application| application.read(cx).clipboard_hotkey_update_pending());
        let recording_ready = self
            .clipboard
            .upgrade()
            .is_some_and(|application| application.read(cx).clipboard_hotkey_recording_ready());
        let recording_active = self
            .clipboard
            .upgrade()
            .is_some_and(|application| application.read(cx).clipboard_hotkey_recording_active());
        let recording_clipboard = self.recording_hotkey == Some(HotkeyRecordingTarget::Clipboard);
        if recording_clipboard && !recording_active {
            self.recording_hotkey = None;
        }
        let hotkey_label = if hotkey_update_pending {
            "正在应用…".to_owned()
        } else if recording_clipboard {
            if recording_ready {
                "按下组合键…".to_owned()
            } else {
                "正在暂停…".to_owned()
            }
        } else {
            settings.hotkey.display.clone()
        };
        let (custom_hotkey, reset_ready) = self
            .clipboard
            .upgrade()
            .map(|app| {
                let app = app.read(cx);
                (
                    app.clipboard_hotkey_is_custom(),
                    app.can_reset_clipboard_hotkey(),
                )
            })
            .unwrap_or_default();
        let recorder = Button::new("record-clipboard-hotkey")
            .debug_selector(|| "record-clipboard-hotkey".into())
            .disabled(hotkey_update_pending)
            .outline()
            .font_family(UI_MONO_FONT_FAMILY)
            .min_w(crate::ui::metrics::ordinary_rem(120.0))
            .label(hotkey_label)
            .on_click(cx.listener(move |this, _, window, cx| {
                if !hotkey_update_pending {
                    let recording = this.recording_hotkey != Some(HotkeyRecordingTarget::Clipboard);
                    if this.recording_hotkey.take().is_some() {
                        this.defer_all_hotkey_recording(false, cx);
                    }
                    this.recording_hotkey = recording.then_some(HotkeyRecordingTarget::Clipboard);
                    this.defer_all_hotkey_recording(recording, cx);
                    if recording {
                        this.hotkey_focus.focus(window, cx);
                    }
                    cx.notify();
                }
            }));
        let hotkey_control = div()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .when(custom_hotkey, |row| {
                row.child(
                    Button::new("clipboard-hotkey-reset")
                        .label("重置")
                        .outline()
                        .tooltip("恢复默认快捷键 Alt+C")
                        .disabled(!reset_ready)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let application = this.clipboard.clone();
                            cx.defer(move |cx| {
                                let _ = application.update(cx, |app, cx| {
                                    app.reset_clipboard_hotkey();
                                    cx.notify();
                                });
                            });
                        })),
                )
            })
            .child(recorder)
            .into_any_element();
        let max_items_control = self.render_retention_stepper(
            "clipboard-max-items",
            settings.max_items,
            100,
            false,
            cx,
        );
        let retention_control = self.render_retention_stepper(
            "clipboard-retention-days",
            settings.retention_days as usize,
            1,
            true,
            cx,
        );
        let max_text_control = self.render_capture_limit_stepper(
            "clipboard-max-text-bytes",
            settings.max_text_bytes,
            64 * 1024,
            ClipboardCaptureLimitKind::TextBytes,
            format!("{:.2}", settings.max_text_bytes as f64 / (1024.0 * 1024.0)),
            "MB",
            cx,
        );
        let max_image_control = self.render_capture_limit_stepper(
            "clipboard-max-image-bytes",
            settings.max_image_bytes,
            1024 * 1024,
            ClipboardCaptureLimitKind::ImageBytes,
            (settings.max_image_bytes / (1024 * 1024)).to_string(),
            "MB",
            cx,
        );
        let max_pixels_control = self.render_capture_limit_stepper(
            "clipboard-max-image-pixels",
            settings.max_image_pixels,
            1_000_000,
            ClipboardCaptureLimitKind::ImagePixels,
            (settings.max_image_pixels / 1_000_000).to_string(),
            "MP",
            cx,
        );
        let export_clipboard = self.clipboard.clone();
        let import_clipboard = self.clipboard.clone();
        let archive_controls = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("clipboard-export-archive")
                    .small()
                    .outline()
                    .label("导出…")
                    .debug_selector(|| "clipboard-export-archive".into())
                    .disabled(management_busy)
                    .on_click(move |_event, window, cx| {
                        let clipboard = export_clipboard.clone();
                        let source_window_handle =
                            crate::ui::native_window_handle(window).unwrap_or_default();
                        cx.defer(move |cx| {
                            let _ = clipboard.update(cx, |application, cx| {
                                application.request_clipboard_export(source_window_handle, cx);
                            });
                        });
                    }),
            )
            .child(
                Button::new("clipboard-import-archive")
                    .small()
                    .outline()
                    .label("导入…")
                    .debug_selector(|| "clipboard-import-archive".into())
                    .disabled(management_busy)
                    .on_click(move |_event, window, cx| {
                        let clipboard = import_clipboard.clone();
                        let source_window_handle =
                            crate::ui::native_window_handle(window).unwrap_or_default();
                        cx.defer(move |cx| {
                            let _ = clipboard.update(cx, |application, cx| {
                                application.request_clipboard_import(source_window_handle, cx);
                            });
                        });
                    }),
            )
            .into_any_element();
        let backup_clipboard = self.clipboard.clone();
        let compact_clipboard = self.clipboard.clone();
        let database_controls = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("clipboard-database-backup")
                    .small()
                    .outline()
                    .label("备份")
                    .debug_selector(|| "clipboard-database-backup".into())
                    .disabled(management_busy)
                    .on_click(move |_event, _window, cx| {
                        let clipboard = backup_clipboard.clone();
                        cx.defer(move |cx| {
                            let _ = clipboard.update(cx, |application, cx| {
                                application.request_clipboard_database_backup(cx);
                            });
                        });
                    }),
            )
            .child(
                Button::new("clipboard-database-compact")
                    .small()
                    .outline()
                    .label("压缩")
                    .debug_selector(|| "clipboard-database-compact".into())
                    .disabled(management_busy)
                    .on_click(move |_event, _window, cx| {
                        let clipboard = compact_clipboard.clone();
                        cx.defer(move |cx| {
                            let _ = clipboard.update(cx, |application, cx| {
                                application.request_clipboard_database_compaction(cx);
                            });
                        });
                    }),
            )
            .into_any_element();
        let migrate_clipboard = self.clipboard.clone();
        let storage_controls = Button::new("clipboard-storage-migrate")
            .small()
            .outline()
            .label("迁移…")
            .debug_selector(|| "clipboard-storage-migrate".into())
            .disabled(management_busy)
            .on_click(move |_event, window, cx| {
                let clipboard = migrate_clipboard.clone();
                let source_window_handle =
                    crate::ui::native_window_handle(window).unwrap_or_default();
                cx.defer(move |cx| {
                    let _ = clipboard.update(cx, |application, cx| {
                        application.request_clipboard_storage_migration(source_window_handle, cx);
                    });
                });
            })
            .into_any_element();
        match slot {
            0 => div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .child(crate::ui::components::settings::aligned_setting_row(
                    "clipboard-hotkey-row",
                    "全局呼出热键",
                    "点击字段开始录制；Esc 或失焦取消",
                    "clipboard-hotkey-help",
                    crate::ui::metrics::ordinary_rem(300.0),
                    hotkey_control,
                ))
                .child(
                    div()
                        .debug_selector(|| "clipboard-hotkey-registration-status".into())
                        .text_sm()
                        .text_color(self.theme.text_secondary)
                        .child(format!("Windows 注册状态 · {configuration_status}")),
                )
                .into_any_element(),
            1 => self.render_modifier_action_selector(
                ClipboardClickModifier::Control,
                settings.modifier_actions.control,
            ),
            2 => self.render_modifier_action_selector(
                ClipboardClickModifier::Alt,
                settings.modifier_actions.alt,
            ),
            3 => self.render_modifier_action_selector(
                ClipboardClickModifier::Shift,
                settings.modifier_actions.shift,
            ),
            4 => max_items_control,
            5 => retention_control,
            6 => max_text_control,
            7 => max_image_control,
            8 => max_pixels_control,
            9 => action_button("clipboard-open-global-blacklist", "管理黑名单…")
                .outline()
                .disabled(self.network_settings.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(application) = this.network_settings.clone() {
                        cx.defer(move |cx| {
                            application.update(cx, |owner, cx| owner.open_window_on_page(2, cx))
                        });
                    }
                }))
                .into_any_element(),
            10 => archive_controls,
            11 => database_controls,
            12 => Form::vertical()
                .small()
                .child(
                    Field::new().label("存储位置").child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .id("clipboard-storage-path")
                                    .debug_selector(|| "clipboard-storage-path".into())
                                    .w_full()
                                    .min_w_0()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(self.theme.border_subtle)
                                    .font_family(UI_MONO_FONT_FAMILY)
                                    .text_xs()
                                    .whitespace_normal()
                                    .child(storage_directory),
                            )
                            .child(div().flex().items_center().gap_2().child(storage_controls)),
                    ),
                )
                .into_any_element(),
            13 => {
                let ocr_state = self
                    .clipboard
                    .upgrade()
                    .map(|application| application.read(cx).ocr_pack_view_state())
                    .unwrap_or(crate::clipboard_ocr::OcrPackViewState::NotInstalled {
                        last_error: None,
                    });
                let install_owner = self.clipboard.clone();
                let cancel_owner = self.clipboard.clone();
                let uninstall_owner = self.clipboard.clone();
                let status_tag = match &ocr_state {
                    crate::clipboard_ocr::OcrPackViewState::Installed { .. } => {
                        Tag::success().small().child("已安装")
                    }
                    crate::clipboard_ocr::OcrPackViewState::Installing { .. } => {
                        Tag::primary().small().child("下载中")
                    }
                    crate::clipboard_ocr::OcrPackViewState::NotInstalled {
                        last_error: Some(_),
                    } => Tag::danger().small().child("安装失败"),
                    crate::clipboard_ocr::OcrPackViewState::NotInstalled { last_error: None } => {
                        Tag::secondary().small().child("未安装")
                    }
                };
                let mut body = div()
                    .debug_selector(|| "clipboard-ocr-pack-section".into())
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .child("图片文字识别扩展包"),
                                    )
                                    .child(status_tag),
                            )
                            .child(match &ocr_state {
                                crate::clipboard_ocr::OcrPackViewState::NotInstalled {
                                    last_error,
                                } => Button::new("clipboard-ocr-install")
                                    .debug_selector(|| "clipboard-ocr-install".into())
                                    .primary()
                                    .small()
                                    .label(if last_error.is_some() {
                                        "重试下载"
                                    } else {
                                        "下载扩展包"
                                    })
                                    .on_click(move |_, _, cx| {
                                        let owner = install_owner.clone();
                                        cx.defer(move |cx| {
                                            let _ = owner.update(cx, |application, cx| {
                                                application.start_ocr_pack_install(cx);
                                            });
                                        });
                                    })
                                    .into_any_element(),
                                crate::clipboard_ocr::OcrPackViewState::Installing {
                                    cancelling,
                                    ..
                                } => Button::new("clipboard-ocr-cancel")
                                    .debug_selector(|| "clipboard-ocr-cancel".into())
                                    .outline()
                                    .small()
                                    .disabled(*cancelling)
                                    .label(if *cancelling {
                                        "正在取消…"
                                    } else {
                                        "取消下载"
                                    })
                                    .on_click(move |_, _, cx| {
                                        let owner = cancel_owner.clone();
                                        cx.defer(move |cx| {
                                            let _ = owner.update(cx, |application, cx| {
                                                application.cancel_ocr_pack_install(cx);
                                            });
                                        });
                                    })
                                    .into_any_element(),
                                crate::clipboard_ocr::OcrPackViewState::Installed { .. } => {
                                    Button::new("clipboard-ocr-uninstall")
                                        .debug_selector(|| "clipboard-ocr-uninstall".into())
                                        .outline()
                                        .danger()
                                        .small()
                                        .label("卸载扩展包")
                                        .on_click(move |_, _, cx| {
                                            let owner = uninstall_owner.clone();
                                            cx.defer(move |cx| {
                                                let _ = owner.update(cx, |application, cx| {
                                                    application.uninstall_ocr_pack(cx);
                                                });
                                            });
                                        })
                                        .into_any_element()
                                }
                            }),
                    );
                match ocr_state {
                    crate::clipboard_ocr::OcrPackViewState::NotInstalled { last_error } => {
                        body = body.child(
                            div()
                                .text_xs()
                                .text_color(self.theme.text_secondary)
                                .child("包含 ONNX Runtime 1.22.1 与 PP-OCRv5 Mobile 中英文离线模型（约 34 MB，支持代理与 SHA256 校验）。"),
                        );
                        if let Some(error) = last_error {
                            body = body.child(
                                div()
                                    .debug_selector(|| "clipboard-ocr-install-error".into())
                                    .text_xs()
                                    .text_color(self.theme.danger)
                                    .whitespace_normal()
                                    .child(error),
                            );
                        }
                    }
                    crate::clipboard_ocr::OcrPackViewState::Installing {
                        progress,
                        cancelling,
                    } => {
                        let detail = if cancelling {
                            "正在取消下载并清理临时文件…".to_owned()
                        } else if let Some(total) = progress.total_bytes {
                            format!(
                                "{} ({}/{}) · {} / {}",
                                progress.phase.label(),
                                progress.step_index,
                                progress.total_steps,
                                crate::clipboard_ocr::format_pack_size(progress.downloaded_bytes),
                                crate::clipboard_ocr::format_pack_size(total),
                            )
                        } else {
                            format!(
                                "{} ({}/{})",
                                progress.phase.label(),
                                progress.step_index,
                                progress.total_steps
                            )
                        };
                        body = body
                            .child(
                                Progress::new("clipboard-ocr-install-progress")
                                    .xsmall()
                                    .value(progress.overall_percent)
                                    .accessibility_label("OCR 扩展包下载进度"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(self.theme.text_secondary)
                                    .child(detail),
                            );
                    }
                    crate::clipboard_ocr::OcrPackViewState::Installed {
                        pack_version,
                        total_bytes,
                        pack_dir,
                    } => {
                        body = body
                            .child(div().text_xs().text_color(self.theme.text_secondary).child(
                                format!(
                                    "{pack_version} · 占用 {}",
                                    crate::clipboard_ocr::format_pack_size(total_bytes)
                                ),
                            ))
                            .child(
                                div()
                                    .id("clipboard-ocr-pack-path")
                                    .debug_selector(|| "clipboard-ocr-pack-path".into())
                                    .w_full()
                                    .min_w_0()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(self.theme.border_subtle)
                                    .font_family(UI_MONO_FONT_FAMILY)
                                    .text_xs()
                                    .whitespace_normal()
                                    .child(pack_dir.to_string_lossy().into_owned()),
                            );
                    }
                }
                body.into_any_element()
            }
            14 => self.render_capacity_limit(settings.capacity_mib, management_busy, cx),
            15 => {
                let owner = self.clipboard.clone();
                Switch::new("clipboard-pq-capsule-enabled")
                    .checked(settings.paste_queue.capsule_enabled)
                    .on_change(move |checked, _, cx| {
                        let checked = *checked;
                        let owner = owner.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_paste_queue_settings(
                                    |pq| pq.capsule_enabled = checked,
                                    cx,
                                );
                            });
                        });
                    })
                    .into_any_element()
            }
            16 => {
                let owner = self.clipboard.clone();
                Switch::new("clipboard-pq-reverse")
                    .checked(settings.paste_queue.reverse)
                    .on_change(move |checked, _, cx| {
                        let checked = *checked;
                        let owner = owner.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_paste_queue_settings(|pq| pq.reverse = checked, cx);
                            });
                        });
                    })
                    .into_any_element()
            }
            17 => {
                let owner = self.clipboard.clone();
                Switch::new("clipboard-pq-loop")
                    .checked(settings.paste_queue.loop_paste)
                    .on_change(move |checked, _, cx| {
                        let checked = *checked;
                        let owner = owner.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_paste_queue_settings(|pq| pq.loop_paste = checked, cx);
                            });
                        });
                    })
                    .into_any_element()
            }
            18 => {
                let owner = self.clipboard.clone();
                Switch::new("clipboard-pq-keep-completed")
                    .checked(settings.paste_queue.keep_completed)
                    .on_change(move |checked, _, cx| {
                        let checked = *checked;
                        let owner = owner.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_paste_queue_settings(
                                    |pq| pq.keep_completed = checked,
                                    cx,
                                );
                            });
                        });
                    })
                    .into_any_element()
            }
            19 => {
                let owner = self.clipboard.clone();
                let enabled = settings.paste_queue.collect_hotkey.is_some();
                Switch::new("clipboard-pq-hotkeys")
                    .checked(enabled)
                    .on_change(move |checked, _, cx| {
                        let checked = *checked;
                        let owner = owner.clone();
                        cx.defer(move |cx| {
                            let _ =
                                owner.update(cx, |app, cx| {
                                    app.update_paste_queue_settings(
                                        |pq| {
                                            if checked {
                                                let mods = vec![
                                                    ClipboardHotKeyModifier::Control,
                                                    ClipboardHotKeyModifier::Shift,
                                                ];
                                                pq.collect_hotkey = Some(ClipboardHotKey::new(
                                                    mods.clone(),
                                                    "C",
                                                    "Ctrl+Shift+C",
                                                ));
                                                pq.paste_next_hotkey = Some(ClipboardHotKey::new(
                                                    mods.clone(),
                                                    "V",
                                                    "Ctrl+Shift+V",
                                                ));
                                                pq.paste_previous_hotkey = Some(
                                                    ClipboardHotKey::new(mods, "B", "Ctrl+Shift+B"),
                                                );
                                            } else {
                                                pq.collect_hotkey = None;
                                                pq.paste_next_hotkey = None;
                                                pq.paste_previous_hotkey = None;
                                            }
                                        },
                                        cx,
                                    );
                                });
                        });
                    })
                    .into_any_element()
            }
            20 => self.render_preview_trigger_selector(settings.preview_trigger),
            21 => self.render_paste_key_mode_selector(settings.paste_key_mode),
            22 => self.render_number_key_scope_selector(settings.number_key_scope),
            23 => self.render_quick_paste_controls(&settings.quick_paste, cx),
            24 => self.render_double_tap_controls(settings.double_tap, cx),
            25 => self.render_middle_mouse_controls(settings.middle_mouse, cx),
            26 => self.render_app_rules_section(&settings.app_rules, window, cx),
            27 => self.render_cleanup_rules_section(&settings.cleanup_rules, window, cx),
            28 => self.render_card_preset_selector(&settings.ui_prefs, cx),
            29 => self.render_region_visibility_selector(
                "clipboard-info-visibility",
                settings.ui_prefs.item_display.info_visibility,
                0,
            ),
            30 => self.render_region_visibility_selector(
                "clipboard-identity-visibility",
                settings.ui_prefs.item_display.toolbar_visibility,
                1,
            ),
            31 => self.render_region_visibility_selector(
                "clipboard-actions-visibility",
                settings.ui_prefs.item_display.actions_visibility,
                2,
            ),
            32 => self.render_status_border_switches(&settings.ui_prefs, cx),
            33 => self.render_list_layout_selector(settings.ui_prefs.list_layout),
            34 => self.render_ui_pref_switch(
                "clipboard-heat-scrollbar-switch",
                settings.ui_prefs.heat_scrollbar_enabled,
                0,
                cx,
            ),
            35 => self.render_ui_pref_switch(
                "clipboard-smooth-scroll-switch",
                settings.ui_prefs.smooth_scroll_enabled,
                1,
                cx,
            ),
            36 => self.render_ui_pref_switch(
                "clipboard-materials-tab-switch",
                settings.ui_prefs.materials_tab_enabled,
                2,
                cx,
            ),
            37 => self.render_ui_pref_switch(
                "clipboard-horizontal-edge-switch",
                settings.ui_prefs.horizontal_edge_auto_layout,
                3,
                cx,
            ),
            38 => self.render_image_paste_fallback_selector(settings.image_paste_fallback),
            _ => div().into_any_element(),
        }
    }
}

pub(crate) fn click_action_label(action: ClipboardClickAction) -> &'static str {
    match action {
        ClipboardClickAction::OriginalPaste => "原格式粘贴",
        ClipboardClickAction::CopyOnly => "仅复制",
        ClipboardClickAction::PlainText => "纯文本／路径粘贴",
        ClipboardClickAction::WithoutLineBreaks => "去换行粘贴",
        ClipboardClickAction::Disabled => "不执行",
    }
}

pub(crate) fn hotkey_from_key_down(event: &KeyDownEvent) -> Option<ClipboardHotKey> {
    let modifiers = event.keystroke.modifiers;
    let mut semantic_modifiers = Vec::new();
    let mut display = Vec::new();
    if modifiers.control {
        semantic_modifiers.push(ClipboardHotKeyModifier::Control);
        display.push("Ctrl".to_owned());
    }
    if modifiers.alt {
        semantic_modifiers.push(ClipboardHotKeyModifier::Alt);
        display.push("Alt".to_owned());
    }
    if modifiers.shift {
        semantic_modifiers.push(ClipboardHotKeyModifier::Shift);
        display.push("Shift".to_owned());
    }
    if modifiers.platform {
        semantic_modifiers.push(ClipboardHotKeyModifier::Win);
        display.push("Win".to_owned());
    }
    if semantic_modifiers.is_empty() {
        return None;
    }

    let key = event.keystroke.key.trim().to_ascii_lowercase();
    let key_display = if key.len() == 1 {
        let character = key.as_bytes()[0];
        if !character.is_ascii_alphanumeric() {
            return None;
        }
        char::from(character.to_ascii_uppercase()).to_string()
    } else if let Some(number) = key
        .strip_prefix('f')
        .and_then(|value| value.parse::<u32>().ok())
        && (1..=24).contains(&number)
    {
        format!("F{number}")
    } else {
        match key.as_str() {
            "space" => "Space".into(),
            "tab" => "Tab".into(),
            "insert" => "Insert".into(),
            "delete" => "Delete".into(),
            "home" => "Home".into(),
            "end" => "End".into(),
            "pageup" => "PageUp".into(),
            "pagedown" => "PageDown".into(),
            "up" => "Up".into(),
            "down" => "Down".into(),
            "left" => "Left".into(),
            "right" => "Right".into(),
            _ => return None,
        }
    };
    display.push(key_display);
    Some(ClipboardHotKey::new(
        semantic_modifiers,
        display.last().cloned().unwrap_or_default(),
        display.join("+"),
    ))
}
