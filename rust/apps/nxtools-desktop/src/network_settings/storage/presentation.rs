use super::*;
use crate::icons::MaterialIcon;
use crate::ui::metrics::{RADIUS_CONTROL, RADIUS_FLOATING, ordinary_rem};
use crate::ui::typography::{
    LINE_HEIGHT_LABEL, TEXT_LABEL, TEXT_META, TEXT_PAGE_TITLE, TEXT_WORKBENCH_BODY,
    TEXT_WORKBENCH_SUPPORT, UI_MONO_FONT_FAMILY,
};
use files::Module;
use gpui_kit::FontWeight;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{Icon, Size, WindowExt as _};

impl Module {
    fn title(self) -> &'static str {
        match self {
            Self::Clipboard => "剪贴板历史",
            Self::Assets => "剪贴板资源",
            Self::Partials => "未完成下载",
            Self::Downloads => "下载记录",
            Self::Finder => "速启目录",
            Self::Index => "文件索引",
            Self::Ocr => "OCR 组件",
            Self::Markdown => "Markdown 版本",
            Self::Archive => "压缩包临时文件",
            Self::Logs => "运行日志",
            Self::Cache => "其他缓存",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Clipboard => "历史数据库（受保护，保留策略在剪贴板设置中调整）",
            Self::Assets => "剪贴板图片与附件资源（受保护）",
            Self::Partials => "断点续传临时分片（受保护）",
            Self::Downloads => "下载任务状态数据库（受保护）",
            Self::Finder => "快速启动本地目录缓存（受保护）",
            Self::Index => "文件搜索索引服务数据（受保护）",
            Self::Ocr => "已安装的本地文字识别模型包（受保护）",
            Self::Markdown => "文档历史版本库（受保护）",
            Self::Archive => "压缩包浏览会话临时文件（受保护）",
            Self::Logs => "超过 14 天且未使用的旧日志支持安全清理",
            Self::Cache => "超过 14 天的迁移定位残留文件支持安全清理",
        }
    }

    fn icon(self) -> MaterialIcon {
        match self {
            Self::Clipboard => MaterialIcon::ContentPaste,
            Self::Assets => MaterialIcon::Image,
            Self::Partials => MaterialIcon::Download,
            Self::Downloads => MaterialIcon::History,
            Self::Finder => MaterialIcon::Search,
            Self::Index => MaterialIcon::ManageSearch,
            Self::Ocr => MaterialIcon::TextFields,
            Self::Markdown => MaterialIcon::Edit,
            Self::Archive => MaterialIcon::FolderZip,
            Self::Logs => MaterialIcon::Info,
            Self::Cache => MaterialIcon::Folder,
        }
    }
}

fn bytes(value: u64) -> String {
    let mut amount = value as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if amount < 1024.0 {
            return if unit == "B" {
                format!("{value} B")
            } else {
                format!("{amount:.1} {unit}")
            };
        }
        amount /= 1024.0;
    }
    format!("{amount:.1} PiB")
}

fn share_percent(part: u64, total: u64) -> f32 {
    if total == 0 || part == 0 {
        return 0.0;
    }
    ((part as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
}

fn format_share(part: u64, total: u64) -> String {
    if total == 0 || part == 0 {
        return "0%".to_owned();
    }
    let ratio = (part as f64 / total as f64) * 100.0;
    if ratio < 1.0 {
        "<1%".to_owned()
    } else {
        format!("{ratio:.0}%")
    }
}

fn summary_metric_cell(
    theme: Theme,
    label: &'static str,
    value: String,
    value_color: gpui_kit::Rgba,
    caption: String,
) -> gpui_kit::Div {
    div()
        .flex_1()
        .min_w_0()
        .px_3()
        .py_2p5()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .text_size(ordinary_rem(TEXT_LABEL))
                .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                .text_color(theme.text_muted)
                .truncate()
                .child(label),
        )
        .child(
            div()
                .font_family(UI_MONO_FONT_FAMILY)
                .text_size(ordinary_rem(TEXT_PAGE_TITLE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(value_color)
                .truncate()
                .child(value),
        )
        .child(
            div()
                .text_size(ordinary_rem(TEXT_META))
                .text_color(theme.text_secondary)
                .truncate()
                .child(caption),
        )
}

impl NetworkSettingsView {
    pub(in crate::network_settings) fn render_storage(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = self.theme;
        let center = &self.storage;
        let report = center.report.as_ref();
        let has_candidates = report.is_some_and(|report| !report.candidates.is_empty());

        let mut actions = div().flex().flex_wrap().items_center().gap_2();
        if let Some(work) = &center.work {
            let stopping = work.stop.load(Ordering::Relaxed);
            let label = match (stopping, work.cleaning) {
                (true, _) => "正在停止…",
                (_, true) => "正在清理…",
                _ => "正在扫描…",
            };
            actions = actions
                .child(
                    Button::new("storage-progress")
                        .outline()
                        .label(label)
                        .with_size(Size::Medium)
                        .loading(true)
                        .disabled(true),
                )
                .child(
                    Button::new("storage-stop")
                        .outline()
                        .label("停止")
                        .with_size(Size::Medium)
                        .disabled(stopping)
                        .on_click(cx.listener(|view, _, _, cx| {
                            if let Some(work) = &view.storage.work {
                                work.stop.store(true, Ordering::Relaxed);
                                cx.notify();
                            }
                        })),
                );
        } else {
            let scan_button = Button::new("storage-refresh")
                .with_size(Size::Medium)
                .label(if report.is_some() || center.outcome.is_some() {
                    "重新扫描"
                } else {
                    "扫描占用"
                })
                .disabled(self.saving)
                .on_click(cx.listener(|view, _, _, cx| view.run_storage(None, cx)));
            let scan_button = if report.is_none() {
                scan_button.primary()
            } else {
                scan_button.outline()
            };
            let preview_button = Button::new("storage-preview")
                .with_size(Size::Medium)
                .debug_selector(|| "storage-preview".into())
                .label("预览清理…")
                .disabled(self.saving || !has_candidates)
                .on_click(cx.listener(|view, _, window, cx| view.preview_storage(window, cx)));
            let preview_button = if has_candidates {
                preview_button.primary()
            } else {
                preview_button.outline()
            };
            actions = actions.child(scan_button).child(preview_button);
        }

        let header = div()
            .debug_selector(|| "storage-header".into())
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.0))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(ordinary_rem(TEXT_WORKBENCH_BODY))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child("本地数据与缓存占用"),
                    )
                    .child(
                        div()
                            .text_size(ordinary_rem(TEXT_LABEL))
                            .text_color(theme.text_muted)
                            .whitespace_normal()
                            .child("按需统计各模块空间占用，仅清理超过 14 天的过期日志与迁移残留"),
                    ),
            )
            .child(actions);

        let mut body = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(header);

        if let Some(message) = center.message {
            body = body.child(Alert::warning("storage-message", message).small());
        }
        if let Some(result) = &center.outcome {
            let status = if result.cancelled {
                "已停止"
            } else {
                "清理结束"
            };
            let mut message = format!(
                "{status}：已删除 {} 项，释放 {}（{} 字节）。跳过 {} 项，失败 {} 项。",
                result.deleted,
                bytes(result.released),
                result.released,
                result.skipped,
                result.failed,
            );
            let alert = if result.failed > 0 || result.skipped > 0 {
                message.push_str("部分文件已变化、正在使用或无法访问，请重新扫描后重试。");
                Alert::warning("storage-result", message)
            } else {
                Alert::info("storage-result", message)
            };
            body = body.child(alert.small());
        }

        let Some(report) = report else {
            let idle_card = div()
                .debug_selector(|| "storage-idle-card".into())
                .w_full()
                .min_w_0()
                .p_3()
                .rounded(px(RADIUS_FLOATING))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .flex_none()
                        .size(ordinary_rem(32.0))
                        .rounded(px(RADIUS_FLOATING))
                        .bg(theme.surface_raised)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(MaterialIcon::Folder)
                                .size(ordinary_rem(16.0))
                                .text_color(theme.icon_muted),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(ordinary_rem(TEXT_WORKBENCH_BODY))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child("尚未扫描本地空间占用"),
                        )
                        .child(
                            div()
                                .text_size(ordinary_rem(TEXT_WORKBENCH_SUPPORT))
                                .text_color(theme.text_secondary)
                                .whitespace_normal()
                                .child(
                                    "点击上方「扫描占用」后将在后台统计各模块目录大小，启动时不会自动扫描磁盘。下载文件、剪贴板记录、备份与已安装组件受保护不会被清理；剪贴板容量和保留策略请在剪贴板设置中调整。",
                                ),
                        ),
                );
            return body.child(idle_card).into_any_element();
        };

        let occupied = report.occupied();
        let reclaimable = report.reclaimable();
        let non_empty_modules = report.rows.iter().filter(|row| row.bytes > 0).count();
        let error_modules = report.rows.iter().filter(|row| row.errors > 0).count();

        let summary_strip = div()
            .debug_selector(|| "storage-summary-strip".into())
            .w_full()
            .min_w_0()
            .rounded(px(RADIUS_FLOATING))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_stretch()
            .child(summary_metric_cell(
                theme,
                "已统计总占用",
                bytes(occupied),
                theme.text,
                format!("{non_empty_modules}/{} 个模块有数据", report.rows.len()),
            ))
            .child(div().w(px(1.0)).flex_none().bg(theme.border_subtle))
            .child(summary_metric_cell(
                theme,
                "可安全清理",
                if report.downloads_available {
                    bytes(reclaimable)
                } else {
                    "暂不可清理".to_owned()
                },
                if report.downloads_available && reclaimable > 0 {
                    theme.warning
                } else {
                    theme.text_secondary
                },
                if report.downloads_available {
                    format!("{} 项过期文件", report.candidates.len())
                } else {
                    "无法核对下载任务".to_owned()
                },
            ))
            .child(div().w(px(1.0)).flex_none().bg(theme.border_subtle))
            .child(summary_metric_cell(
                theme,
                "目录状态",
                if error_modules == 0 {
                    "全部可访问".to_owned()
                } else {
                    format!("{error_modules} 个模块受限")
                },
                if error_modules == 0 {
                    theme.success
                } else {
                    theme.warning
                },
                "剪贴板保留策略见剪贴板设置".to_owned(),
            ));

        body = body.child(summary_strip);

        if !report.downloads_available {
            body = body.child(
                Alert::warning(
                    "storage-downloads-unavailable",
                    "无法核对下载任务，已暂停清理。请稍后重新扫描。",
                )
                .small(),
            );
        } else if error_modules > 0 {
            body = body.child(
                Alert::warning(
                    "storage-unavailable",
                    "未创建、不可访问或已移动的项目不计入总量。请检查目录权限后重新扫描。",
                )
                .small(),
            );
        }

        let mut ordered_rows: Vec<(usize, &files::Row)> = report.rows.iter().enumerate().collect();
        ordered_rows.sort_by_key(|(ix, row)| {
            (
                row.bytes == 0 && row.reclaimable == 0 && row.errors == 0,
                std::cmp::Reverse(row.bytes),
                *ix,
            )
        });

        let mut module_list = div()
            .debug_selector(|| "storage-modules-list".into())
            .w_full()
            .min_w_0()
            .rounded(px(RADIUS_FLOATING))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border_subtle)
            .overflow_hidden()
            .flex()
            .flex_col();

        for (pos, (ix, row)) in ordered_rows.into_iter().enumerate() {
            if pos > 0 {
                module_list = module_list.child(div().w_full().h(px(1.0)).bg(theme.border_subtle));
            }
            module_list = module_list.child(self.storage_module_row(ix, row, occupied, cx));
        }

        body = body.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_0p5()
                        .child(
                            div()
                                .text_size(ordinary_rem(TEXT_WORKBENCH_BODY))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child("模块占用明细"),
                        )
                        .child(
                            div()
                                .text_size(ordinary_rem(TEXT_LABEL))
                                .text_color(theme.text_muted)
                                .child("按占用大小排序"),
                        ),
                )
                .child(module_list),
        );

        if !report.largest.is_empty() {
            let mut largest_list = div()
                .debug_selector(|| "storage-largest-list".into())
                .w_full()
                .min_w_0()
                .rounded(px(RADIUS_FLOATING))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .flex()
                .flex_col();
            for (ix, item) in report.largest.iter().enumerate() {
                if ix > 0 {
                    largest_list =
                        largest_list.child(div().w_full().h(px(1.0)).bg(theme.border_subtle));
                }
                largest_list = largest_list.child(self.storage_largest_row(
                    report.rows.len() + ix,
                    ix + 1,
                    item,
                    cx,
                ));
            }
            body = body.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_0p5()
                            .child(
                                div()
                                    .text_size(ordinary_rem(TEXT_WORKBENCH_BODY))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("占用最大的文件"),
                            )
                            .child(
                                div()
                                    .text_size(ordinary_rem(TEXT_LABEL))
                                    .text_color(theme.text_muted)
                                    .child(format!("前 {} 项", report.largest.len())),
                            ),
                    )
                    .child(largest_list),
            );
        }

        body.into_any_element()
    }

    fn storage_module_row(
        &self,
        ix: usize,
        row: &files::Row,
        total_occupied: u64,
        cx: &mut Context<Self>,
    ) -> ListItem {
        let theme = self.theme;
        let share = share_percent(row.bytes, total_occupied);
        let bar_color = if row.reclaimable > 0 {
            theme.warning
        } else {
            theme.accent
        };
        let status_tag: Option<gpui_kit::AnyElement> = if row.errors > 0 {
            let text = if row.folder.is_none() {
                "不可用".to_owned()
            } else {
                format!("{} 项受限", row.errors)
            };
            Some(Tag::warning().xsmall().child(text).into_any_element())
        } else if row.reclaimable > 0 {
            Some(
                Tag::warning()
                    .xsmall()
                    .child(format!("可清理 {}", bytes(row.reclaimable)))
                    .into_any_element(),
            )
        } else {
            None
        };

        let icon_well = div()
            .flex_none()
            .size(ordinary_rem(28.0))
            .rounded(px(RADIUS_FLOATING))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::new(row.module.icon())
                    .size(ordinary_rem(14.0))
                    .text_color(if row.reclaimable > 0 {
                        theme.warning
                    } else if row.bytes > 0 {
                        theme.accent
                    } else {
                        theme.icon_muted
                    }),
            );

        let details = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(ordinary_rem(TEXT_WORKBENCH_BODY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .truncate()
                                    .child(row.module.title()),
                            )
                            .when_some(status_tag, |line, tag| line.child(tag)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_baseline()
                            .gap_1p5()
                            .child(
                                div()
                                    .font_family(UI_MONO_FONT_FAMILY)
                                    .text_size(ordinary_rem(TEXT_WORKBENCH_SUPPORT))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if row.bytes > 0 {
                                        theme.text
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(bytes(row.bytes)),
                            )
                            .when(total_occupied > 0 && row.bytes > 0, |metrics| {
                                metrics.child(
                                    div()
                                        .font_family(UI_MONO_FONT_FAMILY)
                                        .text_size(ordinary_rem(TEXT_META))
                                        .text_color(theme.text_muted)
                                        .child(format_share(row.bytes, total_occupied)),
                                )
                            }),
                    ),
            )
            .when(total_occupied > 0, |col| {
                col.child(
                    Progress::new(("storage-share", ix))
                        .xsmall()
                        .value(share)
                        .color(bar_color)
                        .accessibility_label(format!("{}占用比例", row.module.title())),
                )
            })
            .child(
                div()
                    .text_size(ordinary_rem(TEXT_META))
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(row.module.subtitle()),
            );

        let mut line = div()
            .w_full()
            .min_w_0()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_2p5()
            .child(icon_well)
            .child(details);

        if let Some(path) = row.folder.clone() {
            let tooltip = path.to_string_lossy().into_owned();
            line = line.child(
                Button::new(("storage-folder", ix))
                    .outline()
                    .small()
                    .icon(Icon::new(MaterialIcon::OpenInNew).size(ordinary_rem(13.0)))
                    .label("打开目录")
                    .tooltip(tooltip)
                    .disabled(self.storage.opening.is_some() || self.saving)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.open_storage_folder(path.clone(), cx)
                    })),
            );
        }

        ListItem::new(("storage-row", ix))
            .w_full()
            .px_0()
            .py_0()
            .child(line)
    }

    fn storage_largest_row(
        &self,
        ix: usize,
        rank: usize,
        item: &files::Item,
        cx: &mut Context<Self>,
    ) -> ListItem {
        let theme = self.theme;
        let title = item
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let parent = item.path.parent().map(PathBuf::from);
        let parent_text = parent
            .as_ref()
            .map(|path| {
                path.to_string_lossy()
                    .trim_start_matches(r"\\?\")
                    .to_owned()
            })
            .unwrap_or_default();

        let rank_badge = div()
            .flex_none()
            .w(ordinary_rem(24.0))
            .h(ordinary_rem(20.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_center()
            .font_family(UI_MONO_FONT_FAMILY)
            .text_size(ordinary_rem(TEXT_META))
            .text_color(theme.text_muted)
            .child(format!("#{rank}"));

        let info = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .min_w_0()
                            .text_size(ordinary_rem(TEXT_WORKBENCH_SUPPORT))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .truncate()
                            .child(title),
                    )
                    .child(Tag::secondary().xsmall().child(item.module.title())),
            )
            .when(!parent_text.is_empty(), |col| {
                col.child(
                    div()
                        .font_family(UI_MONO_FONT_FAMILY)
                        .text_size(ordinary_rem(TEXT_META))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(parent_text),
                )
            });

        let mut line = div()
            .w_full()
            .min_w_0()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_2p5()
            .child(rank_badge)
            .child(info)
            .child(
                div()
                    .flex_none()
                    .font_family(UI_MONO_FONT_FAMILY)
                    .text_size(ordinary_rem(TEXT_WORKBENCH_SUPPORT))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(bytes(item.bytes)),
            );

        if let Some(path) = parent {
            let tooltip = path.to_string_lossy().into_owned();
            line = line.child(
                Button::new(("storage-folder", ix))
                    .outline()
                    .small()
                    .icon(Icon::new(MaterialIcon::OpenInNew).size(ordinary_rem(13.0)))
                    .label("打开目录")
                    .tooltip(tooltip)
                    .disabled(self.storage.opening.is_some() || self.saving)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.open_storage_folder(path.clone(), cx)
                    })),
            );
        }

        ListItem::new(("storage-row", ix))
            .w_full()
            .px_0()
            .py_0()
            .child(line)
    }

    fn preview_storage(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(report) = &self.storage.report else {
            return;
        };
        if self.saving || self.storage.busy() || report.candidates.is_empty() {
            return;
        }
        let id = report.id;
        let count = report.candidates.len();
        let total = report.reclaimable();
        let theme = self.theme;
        let details = [Module::Logs, Module::Cache]
            .into_iter()
            .filter_map(|module| {
                let items = report
                    .candidates
                    .iter()
                    .filter(|candidate| candidate.item.module == module);
                let count = items.clone().count();
                let amount: u64 = items.map(|candidate| candidate.item.bytes).sum();
                (count > 0).then(|| (module.title(), count, bytes(amount)))
            })
            .collect::<Vec<_>>();
        let owner = cx.entity().downgrade();
        let handle = window.window_handle();
        let started = Instant::now();
        let confirmed = Rc::new(std::cell::Cell::new(false));
        info!(event = "storage.preview.opened", correlation_id = %id, count, total, "cleanup preview opened");
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                window.open_dialog(cx, move |dialog, _, cx| {
                    let dialog = dialog.bg(crate::theme::overlay_background(cx));
                    let owner = owner.clone();
                    let accept = confirmed.clone();
                    let close = confirmed.clone();
                    let breakdown_rows = details.clone().into_iter().enumerate().map(
                        |(idx, (title, item_count, size_text))| {
                            div()
                                .w_full()
                                .when(idx > 0, |row| {
                                    row.border_t_1().border_color(theme.border_subtle).pt_1p5()
                                })
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(ordinary_rem(TEXT_WORKBENCH_SUPPORT))
                                        .text_color(theme.text)
                                        .child(format!("{title}（{item_count} 项）")),
                                )
                                .child(
                                    div()
                                        .font_family(UI_MONO_FONT_FAMILY)
                                        .text_size(ordinary_rem(TEXT_WORKBENCH_SUPPORT))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text)
                                        .child(size_text),
                                )
                        },
                    );
                    dialog
                        .title("清理预览")
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2p5()
                                .whitespace_normal()
                                .child(
                                    div()
                                        .p_3()
                                        .rounded(px(RADIUS_FLOATING))
                                        .bg(theme.surface)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .flex()
                                        .flex_col()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .flex()
                                                .items_baseline()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_size(ordinary_rem(
                                                            TEXT_WORKBENCH_SUPPORT,
                                                        ))
                                                        .text_color(theme.text_secondary)
                                                        .child(format!("将永久删除 {count} 项")),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(UI_MONO_FONT_FAMILY)
                                                        .text_size(ordinary_rem(TEXT_PAGE_TITLE))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.warning)
                                                        .child(format!("预计释放 {}", bytes(total))),
                                                ),
                                        )
                                        .when(!details.is_empty(), |box_div| {
                                            box_div
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .h(px(1.0))
                                                        .bg(theme.border_subtle),
                                                )
                                                .children(breakdown_rows)
                                        }),
                                )
                                .child(
                                    Alert::info(
                                        "storage-confirm-scope",
                                        "仅删除超过 14 天且未使用的过期日志和迁移定位临时文件。不会删除下载文件、剪贴板记录、备份或已安装组件。",
                                    )
                                    .small(),
                                ),
                        )
                        .footer(
                            DialogFooter::new()
                                .child(DialogClose::new().trigger(|button| {
                                    button
                                        .outline()
                                        .with_size(Size::Medium)
                                        .label("取消")
                                        .debug_selector(|| "storage-confirm-cancel".into())
                                }))
                                .child(DialogAction::new().child(
                                    Button::new("storage-confirm-delete")
                                        .debug_selector(|| "storage-confirm-delete".into())
                                        .danger()
                                        .with_size(Size::Medium)
                                        .label("确认删除"),
                                )),
                        )
                        .on_close(move |_, _, _| {
                            if !close.replace(true) {
                                info!(event = "storage.preview.cancelled", correlation_id = %id,
                                    elapsed_ms = started.elapsed().as_millis() as u64, "cleanup cancelled");
                            }
                        })
                        .on_ok(move |_, _, cx| {
                            if !accept.replace(true) {
                                let owner = owner.clone();
                                info!(event = "storage.preview.confirmed", correlation_id = %id,
                                    elapsed_ms = started.elapsed().as_millis() as u64, "cleanup confirmed");
                                cx.defer(move |cx| {
                                    let _ = owner.update(cx, |view, cx| view.run_storage(Some(id), cx));
                                });
                            }
                            true
                        })
                });
            });
        });
    }
}
