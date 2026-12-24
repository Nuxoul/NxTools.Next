//! Hold-to-scroll Quick Paste floating card stack overlay.
//!
//! Renders a cursor-adjacent non-activating popup synchronized with global Acrylic/Solid
//! material:
//! - Top segmented `历史 | 收藏` switcher
//! - Slot 0 safe `不粘贴 · 取消` bar (default selection on open so releasing Alt never misfires)
//! - Layered floating item cards with real image thumbnails, color swatches, and status rails

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    Context, FontWeight, Hsla, InteractiveElement, IntoElement, ObjectFit, ParentElement, Render,
    ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, WeakEntity,
    Window, div, img, prelude::*, px,
};
use nxtools_clipboard::{ClipboardItem, ClipboardKind, parse_color_literal};

use crate::clipboard::ClipboardApplication;
use crate::clipboard::quick_paste::{QuickPasteSelection, QuickPasteTab};
use crate::theme::{Theme, UI_MONO_FONT_FAMILY};
use crate::ui::typography::{TEXT_BODY, TEXT_META};

pub(crate) const QUICK_PASTE_HEADER_HEIGHT: f32 = 38.0;
pub(crate) const QUICK_PASTE_CANCEL_HEIGHT: f32 = 32.0;
pub(crate) const QUICK_PASTE_ROW_HEIGHT: f32 = 36.0;
pub(crate) const QUICK_PASTE_IMAGE_ROW_HEIGHT: f32 = 50.0;
pub(crate) const QUICK_PASTE_ROW_GAP: f32 = 4.0;
pub(crate) const QUICK_PASTE_EMPTY_HEIGHT: f32 = 56.0;
pub(crate) const QUICK_PASTE_LIST_VERTICAL_PAD: f32 = 12.0;
pub(crate) const QUICK_PASTE_FOOTER_HEIGHT: f32 = 26.0;

pub(crate) fn quick_paste_row_height(item: &ClipboardItem) -> f32 {
    match item.kind {
        ClipboardKind::Image => QUICK_PASTE_IMAGE_ROW_HEIGHT,
        ClipboardKind::Text | ClipboardKind::Files => QUICK_PASTE_ROW_HEIGHT,
    }
}

pub(crate) fn quick_paste_logical_height(items: &[ClipboardItem]) -> f32 {
    let items_height = if items.is_empty() {
        QUICK_PASTE_EMPTY_HEIGHT
    } else {
        let rows: f32 = items.iter().map(quick_paste_row_height).sum();
        let gaps = QUICK_PASTE_ROW_GAP * (items.len().saturating_sub(1) as f32);
        rows + gaps
    };
    QUICK_PASTE_HEADER_HEIGHT
        + QUICK_PASTE_LIST_VERTICAL_PAD
        + QUICK_PASTE_CANCEL_HEIGHT
        + QUICK_PASTE_ROW_GAP * 2.0
        + 2.0
        + items_height
        + QUICK_PASTE_FOOTER_HEIGHT
}

pub(crate) struct QuickPasteOverlayView {
    tab: QuickPasteTab,
    items: Vec<ClipboardItem>,
    selection: QuickPasteSelection,
    application: WeakEntity<ClipboardApplication>,
}

impl QuickPasteOverlayView {
    pub(crate) fn new(
        tab: QuickPasteTab,
        items: Vec<ClipboardItem>,
        selection: QuickPasteSelection,
        application: WeakEntity<ClipboardApplication>,
    ) -> Self {
        Self {
            tab,
            items,
            selection,
            application,
        }
    }

    pub(crate) fn sync_state(
        &mut self,
        tab: QuickPasteTab,
        items: Vec<ClipboardItem>,
        selection: QuickPasteSelection,
        cx: &mut Context<Self>,
    ) {
        self.tab = tab;
        self.items = items;
        self.selection = selection;
        cx.notify();
    }
}

fn summarize_text_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("(空文本)");
    let mut preview: String = line.chars().take(54).collect();
    if line.chars().count() > 54 {
        preview.push('…');
    }
    preview
}

fn summarize_file_line(paths: &[String]) -> String {
    let first = paths
        .first()
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("文件");
    if paths.len() > 1 {
        format!("{first} 等 {} 个文件", paths.len())
    } else {
        first.to_owned()
    }
}

fn format_source_label(process_name: &str) -> Option<String> {
    let trimmed = process_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stem = trimmed
        .strip_suffix(".exe")
        .or_else(|| trimmed.strip_suffix(".EXE"))
        .unwrap_or(trimmed);
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_owned())
    }
}

fn existing_image_path(path: &str) -> Option<PathBuf> {
    if path.trim().is_empty() {
        return None;
    }
    let candidate = PathBuf::from(path);
    candidate.is_file().then_some(candidate)
}

fn wheel_step_direction(delta: ScrollDelta, line_height: gpui_kit::Pixels) -> isize {
    let y = match delta {
        ScrollDelta::Lines(point) => point.y,
        ScrollDelta::Pixels(point) => point.y.as_f32() / line_height.as_f32().max(1.0),
    };
    if y < -0.01 {
        1
    } else if y > 0.01 {
        -1
    } else {
        0
    }
}

fn card_muted_on_accent(accent_fg: gpui_kit::Rgba) -> Hsla {
    let mut color: Hsla = accent_fg.into();
    color.a = 0.78;
    color
}

fn render_tab_segment(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    active: bool,
    theme: Theme,
    target_tab: QuickPasteTab,
    app: WeakEntity<ClipboardApplication>,
) -> impl IntoElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h_full()
        .px(px(9.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .cursor_pointer()
        .text_size(px(TEXT_META))
        .when(active, |el| {
            el.bg(theme.accent)
                .text_color(theme.accent_foreground)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |el| {
            el.text_color(theme.text_secondary)
                .hover(move |s| s.bg(theme.surface_hover))
        })
        .on_mouse_down(gpui_kit::MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            let app = app.clone();
            cx.defer(move |cx| {
                let _ = app.update(cx, |app, cx| {
                    app.quick_paste_set_tab(target_tab, cx);
                });
            });
        })
        .child(Icon::new(icon).size(px(12.0)).text_color(if active {
            theme.accent_foreground
        } else {
            theme.text_secondary
        }))
        .child(label)
}

impl Render for QuickPasteOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::motion::observe_motion(window, cx);
        crate::theme::observe_theme(window, cx);
        let theme = Theme::active(cx);
        let tab = self.tab;
        let selection = self.selection;
        let cancel_selected = selection == QuickPasteSelection::Cancel;
        let line_height = window.line_height();

        let header = div()
            .id("quick-paste-header")
            .h(px(QUICK_PASTE_HEADER_HEIGHT))
            .px(px(8.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.border_subtle)
            .child(
                div()
                    .h(px(26.0))
                    .p(px(2.0))
                    .rounded(px(7.0))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(render_tab_segment(
                        "quick-paste-tab-history",
                        IconName::RotateCcwClock,
                        "历史",
                        tab == QuickPasteTab::History,
                        theme,
                        QuickPasteTab::History,
                        self.application.clone(),
                    ))
                    .child(render_tab_segment(
                        "quick-paste-tab-favorites",
                        IconName::Star,
                        "收藏",
                        tab == QuickPasteTab::Favorites,
                        theme,
                        QuickPasteTab::Favorites,
                        self.application.clone(),
                    )),
            )
            .child(
                div()
                    .text_size(px(TEXT_META))
                    .font_family(UI_MONO_FONT_FAMILY)
                    .text_color(theme.text_muted)
                    .child(format!("{} 条", self.items.len())),
            );

        let cancel_hover_app = self.application.clone();
        let cancel_click_app = self.application.clone();
        let cancel_row = div()
            .id("quick-paste-cancel-row")
            .debug_selector(|| "quick-paste-cancel-row".into())
            .h(px(QUICK_PASTE_CANCEL_HEIGHT))
            .flex_none()
            .when(!cancel_selected, |el| el.mx(px(4.0)))
            .px(px(10.0))
            .rounded(px(7.0))
            .border_1()
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .when(cancel_selected, |el| {
                el.bg(theme.surface_raised)
                    .border_color(theme.border_active)
                    .text_color(theme.text)
            })
            .when(!cancel_selected, |el| {
                el.bg(theme.surface)
                    .border_color(theme.border_subtle)
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.bg(theme.surface_hover))
            })
            .on_hover(move |hovered, _, cx| {
                if *hovered {
                    let app = cancel_hover_app.clone();
                    cx.defer(move |cx| {
                        let _ = app.update(cx, |app, cx| {
                            app.quick_paste_select(QuickPasteSelection::Cancel, cx);
                        });
                    });
                }
            })
            .on_mouse_down(gpui_kit::MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                let app = cancel_click_app.clone();
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| {
                        app.quick_paste_cancel_now(cx);
                    });
                });
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Icon::new(IconName::CircleX)
                            .size(px(13.0))
                            .text_color(if cancel_selected {
                                theme.text
                            } else {
                                theme.text_muted
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .when(cancel_selected, |el| el.font_weight(FontWeight::MEDIUM))
                            .child("不粘贴 · 取消"),
                    ),
            )
            .child(
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .text_size(px(10.0))
                    .font_family(UI_MONO_FONT_FAMILY)
                    .text_color(theme.text_muted)
                    .child("Esc"),
            );

        let mut list = div()
            .id("quick-paste-list")
            .flex_1()
            .min_h_0()
            .px(px(6.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(QUICK_PASTE_ROW_GAP))
            .child(cancel_row)
            .child(div().h(px(2.0)).flex_none());

        if self.items.is_empty() {
            list = list.child(
                div()
                    .h(px(QUICK_PASTE_EMPTY_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(TEXT_META))
                    .text_color(theme.text_muted)
                    .child(match tab {
                        QuickPasteTab::History => "暂无历史记录",
                        QuickPasteTab::Favorites => "暂无收藏记录",
                    }),
            );
        } else {
            let muted_on_accent = card_muted_on_accent(theme.accent_foreground);
            for (index, item) in self.items.iter().enumerate() {
                let is_selected = selection == QuickPasteSelection::Item(index);
                let row_height = quick_paste_row_height(item);
                let color_swatch = (item.kind == ClipboardKind::Text)
                    .then(|| parse_color_literal(&item.text))
                    .flatten();
                let kind_label = match item.kind {
                    ClipboardKind::Text if color_swatch.is_some() => "颜色",
                    ClipboardKind::Text => "文本",
                    ClipboardKind::Image => "图片",
                    ClipboardKind::Files => "文件",
                };
                let status_stripe = if item.is_pinned {
                    Some(if is_selected {
                        muted_on_accent
                    } else {
                        theme.accent.into()
                    })
                } else if item.is_favorite {
                    Some(if is_selected {
                        muted_on_accent
                    } else {
                        theme.warning.into()
                    })
                } else {
                    None
                };

                let hover_app = self.application.clone();
                let click_app = self.application.clone();
                let is_image = item.kind == ClipboardKind::Image;
                let row_id = SharedString::from(format!("quick-paste-row-{index}"));
                let row_selector = row_id.clone();

                let body: gpui_kit::AnyElement = match item.kind {
                    ClipboardKind::Image => {
                        let image_file = existing_image_path(&item.image_path);
                        let dims = if item.image_width > 0 && item.image_height > 0 {
                            format!("{} × {}", item.image_width, item.image_height)
                        } else {
                            "图片".into()
                        };
                        let source_text = format_source_label(&item.source.process_name)
                            .unwrap_or_else(|| "剪贴板图片".into());
                        let thumb_well = div()
                            .w(px(68.0))
                            .h(px(38.0))
                            .flex_none()
                            .rounded(px(5.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(if is_selected {
                                muted_on_accent
                            } else {
                                theme.border_subtle.into()
                            })
                            .bg(if is_selected {
                                Hsla::from(theme.accent_foreground).opacity(0.14)
                            } else {
                                theme.surface_raised.into()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if let Some(path) = image_file {
                                div()
                                    .debug_selector(move || format!("quick-paste-thumb-{index}"))
                                    .size_full()
                                    .child(img(path).size_full().object_fit(ObjectFit::Contain))
                                    .into_any_element()
                            } else {
                                Icon::new(IconName::Image)
                                    .size(px(16.0))
                                    .text_color(if is_selected {
                                        theme.accent_foreground
                                    } else {
                                        theme.text_muted
                                    })
                                    .into_any_element()
                            });

                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(thumb_well)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_BODY))
                                            .font_weight(FontWeight::MEDIUM)
                                            .truncate()
                                            .child(dims),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(if is_selected {
                                                muted_on_accent
                                            } else {
                                                theme.text_muted.into()
                                            })
                                            .truncate()
                                            .child(source_text),
                                    ),
                            )
                            .into_any_element()
                    }
                    ClipboardKind::Files => {
                        let summary = summarize_file_line(&item.file_paths);
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                Icon::new(IconName::Folder)
                                    .size(px(14.0))
                                    .text_color(if is_selected {
                                        theme.accent_foreground
                                    } else {
                                        theme.text_secondary
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(TEXT_BODY))
                                    .truncate()
                                    .child(summary),
                            )
                            .into_any_element()
                    }
                    ClipboardKind::Text => {
                        let preview = summarize_text_line(&item.text);
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .when_some(color_swatch, |row, parsed| {
                                let rgba = gpui_kit::Rgba {
                                    r: f32::from(parsed.r) / 255.0,
                                    g: f32::from(parsed.g) / 255.0,
                                    b: f32::from(parsed.b) / 255.0,
                                    a: f32::from(parsed.a) / 255.0,
                                };
                                row.child(
                                    div()
                                        .w(px(14.0))
                                        .h(px(14.0))
                                        .flex_none()
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if is_selected {
                                            muted_on_accent
                                        } else {
                                            theme.border.into()
                                        })
                                        .bg(rgba),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(TEXT_BODY))
                                    .truncate()
                                    .child(preview),
                            )
                            .into_any_element()
                    }
                };

                let right_badge = div()
                    .w(px(32.0))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_end()
                    .justify_center()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .line_height(px(12.0))
                            .font_family(UI_MONO_FONT_FAMILY)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_selected {
                                theme.accent_foreground
                            } else {
                                theme.text_secondary
                            })
                            .child(format!("{}", index + 1)),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .line_height(px(10.5))
                            .text_color(if is_selected {
                                muted_on_accent
                            } else {
                                theme.text_muted.into()
                            })
                            .child(kind_label),
                    );

                list = list.child(
                    div()
                        .id(row_id)
                        .debug_selector(move || row_selector.to_string())
                        .relative()
                        .h(px(row_height))
                        .flex_none()
                        .when(!is_selected, |el| el.mx(px(5.0)))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .border_1()
                        .cursor_pointer()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when(is_selected, |el| {
                            el.bg(theme.accent)
                                .border_color(theme.accent)
                                .text_color(theme.accent_foreground)
                        })
                        .when(!is_selected, |el| {
                            el.bg(theme.surface)
                                .border_color(theme.border_subtle)
                                .text_color(theme.text)
                                .hover(move |s| s.bg(theme.surface_hover))
                        })
                        .on_hover(move |hovered, _, cx| {
                            if *hovered {
                                let app = hover_app.clone();
                                cx.defer(move |cx| {
                                    let _ = app.update(cx, |app, cx| {
                                        app.quick_paste_select(
                                            QuickPasteSelection::Item(index),
                                            cx,
                                        );
                                    });
                                });
                            }
                        })
                        .on_mouse_down(gpui_kit::MouseButton::Left, move |event, _, cx| {
                            cx.stop_propagation();
                            let force_image_path = is_image && event.modifiers.shift;
                            let app = click_app.clone();
                            cx.defer(move |cx| {
                                let _ = app.update(cx, |app, cx| {
                                    app.quick_paste_select(QuickPasteSelection::Item(index), cx);
                                    if force_image_path {
                                        app.quick_paste_commit_with_action(
                                            nxtools_clipboard::ClipboardAction::PlainText,
                                            cx,
                                        );
                                    } else {
                                        app.quick_paste_commit_now(cx);
                                    }
                                });
                            });
                        })
                        .when_some(status_stripe, |card, color| {
                            card.child(
                                div()
                                    .absolute()
                                    .left(px(0.0))
                                    .top(px(6.0))
                                    .bottom(px(6.0))
                                    .w(px(2.5))
                                    .rounded_full()
                                    .bg(color),
                            )
                        })
                        .child(body)
                        .child(right_badge),
                );
            }
        }

        let footer_status = match selection {
            QuickPasteSelection::Cancel => "松开修饰键关闭（不粘贴）".to_owned(),
            QuickPasteSelection::Item(index) => {
                if self
                    .items
                    .get(index)
                    .is_some_and(|item| item.kind == ClipboardKind::Image)
                {
                    format!("松开粘贴第 {} 项 · Shift+点按贴路径", index + 1)
                } else {
                    format!("松开修饰键粘贴第 {} 项", index + 1)
                }
            }
        };
        let footer = div()
            .id("quick-paste-footer")
            .debug_selector(|| "quick-paste-footer".into())
            .h(px(QUICK_PASTE_FOOTER_HEIGHT))
            .px(px(10.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(theme.border_subtle)
            .text_size(px(10.5))
            .child(
                div()
                    .text_color(if cancel_selected {
                        theme.text_muted
                    } else {
                        theme.accent_text
                    })
                    .when(!cancel_selected, |el| el.font_weight(FontWeight::MEDIUM))
                    .child(footer_status),
            )
            .child(
                div()
                    .text_color(theme.text_muted)
                    .child("Q / ↑↓ / 滚轮 · Tab · Esc"),
            );

        let scroll_app = self.application.clone();
        div()
            .id("quick-paste-overlay")
            .debug_selector(|| "quick-paste-overlay".into())
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Transparent when global Acrylic is active so Root's MaterialRoot paints the live
            // frosted backdrop/grain/UnderBorder contour; opaque scheme canvas in Solid mode.
            .bg(theme.canvas)
            .text_color(theme.text)
            .on_scroll(move |event: &ScrollEvent, _, cx| {
                let step = wheel_step_direction(event.delta, line_height);
                if step != 0 {
                    let app = scroll_app.clone();
                    cx.defer(move |cx| {
                        let _ = app.update(cx, |app, cx| {
                            app.quick_paste_step(step, cx);
                        });
                    });
                }
            })
            .child(header)
            .child(list.overflow_y_scrollbar())
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxtools_clipboard::CaptureSource;
    use nxtools_core::{MaterialStyle, ThemePreference};

    fn sample_image_item(id: i64, image_path: String) -> ClipboardItem {
        ClipboardItem {
            id,
            kind: ClipboardKind::Image,
            text: String::new(),
            image_path,
            image_width: 1280,
            image_height: 720,
            file_paths: Vec::new(),
            source: CaptureSource {
                window_handle: 0,
                process_id: 0,
                process_name: "WeChat.exe".into(),
                window_title: "WeChat".into(),
                process_icon_path: String::new(),
            },
            captured_at_unix_ms: 0,
            last_used_at_unix_ms: 0,
            copy_count: 1,
            is_favorite: false,
            is_pinned: true,
            deleted_at_unix_ms: None,
        }
    }

    fn sample_text_item(id: i64, text: &str) -> ClipboardItem {
        ClipboardItem {
            id,
            kind: ClipboardKind::Text,
            text: text.into(),
            image_path: String::new(),
            image_width: 0,
            image_height: 0,
            file_paths: Vec::new(),
            source: CaptureSource {
                window_handle: 0,
                process_id: 0,
                process_name: String::new(),
                window_title: String::new(),
                process_icon_path: String::new(),
            },
            captured_at_unix_ms: 0,
            last_used_at_unix_ms: 0,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        }
    }

    #[gpui_kit::test]
    fn quick_paste_overlay_renders_cancel_slot_real_image_thumbnail_and_opaque_acrylic_ink(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        cx.update(|cx| {
            crate::theme::set_appearance_preferences(
                ThemePreference::Dark,
                MaterialStyle::Acrylic,
                cx,
            );
        });

        let temp_dir = tempfile::tempdir().expect("tempdir");
        let png_path = temp_dir.path().join("thumb.png");
        std::fs::write(&png_path, crate::icons::ONE_PIXEL_PNG).expect("write png");

        let items = vec![
            sample_image_item(10, png_path.to_string_lossy().into_owned()),
            sample_text_item(11, "#4f5fd8"),
        ];
        let weak_app = WeakEntity::<ClipboardApplication>::new_invalid();
        let logical_h = quick_paste_logical_height(&items);

        let (view, window) = cx.add_window_view(|_window, _cx| {
            QuickPasteOverlayView::new(
                QuickPasteTab::History,
                items,
                QuickPasteSelection::Cancel,
                weak_app,
            )
        });
        window.simulate_resize(gpui_kit::size(px(336.0), px(logical_h)));
        window.refresh().expect("render quick paste overlay");

        assert!(
            window.debug_bounds("quick-paste-cancel-row").is_some(),
            "slot 0 cancel row must render"
        );
        assert!(
            window.debug_bounds("quick-paste-thumb-0").is_some(),
            "image item must render real thumbnail element"
        );
        assert!(
            window.debug_bounds("quick-paste-row-0").is_some()
                && window.debug_bounds("quick-paste-row-1").is_some(),
            "all quick paste cards must mount"
        );

        let cancel_bounds = window
            .debug_bounds("quick-paste-cancel-row")
            .expect("cancel bounds");
        let row0_bounds = window
            .debug_bounds("quick-paste-row-0")
            .expect("row 0 bounds");
        let row1_bounds = window
            .debug_bounds("quick-paste-row-1")
            .expect("row 1 bounds");
        assert!(
            cancel_bounds.bottom() <= row0_bounds.top(),
            "cancel slot must appear strictly above item #1"
        );
        assert!(
            row0_bounds.size.height > row1_bounds.size.height,
            "image card must be taller than text card"
        );

        // Under Acrylic, selected item cards use opaque accent_foreground rather than transparent canvas.
        view.update(window, |view, cx| {
            view.selection = QuickPasteSelection::Item(0);
            cx.notify();
        });
        window.refresh().expect("render selected image card");
        cx.read(|cx| {
            let theme = Theme::active(cx);
            assert_eq!(theme.canvas.a, 0.0);
            assert_eq!(theme.accent_foreground.a, 1.0);
        });
    }
}
