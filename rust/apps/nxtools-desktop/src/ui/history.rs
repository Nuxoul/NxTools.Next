use gpui_kit::component::{Selectable, Sizable};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Entity, ObjectFit, Pixels, Point, RenderOnce,
    SharedString, Window, div, img, point, prelude::*, px,
};
use nxtools_clipboard::{
    ClipboardAction, ClipboardItem, ClipboardKind, ClipboardOpenTarget, ClipboardOpenTargetKind,
    resolve_open_targets,
};
use nxtools_core::ClipboardModifierActions;

use crate::icons::MaterialIcon;
use crate::theme::Theme;
use crate::ui::HOVER_ACTION_RAIL_WIDTH;
use crate::ui::action_from_modifiers;
use crate::ui::components::action::focused_action;
use crate::ui::components::menu::{MenuTone, context_menu_item};
use crate::ui::components::project_menu::{self, MenuItem};
use crate::ui::metrics::RADIUS_CONTROL;
use crate::ui::typography::{LINE_HEIGHT_BODY, TEXT_BODY, TEXT_META};

pub const IMAGE_PREVIEW_FALLBACK_HEIGHT: f32 = 96.0;
#[cfg(test)]
const IMAGE_PREVIEW_MAX_HEIGHT: f32 = 270.0;
pub const IMAGE_LIST_MAX_HEIGHT: f32 = 144.0;
const ROW_VERTICAL_PADDING: f32 = 10.0; // Official4px vertical inset plus1pxcard border each edge.
const METADATA_HEIGHT: f32 = 24.0;
const CONTENT_GAP: f32 = 4.0;
const TEXT_CONTENT_HEIGHT: f32 = 24.0;
const IMAGE_WELL_VERTICAL_PADDING: f32 = 8.0;
pub const TEXT_ROW_HEIGHT: f32 =
    ROW_VERTICAL_PADDING + METADATA_HEIGHT + CONTENT_GAP + TEXT_CONTENT_HEIGHT;
pub const IMAGE_ROW_CHROME_HEIGHT: f32 =
    ROW_VERTICAL_PADDING + METADATA_HEIGHT + CONTENT_GAP + IMAGE_WELL_VERTICAL_PADDING;
pub const ROW_GAP: f32 = 8.0;

#[cfg(test)]
thread_local! {
    static FINISH_ENABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}
#[cfg(test)]
pub(super) fn set_finish_enabled_for_test(enabled: bool) {
    FINISH_ENABLED.with(|value| value.set(enabled));
}
fn finish_enabled() -> bool {
    #[cfg(test)]
    {
        FINISH_ENABLED.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        true
    }
}
pub type HistoryActionHandler = Rc<dyn Fn(ClipboardAction, &ClickEvent, &mut Window, &mut App)>;
pub type HistoryManagementHandler =
    Rc<dyn Fn(ClipboardItemAction, &ClickEvent, &mut Window, &mut App)>;
pub type HistoryOpenHandler = Rc<dyn Fn(ClipboardOpenTarget, &ClickEvent, &mut Window, &mut App)>;
pub type HistoryPreviewHandler =
    Rc<dyn Fn(bool, ClipboardItem, Bounds<Pixels>, Point<Pixels>, f32, &mut App)>;
/// Called when the row's context menu opens, never while the row renders.
pub type HistoryMenuContextHandler = Rc<dyn Fn(&App) -> HistoryMenuContext>;

pub type RowHoverCallback = Rc<dyn Fn(bool, &mut App)>;
pub type RowDragCallback = Rc<dyn Fn(super::reorder::ClipboardItemDrag, &mut App)>;
pub type RowDropCallback = Rc<dyn Fn(super::reorder::ClipboardItemDrag, &mut Window, &mut App)>;

pub struct HistoryRowDisplay {
    pub config: nxtools_core::ClipboardItemDisplayConfig,
    pub info_row_progress: f32,
    pub use_count: u32,
    pub html_preview: Option<nxtools_clipboard::ParsedHtmlPreview>,
    pub horizontal: bool,
    pub drag_displacement_px: f32,
    pub is_drag_source: bool,
    pub is_drop_target: bool,
    pub on_hover_row: Option<RowHoverCallback>,
    pub on_drag_start: Option<RowDragCallback>,
    pub on_drag_hover: Option<RowDragCallback>,
    pub on_drag_drop: Option<RowDropCallback>,
}

impl Default for HistoryRowDisplay {
    fn default() -> Self {
        Self {
            config: nxtools_core::ClipboardItemDisplayConfig::default(),
            info_row_progress: 1.0,
            use_count: 0,
            html_preview: None,
            horizontal: false,
            drag_displacement_px: 0.0,
            is_drag_source: false,
            is_drop_target: false,
            on_hover_row: None,
            on_drag_start: None,
            on_drag_hover: None,
            on_drag_drop: None,
        }
    }
}

pub struct HistoryRowHandlers {
    pub action: HistoryActionHandler,
    pub management: HistoryManagementHandler,
    pub open: HistoryOpenHandler,
    pub preview: HistoryPreviewHandler,
    pub list_image: Option<PathBuf>,
    pub source_icon_color: Option<[u8; 3]>,
    pub text_character_count: Option<usize>,
    pub search_snippet: Option<nxtools_clipboard::SearchSnippet>,
    pub text_card_max_height: u32,
    pub open_targets: Option<Vec<ClipboardOpenTarget>>,
    pub menu_context: HistoryMenuContextHandler,
    pub(crate) extension_feedback:
        Option<gpui_kit::Entity<super::extension_feedback::InlineExtensionFeedback>>,
    pub ocr_available: bool,
    pub paste_queue_position: Option<usize>,
    pub multi_select_active: bool,
    pub multi_select_position: Option<usize>,
    pub item_tags: Vec<nxtools_clipboard::ClipboardTag>,
    pub item_note: Option<String>,
    pub has_edited_overlay: bool,
    pub display: HistoryRowDisplay,
    pub(crate) suppressed_summon_modifiers: Rc<std::cell::Cell<gpui_kit::Modifiers>>,
    pub(crate) scroll_hover_recovery: Rc<std::cell::Cell<bool>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardItemAction {
    SmartPaste,
    Edit,
    RestoreOriginalText,
    RecognizeText,
    TogglePinned,
    ToggleFavorite,
    Delete,
    TogglePasteQueue,
    ToggleMultiSelect,
    SelectMultiSelectRange,
    ToggleTag {
        tag_id: String,
    },
    OpenTagManager,
    EditNote,
    PinToScreen,
    WordSplit,
    SaveImageAs,
    SaveToGallery,
    QuickAction(nxtools_clipboard::ClipboardQuickAction),
    ToggleCategorySource {
        category_id: String,
        remove: bool,
    },
    RunExtension {
        action: crate::extensions::manual_actions::ManualAction,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategorySourceOption {
    pub category_id: String,
    pub name: String,
    pub included: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategorySourceMenu {
    pub options: Vec<CategorySourceOption>,
    pub unavailable_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagMenuOption {
    pub tag_id: String,
    pub name: String,
    pub assigned: bool,
}

pub struct HistoryMenuContext {
    pub category_menu: CategorySourceMenu,
    pub tags: Vec<TagMenuOption>,
    pub(crate) extension_actions: Vec<crate::extensions::manual_actions::ManualAction>,
}

pub fn history_row(
    theme: Theme,
    entry: Rc<ClipboardItem>,
    index: usize,
    selected: bool,
    available_image_width: f32,
    modifier_actions: ClipboardModifierActions,
    handlers: HistoryRowHandlers,
) -> impl IntoElement {
    HistoryRow {
        theme,
        entry,
        index,
        selected,
        available_image_width,
        modifier_actions,
        handlers,
    }
}

#[derive(gpui_kit::IntoElement)]
struct HistoryRow {
    theme: Theme,
    entry: Rc<ClipboardItem>,
    index: usize,
    selected: bool,
    available_image_width: f32,
    modifier_actions: ClipboardModifierActions,
    handlers: HistoryRowHandlers,
}

impl RenderOnce for HistoryRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(("history-row-focus", self.entry.id as u64), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let actions_focused = focus.contains_focused(window, cx);
        render_history_row(
            self.theme,
            self.entry,
            self.index,
            self.selected,
            self.available_image_width,
            self.modifier_actions,
            self.handlers,
            actions_focused,
            focus,
            window,
            cx,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn render_history_row(
    theme: Theme,
    entry: Rc<ClipboardItem>,
    index: usize,
    selected: bool,
    available_image_width: f32,
    modifier_actions: ClipboardModifierActions,
    handlers: HistoryRowHandlers,
    actions_focused: bool,
    focus: gpui_kit::FocusHandle,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    let item_id = entry.id;
    let focused = focus.is_focused(window) && window.last_input_was_keyboard();
    let HistoryRowHandlers {
        action: on_action,
        management: on_management,
        open: on_open,
        preview: on_preview,
        list_image,
        source_icon_color,
        text_character_count,
        search_snippet,
        text_card_max_height,
        open_targets,
        menu_context,
        extension_feedback,
        ocr_available,
        paste_queue_position,
        multi_select_active,
        multi_select_position,
        item_tags,
        item_note,
        has_edited_overlay,
        display,
        suppressed_summon_modifiers,
        scroll_hover_recovery,
    } = handlers;
    let display_config = display.config;
    let info_row_progress = display.info_row_progress.clamp(0.0, 1.0);
    let item_use_count = display.use_count;
    let html_preview = display.html_preview;
    let horizontal_card = display.horizontal;
    let drag_displacement_px = display.drag_displacement_px;
    let is_drag_source = display.is_drag_source;
    let is_drop_target = display.is_drop_target;
    let on_hover_row = display.on_hover_row;
    let on_drag_start = display.on_drag_start;
    let on_drag_hover = display.on_drag_hover;
    let on_drag_drop = display.on_drag_drop;
    let shortcut_digit = (index < 10 && display_config.show_shortcut).then(|| {
        if index == 9 {
            "0".to_owned()
        } else {
            (index + 1).to_string()
        }
    });
    let show_top_meta_bar = display_config.toolbar_visibility
        != nxtools_core::ClipboardItemRegionVisibility::Hidden
        || display_config.actions_visibility != nxtools_core::ClipboardItemRegionVisibility::Hidden
        || display_config.info_visibility == nxtools_core::ClipboardItemRegionVisibility::Always
        || multi_select_active;
    let info_is_hover_animated = display_config.shows_info_row()
        && display_config.info_visibility == nxtools_core::ClipboardItemRegionVisibility::Hover;
    let info_is_always_bottom = display_config.shows_info_row()
        && display_config.info_visibility == nxtools_core::ClipboardItemRegionVisibility::Always
        && display_config.actions_visibility == nxtools_core::ClipboardItemRegionVisibility::Always
        && !multi_select_active;
    let toolbar_is_hover =
        display_config.toolbar_visibility == nxtools_core::ClipboardItemRegionVisibility::Hover;
    let actions_always_inline = display_config.actions_visibility
        == nxtools_core::ClipboardItemRegionVisibility::Always
        && !multi_select_active;
    let show_inline_metric = display_config.show_length
        && display_config.info_visibility != nxtools_core::ClipboardItemRegionVisibility::Hidden;
    let card_fill = if multi_select_position.is_some() {
        theme.accent_soft
    } else {
        theme.surface
    };
    let effective_card_bg = effective_card_background(theme, card_fill, cx);
    let item_length_label = match entry.kind {
        ClipboardKind::Text => format!(
            "{} 字",
            text_character_count.unwrap_or_else(|| entry.text.chars().count())
        ),
        ClipboardKind::Image if entry.image_width > 0 && entry.image_height > 0 => {
            format!("{}×{}", entry.image_width, entry.image_height)
        }
        ClipboardKind::Image => "图片".to_owned(),
        ClipboardKind::Files => format!("{} 个文件", entry.file_paths.len()),
    };
    let text_card_max_height = text_card_max_height.clamp(
        nxtools_core::CLIPBOARD_TEXT_CARD_MIN_HEIGHT,
        nxtools_core::CLIPBOARD_TEXT_CARD_MAX_HEIGHT,
    ) as f32;
    let source = if entry.source.process_name.is_empty() {
        "未知来源".to_owned()
    } else {
        entry.source.process_name.clone()
    };
    let source_icon_path = entry.source.process_icon_path.clone();
    let relative_time = relative_time(entry.captured_at_unix_ms);
    let usage = (entry.copy_count > 1).then(|| format!("{}×", entry.copy_count));
    let feedback_height = if extension_feedback.is_some() {
        super::extension_feedback::ITEM_FEEDBACK_HEIGHT
    } else {
        0.0
    };
    let card_height = row_card_height(&entry, available_image_width) + feedback_height;
    let slot_height = card_height + ROW_GAP;
    let can_edit = entry.kind == ClipboardKind::Text;
    let is_image = entry.kind == ClipboardKind::Image;
    let plain_paste_label = plain_paste_label(entry.kind);
    let can_ocr = is_image && ocr_available;
    let is_pinned = entry.is_pinned;
    let is_favorite = entry.is_favorite;
    let open_targets = open_targets.unwrap_or_else(|| resolve_open_targets(&entry));
    let content = match entry.kind {
        ClipboardKind::Text => text_content(
            theme,
            &entry,
            text_character_count,
            search_snippet,
            html_preview,
            effective_card_bg,
            show_inline_metric,
            text_card_max_height
                - ROW_VERTICAL_PADDING
                - METADATA_HEIGHT
                - CONTENT_GAP
                - feedback_height,
            selected,
            format!("history-row-actions-{}", entry.id),
        ),
        ClipboardKind::Image => image_content(theme, &entry, available_image_width, list_image),
        ClipboardKind::Files => files_content(theme, &entry, show_inline_metric),
    };
    let click_action = Rc::clone(&on_action);
    let move_preview = Rc::clone(&on_preview);
    let move_preview_entry = Rc::clone(&entry);
    let hover_plain_action = Rc::clone(&on_action);
    let edit_action = Rc::clone(&on_management);
    let sticky_hover_action = Rc::clone(&on_management);
    let ocr_action = Rc::clone(&on_management);
    let pin_action = Rc::clone(&on_management);
    let favorite_action = Rc::clone(&on_management);
    let delete_action = Rc::clone(&on_management);
    let click_multi_select_action = Rc::clone(&on_management);
    let queued_position = paste_queue_position;
    let group_name = format!("history-row-actions-{}", entry.id);
    let row_menu = HistoryRowMenu {
        entry: Rc::clone(&entry),
        on_action,
        on_management,
        context: menu_context,
        text_character_count,
        ocr_available,
        queued_position,
        multi_selected: multi_select_position.is_some(),
        has_note: item_note.as_deref().is_some_and(|n| !n.is_empty()),
        has_edited_overlay,
    };
    let menu_trigger_id = format!("clipboard-history-menu-{}", entry.id);
    let preview_entry = Rc::clone(&entry);

    let drag_payload = super::reorder::ClipboardItemDrag {
        item_id,
        is_pinned,
        source_index: index,
        label: match entry.kind {
            ClipboardKind::Text => entry.text.chars().take(24).collect(),
            ClipboardKind::Image => "图片记录".into(),
            ClipboardKind::Files => format!("{} 个文件", entry.file_paths.len()),
        },
    };
    let status_accent = if display_config.pinned_border && is_pinned {
        Some(theme.accent)
    } else if display_config.pasted_border && item_use_count > 0 {
        Some(theme.success)
    } else {
        None
    };

    let hover_action_count = usize::from(!open_targets.is_empty())
        + usize::from(can_edit && display_config.show_edit)
        + usize::from(display_config.show_pin_to_screen)
        + usize::from(can_edit && display_config.show_plain_paste)
        + usize::from(can_ocr)
        + usize::from(display_config.show_pin)
        + usize::from(display_config.show_favorite)
        + usize::from(display_config.show_delete);
    // Compact hover capsule: each compact icon button is 18px, 1px gap between buttons,
    // 4px horizontal capsule padding + 2px border + 2px leading clearance.
    let hover_capsule_width = if hover_action_count == 0 {
        0.0
    } else {
        hover_action_count as f32 * 18.0 + hover_action_count.saturating_sub(1) as f32 * 1.0 + 8.0
    };
    let reserved_rail_width = HOVER_ACTION_RAIL_WIDTH.max(hover_capsule_width);

    div()
        .id(("history-row-slot", item_id as u64))
        .debug_selector(move || format!("history-row-slot-{index}"))
        .relative()
        .when(horizontal_card, |slot| {
            slot.w(px(220.0)).h_full().flex_none().pr(px(ROW_GAP))
        })
        .when(!horizontal_card && entry.kind != ClipboardKind::Text, |slot| {
            slot.min_h(px(slot_height)).pb(px(ROW_GAP))
        })
        .when(!horizontal_card && entry.kind == ClipboardKind::Text, |slot| {
            slot.min_h(px(TEXT_ROW_HEIGHT + ROW_GAP))
                .max_h(px(text_card_max_height + ROW_GAP))
                .pb(px(ROW_GAP))
        })
        .when(drag_displacement_px.abs() > 0.5, |slot| {
            if horizontal_card {
                slot.left(px(drag_displacement_px))
            } else {
                slot.top(px(drag_displacement_px))
            }
        })
        .when(is_drag_source, |slot| slot.opacity(0.45))
        .when_some(on_drag_start, |slot, start_cb| {
            let drag_data = drag_payload.clone();
            slot.on_drag(drag_payload.clone(), move |drag, _, _, cx| {
                start_cb(drag.clone(), cx);
                let preview_label = drag_data.label.clone();
                cx.new(move |_| ReorderDragGhost {
                    label: preview_label,
                    theme,
                })
            })
        })
        .when_some(on_drag_hover, |slot, hover_cb| {
            slot.drag_over::<super::reorder::ClipboardItemDrag>(move |style, drag, _, cx| {
                hover_cb(drag.clone(), cx);
                style
            })
        })
        .when_some(on_drag_drop, |slot, drop_cb| {
            slot.on_drop(move |drag: &super::reorder::ClipboardItemDrag, window, cx| {
                drop_cb(drag.clone(), window, cx);
            })
        })
        .child(
            focused_action(
                ("history-row-action", item_id as u64),
                &focus,
                theme,
                false,
                window,
                cx,
                move |event, window, cx| {
                    let suppressed_before = suppressed_summon_modifiers.get();
                    let remaining = match event {
                        ClickEvent::Mouse(mouse) => {
                            let after_down = crate::ui::reconcile_suppressed_summon_modifiers(
                                suppressed_before,
                                mouse.down.modifiers,
                            );
                            crate::ui::reconcile_suppressed_summon_modifiers(
                                after_down,
                                mouse.up.modifiers,
                            )
                        }
                        _ => suppressed_before,
                    };
                    suppressed_summon_modifiers.set(remaining);
                    let observed = event.modifiers();
                    let effective = crate::ui::effective_click_modifiers(observed, remaining);
                    if observed != effective {
                        tracing::info!(
                            event = "clipboard.click.summon_modifier_ignored",
                            item_id,
                            observed_alt = observed.alt,
                            observed_control = observed.control,
                            observed_shift = observed.shift,
                            "ignored lingering summon hotkey modifier on clipboard row click"
                        );
                    }
                    if multi_select_active || (effective.control && effective.shift) {
                        let select_action =
                            if multi_select_active && effective.shift && !effective.control {
                                ClipboardItemAction::SelectMultiSelectRange
                            } else {
                                ClipboardItemAction::ToggleMultiSelect
                            };
                        click_multi_select_action(select_action, event, window, cx);
                        return;
                    }
                    let Some(action) = action_from_click(effective, modifier_actions) else {
                        return;
                    };
                    click_action(action, event, window, cx);
                },
            )
            .border_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div().w_full().min_w_0().child(project_menu::context_menu(
                    menu_trigger_id,
                    ListItem::new(("history-row", item_id as u64))
                        .debug_selector(move || format!("clipboard-item-{item_id}"))
                        .accessibility_label(format!("剪贴板记录 {}", entry.id))
                        .selected(selected)
                        .aria_selected(selected)
                        .group(group_name.clone())
                        .when(entry.kind != ClipboardKind::Text, |row| {
                            row.min_h(px(card_height))
                        })
                        .when(entry.kind == ClipboardKind::Text, |row| {
                            row.min_h(px(TEXT_ROW_HEIGHT))
                                .max_h(px(text_card_max_height))
                        })
                        .px_2()
                        .border_1()
                        .border_color(if is_drop_target || multi_select_position.is_some() {
                            theme.accent
                        } else {
                            theme.border_subtle
                        })
                        .when_some(status_accent, |row, accent| {
                            if horizontal_card {
                                row.border_t_2().border_color(accent)
                            } else {
                                row.border_l_2().border_color(accent)
                            }
                        })
                        .rounded_md()
                        .bg(if multi_select_position.is_some() {
                            theme.accent_soft
                        } else {
                            theme.surface
                        })
                        .when(finish_enabled(), |row| {
                            row.shadow(vec![
                                gpui_kit::BoxShadow::new(
                                    px(0.0),
                                    px(1.0),
                                    gpui_kit::black().opacity(0.08),
                                )
                                .blur_radius(px(1.0)),
                            ])
                        })
                        .py(px(4.0))
                        .overflow_hidden()
                        .on_mouse_enter({
                            let scroll_hover_recovery = Rc::clone(&scroll_hover_recovery);
                            move |event, window, cx| {
                                if event.pressed_button.is_some() || cx.has_active_drag() {
                                    return;
                                }
                                scroll_hover_recovery.set(false);
                                let panel_bounds = window.bounds();
                                move_preview(
                                    true,
                                    ClipboardItem::clone(&move_preview_entry),
                                    panel_bounds,
                                    panel_bounds.origin + event.position,
                                    window.scale_factor(),
                                    cx,
                                );
                            }
                        })
                        .on_hover(move |hovered, window, cx| {
                            if let Some(hover_cb) = on_hover_row.as_ref() {
                                hover_cb(*hovered, cx);
                            }
                            // GPUI also emits hover entry from paint; admit paint-time hover entry
                            // only while recovering hover under a stationary pointer after scrolling.
                            if *hovered {
                                if !scroll_hover_recovery.get() || cx.has_active_drag() {
                                    return;
                                }
                                scroll_hover_recovery.set(false);
                            }
                            let panel_bounds = window.bounds();
                            let mouse = window.mouse_position();
                            on_preview(
                                *hovered,
                                ClipboardItem::clone(&preview_entry),
                                panel_bounds,
                                point(
                                    panel_bounds.origin.x + mouse.x,
                                    panel_bounds.origin.y + mouse.y,
                                ),
                                window.scale_factor(),
                                cx,
                            );
                        })
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(CONTENT_GAP))
                                .when(show_top_meta_bar, |col| col.child(
                                    div()
                                        .relative()
                                        .h(px(METADATA_HEIGHT))
                                        .flex_shrink_0()
                                        .when(!actions_always_inline, |bar| {
                                            bar.pr(px(reserved_rail_width))
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .when(multi_select_active, |row| {
                                            row.child(if let Some(order) = multi_select_position {
                                                div()
                                                    .debug_selector(move || {
                                                        format!("clipboard-multi-select-badge-{index}")
                                                    })
                                                    .min_w(px(18.0))
                                                    .h(px(16.0))
                                                    .px_1()
                                                    .rounded_full()
                                                    .bg(theme.accent)
                                                    .text_size(px(TEXT_META))
                                                    .text_color(theme.accent_foreground)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(format!("{order}"))
                                            } else {
                                                div()
                                                    .w(px(14.0))
                                                    .h(px(14.0))
                                                    .rounded_full()
                                                    .border_1()
                                                    .border_color(theme.border)
                                            })
                                        })
                                        .when(
                                            display_config.toolbar_visibility
                                                != nxtools_core::ClipboardItemRegionVisibility::Hidden
                                                && display_config.show_source,
                                            |row| {
                                                row.child(
                                                    div()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .when(toolbar_is_hover, |el| {
                                                            el.invisible().group_hover(
                                                                group_name.clone(),
                                                                |style| style.visible(),
                                                            )
                                                        })
                                                        .child(source_icon(
                                                            theme,
                                                            source.clone(),
                                                            source_icon_path.clone(),
                                                            index,
                                                            item_id,
                                                            entry.kind,
                                                            source_icon_color,
                                                        )),
                                                )
                                            },
                                        )
                                        .when(
                                            display_config.toolbar_visibility
                                                == nxtools_core::ClipboardItemRegionVisibility::Hidden
                                                || !display_config.show_source,
                                            |row| row.child(div().flex_1()),
                                        )
                                        .when(is_pinned, |row| {
                                            row.child(state_icon(
                                                theme,
                                                MaterialIcon::Keep,
                                                "已置顶",
                                            ))
                                        })
                                        .when(is_favorite, |row| {
                                            row.child(state_icon(
                                                theme,
                                                MaterialIcon::Star,
                                                "已收藏",
                                            ))
                                        })
                                        .when_some(queued_position, |row, pos| {
                                            row.child(
                                                div()
                                                    .debug_selector(move || {
                                                        format!("clipboard-queue-badge-{index}")
                                                    })
                                                    .px_1()
                                                    .rounded(px(RADIUS_CONTROL))
                                                    .bg(theme.accent_soft)
                                                    .text_size(px(TEXT_META))
                                                    .text_color(theme.accent_text)
                                                    .child(format!("#{pos}")),
                                            )
                                        })
                                        .when(has_edited_overlay, |row| {
                                            row.child(
                                                div()
                                                    .debug_selector(move || {
                                                        format!("clipboard-edited-badge-{index}")
                                                    })
                                                    .px_1()
                                                    .rounded(px(RADIUS_CONTROL))
                                                    .border_1()
                                                    .border_color(theme.border_subtle)
                                                    .text_size(px(TEXT_META))
                                                    .text_color(theme.text_secondary)
                                                    .child("已编辑"),
                                            )
                                        })
                                        .when(!actions_always_inline, |row| {
                                            row.child(
                                                div()
                                                    .absolute()
                                                    .top_0()
                                                    .right_0()
                                                    .w(px(HOVER_ACTION_RAIL_WIDTH))
                                                    .h(px(METADATA_HEIGHT))
                                                    .flex()
                                                    .items_center()
                                                    .justify_end()
                                                    .gap(px(4.0))
                                                    .when(
                                                        actions_focused
                                                            && !multi_select_active
                                                            && display_config.actions_visibility
                                                                != nxtools_core::ClipboardItemRegionVisibility::Hidden,
                                                        |slot| slot.invisible(),
                                                    )
                                                    .when(
                                                        !multi_select_active
                                                            && display_config.actions_visibility
                                                                == nxtools_core::ClipboardItemRegionVisibility::Hover,
                                                        |slot| {
                                                            slot.group_hover(
                                                                group_name.clone(),
                                                                |style| style.invisible(),
                                                            )
                                                        },
                                                    )
                                                    .when(
                                                        display_config.info_visibility
                                                            == nxtools_core::ClipboardItemRegionVisibility::Always,
                                                        |slot| {
                                                            slot.when_some(
                                                                usage.clone(),
                                                                |row, usage| {
                                                                    row.child(usage_badge(
                                                                        theme, usage,
                                                                    ))
                                                                },
                                                            )
                                                            .when(display_config.show_time, |row| {
                                                                row.child(time_label(
                                                                    theme,
                                                                    relative_time.clone(),
                                                                ))
                                                            })
                                                        },
                                                    )
                                                    .when_some(
                                                        (display_config.toolbar_visibility
                                                            != nxtools_core::ClipboardItemRegionVisibility::Hidden)
                                                            .then_some(shortcut_digit.clone())
                                                            .flatten(),
                                                        |slot, digit| {
                                                            slot.child(
                                                                div()
                                                                    .debug_selector(move || {
                                                                        format!("clipboard-shortcut-digit-{index}")
                                                                    })
                                                                    .when(toolbar_is_hover, |el| {
                                                                        el.invisible().group_hover(
                                                                            group_name.clone(),
                                                                            |style| style.visible(),
                                                                        )
                                                                    })
                                                                    .min_w(px(18.0))
                                                                    .h(px(16.0))
                                                                    .px(px(4.0))
                                                                    .flex_none()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .whitespace_nowrap()
                                                                    .rounded(px(RADIUS_CONTROL))
                                                                    .bg(theme.accent_soft)
                                                                    .text_size(px(TEXT_META))
                                                                    .text_color(theme.accent_text)
                                                                    .child(digit),
                                                            )
                                                        },
                                                    ),
                                            )
                                        })
                                        .when(actions_always_inline, |row| {
                                            row.when_some(
                                                (display_config.toolbar_visibility
                                                    != nxtools_core::ClipboardItemRegionVisibility::Hidden)
                                                    .then_some(shortcut_digit.clone())
                                                    .flatten(),
                                                |slot, digit| {
                                                    slot.child(
                                                        div()
                                                            .debug_selector(move || {
                                                                format!("clipboard-shortcut-digit-{index}")
                                                            })
                                                            .when(toolbar_is_hover, |el| {
                                                                el.invisible().group_hover(
                                                                    group_name.clone(),
                                                                    |style| style.visible(),
                                                                )
                                                            })
                                                            .min_w(px(18.0))
                                                            .h(px(16.0))
                                                            .px(px(4.0))
                                                            .flex_none()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .whitespace_nowrap()
                                                            .rounded(px(RADIUS_CONTROL))
                                                            .bg(theme.accent_soft)
                                                            .text_size(px(TEXT_META))
                                                            .text_color(theme.accent_text)
                                                            .child(digit),
                                                    )
                                                },
                                            )
                                        })
                                        .when(
                                            display_config.actions_visibility
                                                != nxtools_core::ClipboardItemRegionVisibility::Hidden,
                                            |row| {
                                                let always_visible = display_config.actions_visibility
                                                    == nxtools_core::ClipboardItemRegionVisibility::Always;
                                                row.child(
                                                    div()
                                                        .debug_selector(move || {
                                                            format!("clipboard-history-actions-{index}")
                                                        })
                                                        .map(|rail| {
                                                            #[cfg(test)]
                                                            let rail = rail.child(
                                                                feedback_tests::paint_probe("actions"),
                                                            );
                                                            rail
                                                        })
                                                        .when(!actions_always_inline, |rail| {
                                                            rail.absolute().top_0().right_0()
                                                        })
                                                        .when(actions_always_inline, |rail| {
                                                            rail.flex_none()
                                                        })
                                                        .when(
                                                            multi_select_active
                                                                || (!always_visible && !actions_focused),
                                                            |rail| rail.invisible(),
                                                        )
                                                        .when(
                                                            !multi_select_active && !always_visible,
                                                            |rail| {
                                                                rail.group_hover(
                                                                    group_name.clone(),
                                                                    |style| style.visible(),
                                                                )
                                                            },
                                                        )
                                                        .h(px(METADATA_HEIGHT))
                                                        .flex()
                                                        .items_center()
                                                        .justify_end()
                                                        .child(
                                                            div()
                                                                .h(px(20.0))
                                                                .px(px(2.0))
                                                                .rounded(px(5.0))
                                                                .border_1()
                                                                .border_color(theme.border_subtle)
                                                                .bg(theme.surface_raised)
                                                                .flex()
                                                                .items_center()
                                                                .child(
                                                                    Toolbar::new((
                                                                        "clipboard-history-toolbar",
                                                                        item_id as u64,
                                                                    ))
                                                                    .xsmall()
                                                                    .h(px(18.0))
                                                                    .p_0()
                                                                    .gap(px(1.0))
                                                                    .when(!open_targets.is_empty(), |actions| {
                                                                        actions.content(open_targets_button(
                                                                            theme,
                                                                            index,
                                                                            item_id,
                                                                            open_targets,
                                                                            on_open,
                                                                        ))
                                                                    })
                                                                    .when(can_edit && display_config.show_edit, |actions| {
                                                                        actions.content(management_button(
                                                                            index,
                                                                            item_id,
                                                                            MaterialIcon::Edit,
                                                                            "编辑文本",
                                                                            ClipboardItemAction::Edit,
                                                                            edit_action,
                                                                            false,
                                                                        ))
                                                                    })
                                                                    .when(display_config.show_pin_to_screen, |actions| {
                                                                        actions.content(management_button(
                                                                            index,
                                                                            item_id,
                                                                            gpui_kit::assets::IconName::StickyNote,
                                                                            "贴到屏幕",
                                                                            ClipboardItemAction::PinToScreen,
                                                                            sticky_hover_action,
                                                                            false,
                                                                        ))
                                                                    })
                                                                    .when((can_edit || is_image) && display_config.show_plain_paste, |actions| {
                                                                        actions.content(
                                                                            Button::new((
                                                                                "clipboard-item-plain",
                                                                                item_id as u64,
                                                                            ))
                                                                            .ghost()
                                                                            .xsmall()
                                                                            .w(px(18.0))
                                                                            .h(px(18.0))
                                                                            .p_0()
                                                                            .icon(
                                                                                Icon::new(
                                                                                    gpui_kit::assets::IconName::ClipboardType,
                                                                                )
                                                                                .size(px(12.0)),
                                                                            )
                                                                            .accessibility_label(plain_paste_label)
                                                                            .tooltip(plain_paste_label)
                                                                            .on_click(move |event, window, cx| {
                                                                                cx.stop_propagation();
                                                                                hover_plain_action(
                                                                                    ClipboardAction::PlainText,
                                                                                    event,
                                                                                    window,
                                                                                    cx,
                                                                                );
                                                                            }),
                                                                        )
                                                                    })
                                                                    .when(can_ocr, |actions| {
                                                                        actions.content(management_button(
                                                                            index,
                                                                            item_id,
                                                                            gpui_kit::assets::IconName::ScanText,
                                                                            "识别文字",
                                                                            ClipboardItemAction::RecognizeText,
                                                                            ocr_action,
                                                                            false,
                                                                        ))
                                                                    })
                                                                    .when(display_config.show_pin, |actions| {
                                                                        actions.content(management_button(
                                                                            index,
                                                                            item_id,
                                                                            MaterialIcon::Keep,
                                                                            if is_pinned {
                                                                                "取消置顶"
                                                                            } else {
                                                                                "置顶"
                                                                            },
                                                                            ClipboardItemAction::TogglePinned,
                                                                            pin_action,
                                                                            is_pinned,
                                                                        ))
                                                                    })
                                                                    .when(display_config.show_favorite, |actions| {
                                                                        actions.content(management_button(
                                                                            index,
                                                                            item_id,
                                                                            MaterialIcon::Star,
                                                                            if is_favorite {
                                                                                "取消收藏"
                                                                            } else {
                                                                                "收藏"
                                                                            },
                                                                            ClipboardItemAction::ToggleFavorite,
                                                                            favorite_action,
                                                                            is_favorite,
                                                                        ))
                                                                    })
                                                                    .when(display_config.show_delete, |actions| {
                                                                        actions.content(management_button(
                                                                            index,
                                                                            item_id,
                                                                            MaterialIcon::Delete,
                                                                            "删除",
                                                                            ClipboardItemAction::Delete,
                                                                            delete_action,
                                                                            false,
                                                                        ))
                                                                    }),
                                                                ),
                                                        ),
                                                )
                                            },
                                        ),
                                ))
                                .child(content)
                                .when(
                                    info_is_always_bottom
                                        || (info_is_hover_animated && info_row_progress > 0.01),
                                    |col| {
                                        let progress = if info_is_always_bottom {
                                            1.0
                                        } else {
                                            info_row_progress
                                        };
                                        col.child(
                                            div()
                                                .debug_selector(move || {
                                                    format!("clipboard-info-row-{index}")
                                                })
                                                .h(px(16.0 * progress))
                                                .opacity(progress)
                                                .overflow_hidden()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .text_size(px(TEXT_META))
                                                .text_color(theme.text_muted)
                                                .when(display_config.show_time, |row| {
                                                    row.child(relative_time.clone())
                                                })
                                                .when_some(
                                                    info_is_always_bottom
                                                        .then(|| usage.clone())
                                                        .flatten(),
                                                    |row, u| row.child(u),
                                                )
                                                .when(display_config.show_length, |row| {
                                                    row.child(item_length_label.clone())
                                                })
                                                .when(item_use_count > 0, |row| {
                                                    row.child(format!("已贴 {} 次", item_use_count))
                                                }),
                                        )
                                    },
                                )
                                .when(!item_tags.is_empty() || item_note.as_deref().is_some_and(|n| !n.is_empty()), |col| {
                                    col.child(
                                        div()
                                            .debug_selector(move || format!("clipboard-item-tags-note-{item_id}"))
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(4.0))
                                            .children(item_tags.iter().map(|tag| {
                                                let swatch = super::tags_panel::tag_hsla(&tag.color);
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded_full()
                                                    .bg(swatch.opacity(0.16))
                                                    .border_1()
                                                    .border_color(swatch.opacity(0.45))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .child(
                                                        div()
                                                            .w(px(6.0))
                                                            .h(px(6.0))
                                                            .rounded_full()
                                                            .bg(swatch),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(TEXT_META))
                                                            .text_color(theme.text_secondary)
                                                            .child(tag.name.clone()),
                                                    )
                                            }))
                                            .when_some(
                                                item_note.filter(|n| !n.is_empty()),
                                                |row, note| {
                                                    row.child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(px(TEXT_META))
                                                            .text_color(theme.text_muted)
                                                            .child(format!("备注：{note}")),
                                                    )
                                                },
                                            ),
                                    )
                                })
                                .when_some(extension_feedback, |content, feedback| {
                                    content.child(feedback)
                                }),
                        )
                        .into_any_element(),
                    move |cx| history_row_menu_items(&row_menu, cx),
                )),
            )
            .when(focused, |action| {
                action.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(theme.focus_ring),
                )
            }),
        )
}

fn plain_paste_label(kind: ClipboardKind) -> &'static str {
    if kind == ClipboardKind::Image {
        "粘贴图片路径"
    } else {
        "纯文本粘贴"
    }
}

/// What the context menu is built from. Every visible row captures one per frame, so it holds only
/// shared handles and flags; content probing and item construction wait until the menu opens.
struct HistoryRowMenu {
    entry: Rc<ClipboardItem>,
    on_action: HistoryActionHandler,
    on_management: HistoryManagementHandler,
    context: HistoryMenuContextHandler,
    text_character_count: Option<usize>,
    ocr_available: bool,
    queued_position: Option<usize>,
    multi_selected: bool,
    has_note: bool,
    has_edited_overlay: bool,
}

fn history_row_menu_items(menu: &HistoryRowMenu, cx: &App) -> Vec<MenuItem> {
    let HistoryRowMenu {
        entry,
        on_action,
        on_management,
        context,
        text_character_count,
        ocr_available,
        queued_position,
        multi_selected,
        has_note,
        has_edited_overlay,
    } = menu;
    let HistoryMenuContext {
        category_menu,
        tags,
        extension_actions,
    } = context(cx);
    let original_action = Rc::clone(on_action);
    let copy_action = Rc::clone(on_action);
    let plain_action = Rc::clone(on_action);
    let without_breaks_action = Rc::clone(on_action);
    let menu_smart_paste = Rc::clone(on_management);
    let menu_edit_action = Rc::clone(on_management);
    let menu_ocr_action = Rc::clone(on_management);
    let menu_pin_action = Rc::clone(on_management);
    let menu_favorite_action = Rc::clone(on_management);
    let menu_queue_action = Rc::clone(on_management);
    let menu_multi_select_action = Rc::clone(on_management);
    let menu_note_action = Rc::clone(on_management);
    let menu_tag_action = Rc::clone(on_management);
    let menu_sticky_action = Rc::clone(on_management);
    let menu_word_split_action = Rc::clone(on_management);
    let menu_save_image_action = Rc::clone(on_management);
    let menu_save_gallery_action = Rc::clone(on_management);
    let menu_delete_action = Rc::clone(on_management);
    let menu_category_action = Rc::clone(on_management);
    let quick_actions = if entry.kind == ClipboardKind::Text {
        nxtools_clipboard::detect_text_quick_action_menu_items(&entry.text, *text_character_count)
    } else {
        Vec::new()
    };
    let can_edit = entry.kind == ClipboardKind::Text;
    let without_breaks_disabled = entry.kind != ClipboardKind::Text;
    let is_pinned = entry.is_pinned;
    let is_favorite = entry.is_favorite;
    let category_items = if let Some(hint) = category_menu.unavailable_hint {
        vec![MenuItem::new("clipboard-menu-category-unavailable", hint).disabled(true)]
    } else {
        category_menu
            .options
            .into_iter()
            .map(|option| {
                let management = Rc::clone(&menu_category_action);
                MenuItem::new(
                    format!("clipboard-menu-category-{}", option.category_id),
                    option.name,
                )
                .checked(option.included)
                .on_click(move |event, window, cx| {
                    management(
                        ClipboardItemAction::ToggleCategorySource {
                            category_id: option.category_id.clone(),
                            remove: option.included,
                        },
                        event,
                        window,
                        cx,
                    )
                })
            })
            .collect()
    };
    let mut extra_tools_items: Vec<MenuItem> = vec![
        MenuItem::new("clipboard-menu-sticky", "贴到屏幕（桌面便签）")
            .icon(gpui_kit::assets::IconName::StickyNote)
            .on_click(move |event, window, cx| {
                menu_sticky_action(ClipboardItemAction::PinToScreen, event, window, cx)
            }),
    ];
    if entry.kind == ClipboardKind::Text {
        extra_tools_items.push(
            MenuItem::new("clipboard-menu-word-split", "拆词复制…")
                .icon(gpui_kit::assets::IconName::Scissors)
                .on_click(move |event, window, cx| {
                    menu_word_split_action(ClipboardItemAction::WordSplit, event, window, cx)
                }),
        );
        if *has_edited_overlay {
            let restore_action = Rc::clone(on_management);
            extra_tools_items.push(
                MenuItem::new("clipboard-menu-restore-original", "恢复原文与原格式")
                    .icon(MaterialIcon::History)
                    .on_click(move |event, window, cx| {
                        restore_action(ClipboardItemAction::RestoreOriginalText, event, window, cx)
                    }),
            );
        }
    }
    extra_tools_items.push(
        MenuItem::new(
            "clipboard-menu-multi-select",
            if *multi_selected {
                "取消多选此条目"
            } else {
                "多选此条目"
            },
        )
        .icon(MaterialIcon::Check)
        .on_click(move |event, window, cx| {
            menu_multi_select_action(ClipboardItemAction::ToggleMultiSelect, event, window, cx)
        }),
    );
    extra_tools_items.push(
        MenuItem::new(
            "clipboard-menu-note",
            if *has_note {
                "编辑备注…"
            } else {
                "添加备注…"
            },
        )
        .icon(MaterialIcon::Edit)
        .on_click(move |event, window, cx| {
            menu_note_action(ClipboardItemAction::EditNote, event, window, cx)
        }),
    );
    extra_tools_items.push(MenuItem::separator());
    for tag in tags {
        let management = Rc::clone(&menu_tag_action);
        extra_tools_items.push(
            MenuItem::new(format!("clipboard-menu-tag-{}", tag.tag_id), tag.name)
                .checked(tag.assigned)
                .on_click(move |event, window, cx| {
                    management(
                        ClipboardItemAction::ToggleTag {
                            tag_id: tag.tag_id.clone(),
                        },
                        event,
                        window,
                        cx,
                    )
                }),
        );
    }
    let manage_tags_action = Rc::clone(&menu_tag_action);
    extra_tools_items.push(
        MenuItem::new("clipboard-menu-tag-manage", "新建 / 管理标签…")
            .icon(MaterialIcon::Add)
            .on_click(move |event, window, cx| {
                manage_tags_action(ClipboardItemAction::OpenTagManager, event, window, cx)
            }),
    );

    let mut menu_items = vec![
        MenuItem::new("clipboard-menu-paste", "粘贴")
            .icon(MaterialIcon::ContentPaste)
            .on_click(move |event, window, cx| {
                original_action(ClipboardAction::OriginalPaste, event, window, cx)
            }),
        MenuItem::new("clipboard-menu-copy", "复制")
            .icon(MaterialIcon::ContentCopy)
            .on_click(move |event, window, cx| {
                copy_action(ClipboardAction::CopyOnly, event, window, cx)
            }),
        MenuItem::new("clipboard-menu-plain-paste", plain_paste_label(entry.kind))
            .icon(gpui_kit::assets::IconName::ClipboardType)
            .on_click(move |event, window, cx| {
                plain_action(ClipboardAction::PlainText, event, window, cx)
            }),
        MenuItem::new("clipboard-menu-smart-paste", "智能粘贴…")
            .icon(gpui_kit::assets::IconName::Sparkles)
            .on_click(move |event, window, cx| {
                menu_smart_paste(ClipboardItemAction::SmartPaste, event, window, cx)
            }),
        MenuItem::new("clipboard-menu-without-breaks", "去除换行")
            .icon(MaterialIcon::Cancel)
            .disabled(without_breaks_disabled)
            .on_click(move |event, window, cx| {
                without_breaks_action(ClipboardAction::WithoutLineBreaks, event, window, cx)
            }),
        MenuItem::separator(),
        MenuItem::new("clipboard-menu-edit", "编辑")
            .icon(MaterialIcon::Edit)
            .disabled(!can_edit)
            .on_click(move |event, window, cx| {
                menu_edit_action(ClipboardItemAction::Edit, event, window, cx)
            }),
        MenuItem::new(
            "clipboard-menu-pin",
            if is_pinned { "取消置顶" } else { "置顶" },
        )
        .icon(gpui_kit::assets::IconName::Pin)
        .on_click(move |event, window, cx| {
            menu_pin_action(ClipboardItemAction::TogglePinned, event, window, cx)
        }),
        MenuItem::new(
            "clipboard-menu-favorite",
            if is_favorite {
                "取消收藏"
            } else {
                "收藏"
            },
        )
        .icon(MaterialIcon::Star)
        .on_click(move |event, window, cx| {
            menu_favorite_action(ClipboardItemAction::ToggleFavorite, event, window, cx)
        }),
        MenuItem::new(
            "clipboard-menu-paste-queue",
            if let Some(pos) = *queued_position {
                format!("移出粘贴队列 (#{pos})")
            } else {
                "加入粘贴队列".into()
            },
        )
        .icon(gpui_kit::assets::IconName::ClipboardList)
        .on_click(move |event, window, cx| {
            menu_queue_action(ClipboardItemAction::TogglePasteQueue, event, window, cx)
        }),
        MenuItem::new("clipboard-menu-delete", "删除")
            .icon(MaterialIcon::Delete)
            .tone(MenuTone::Danger)
            .on_click(move |event, window, cx| {
                menu_delete_action(ClipboardItemAction::Delete, event, window, cx)
            }),
        MenuItem::separator(),
        MenuItem::new("clipboard-menu-categories", "来源分类").submenu(category_items),
        MenuItem::new("clipboard-menu-tags-sticky", "标签与便签")
            .icon(gpui_kit::assets::IconName::Tag)
            .submenu(extra_tools_items),
    ];
    if entry.kind == ClipboardKind::Image && *ocr_available {
        menu_items.insert(
            3,
            MenuItem::new("clipboard-menu-ocr", "识别文字")
                .icon(gpui_kit::assets::IconName::ScanText)
                .on_click(move |event, window, cx| {
                    menu_ocr_action(ClipboardItemAction::RecognizeText, event, window, cx)
                }),
        );
    }
    if entry.kind == ClipboardKind::Image {
        let save_idx = if *ocr_available { 4 } else { 3 };
        menu_items.insert(
            save_idx,
            MenuItem::new("clipboard-menu-save-image", "图片另存为…")
                .icon(MaterialIcon::Folder)
                .on_click(move |event, window, cx| {
                    menu_save_image_action(ClipboardItemAction::SaveImageAs, event, window, cx)
                }),
        );
        menu_items.insert(
            save_idx + 1,
            MenuItem::new("clipboard-menu-save-gallery", "保存到图库")
                .icon(MaterialIcon::Image)
                .on_click(move |event, window, cx| {
                    menu_save_gallery_action(ClipboardItemAction::SaveToGallery, event, window, cx)
                }),
        );
    }
    if !quick_actions.is_empty() {
        let quick_children = quick_actions
            .iter()
            .map(|detected| {
                let management = Rc::clone(on_management);
                let quick_action = detected.action;
                let label = match detected.preview.as_deref() {
                    Some(preview) if !preview.is_empty() => {
                        format!("{}  ·  {preview}", detected.label)
                    }
                    _ => detected.label.to_owned(),
                };
                MenuItem::new(format!("clipboard-menu-quick-{}", quick_action.id()), label)
                    .on_click(move |event, window, cx| {
                        management(
                            ClipboardItemAction::QuickAction(quick_action),
                            event,
                            window,
                            cx,
                        )
                    })
            })
            .collect::<Vec<_>>();
        menu_items.push(
            MenuItem::new("clipboard-menu-quick-actions", "快捷转换")
                .icon(MaterialIcon::DataObject)
                .submenu(quick_children),
        );
    }
    if crate::extensions::manual_actions::clipboard_context(entry).is_some() {
        let children = extension_actions
            .into_iter()
            .map(|action| {
                let management = Rc::clone(on_management);
                MenuItem::new(
                    format!(
                        "clipboard-extension-{}-{}",
                        action.package_id, action.handler_id
                    ),
                    action.title.clone(),
                )
                .on_click(move |event, window, cx| {
                    management(
                        ClipboardItemAction::RunExtension {
                            action: action.clone(),
                        },
                        event,
                        window,
                        cx,
                    )
                })
            })
            .collect::<Vec<_>>();
        if !children.is_empty() {
            menu_items.push(
                MenuItem::new("clipboard-menu-extension", "扩展处理")
                    .icon(MaterialIcon::ManageSearch)
                    .submenu(children),
            );
        }
    }
    menu_items
}

fn open_targets_button(
    _theme: Theme,
    index: usize,
    item_id: i64,
    targets: Vec<ClipboardOpenTarget>,
    handler: HistoryOpenHandler,
) -> AnyElement {
    let single_target_tooltip = targets.first().map(open_target_tooltip).unwrap_or("打开");
    let button = Button::new(("clipboard-open-target", item_id as u64))
        .ghost()
        .xsmall()
        .w(px(18.0))
        .h(px(18.0))
        .p_0()
        .debug_selector(move || format!("clipboard-open-target-{index}"))
        .tooltip(if targets.len() == 1 {
            single_target_tooltip
        } else {
            "选择并打开"
        })
        .accessibility_label(single_target_tooltip)
        .icon(Icon::new(MaterialIcon::OpenInNew).size(px(12.0)));
    if targets.len() == 1 {
        let target = targets[0].clone();
        button
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                handler(target.clone(), event, window, cx);
            })
            .into_any_element()
    } else {
        button
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _window, cx| {
                let theme = Theme::active(cx);
                targets.clone().into_iter().fold(
                    menu.min_w(px(180.0)).max_w(px(320.0)),
                    |menu, target| {
                        let handler = Rc::clone(&handler);
                        let label = format!(
                            "{}  {}",
                            open_target_menu_prefix(&target.kind),
                            compact_target_label(&target.value)
                        );
                        let icon = match target.kind {
                            ClipboardOpenTargetKind::Web => gpui_kit::assets::IconName::Link,
                            ClipboardOpenTargetKind::Directory => {
                                gpui_kit::assets::IconName::Folder
                            }
                            ClipboardOpenTargetKind::File => {
                                gpui_kit::assets::IconName::ExternalLink
                            }
                            ClipboardOpenTargetKind::RegistryKey => {
                                gpui_kit::assets::IconName::Settings
                            }
                            ClipboardOpenTargetKind::SystemTool => {
                                gpui_kit::assets::IconName::Terminal
                            }
                        };
                        menu.item(
                            context_menu_item(
                                theme,
                                "clipboard-open-target-menu-item",
                                label,
                                icon,
                                MenuTone::Normal,
                            )
                            .on_click(move |event, window, cx| {
                                cx.stop_propagation();
                                handler(target.clone(), event, window, cx);
                            }),
                        )
                    },
                )
            })
            .into_any_element()
    }
}

fn open_target_tooltip(target: &ClipboardOpenTarget) -> &'static str {
    match target.kind {
        ClipboardOpenTargetKind::RegistryKey => "跳转到注册表项",
        ClipboardOpenTargetKind::SystemTool => "运行系统工具",
        ClipboardOpenTargetKind::Directory => "打开目录",
        ClipboardOpenTargetKind::File => "在资源管理器中定位",
        ClipboardOpenTargetKind::Web => "打开链接",
    }
}
fn open_target_menu_prefix(kind: &ClipboardOpenTargetKind) -> &'static str {
    match kind {
        ClipboardOpenTargetKind::RegistryKey => "注册表",
        ClipboardOpenTargetKind::SystemTool => "系统工具",
        ClipboardOpenTargetKind::Directory => "目录",
        ClipboardOpenTargetKind::File => "文件",
        ClipboardOpenTargetKind::Web => "链接",
    }
}

fn compact_target_label(value: &str) -> String {
    const MAX_CHARS: usize = 42;
    let mut characters = value.chars();
    let prefix = characters.by_ref().take(MAX_CHARS).collect::<String>();
    if characters.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}
fn management_button(
    index: usize,
    item_id: i64,
    icon: impl gpui_kit::component::IconNamed + 'static,
    tooltip: &'static str,
    action: ClipboardItemAction,
    handler: HistoryManagementHandler,
    active: bool,
) -> impl IntoElement {
    let key = match &action {
        ClipboardItemAction::SmartPaste => "smart-paste",
        ClipboardItemAction::Edit => "edit",
        ClipboardItemAction::RestoreOriginalText => "restore-original",
        ClipboardItemAction::RecognizeText => "ocr",
        ClipboardItemAction::TogglePinned => "pin",
        ClipboardItemAction::ToggleFavorite => "favorite",
        ClipboardItemAction::Delete => "delete",
        ClipboardItemAction::TogglePasteQueue => "queue",
        ClipboardItemAction::ToggleMultiSelect => "multi-select",
        ClipboardItemAction::SelectMultiSelectRange => "multi-select-range",
        ClipboardItemAction::ToggleTag { .. } => "tag",
        ClipboardItemAction::OpenTagManager => "tag-manager",
        ClipboardItemAction::EditNote => "note",
        ClipboardItemAction::PinToScreen => "sticky",
        ClipboardItemAction::WordSplit => "word-split",
        ClipboardItemAction::SaveImageAs => "save-image",
        ClipboardItemAction::SaveToGallery => "save-gallery",
        ClipboardItemAction::QuickAction(_) => "quick-action",
        ClipboardItemAction::ToggleCategorySource { .. } => "category",
        ClipboardItemAction::RunExtension { .. } => "extension",
    };
    Button::new(gpui_kit::SharedString::from(format!(
        "clipboard-item-action-{item_id}-{key}"
    )))
    .debug_selector(move || format!("clipboard-item-action-{index}-{key}"))
    .ghost()
    .xsmall()
    .w(px(18.0))
    .h(px(18.0))
    .p_0()
    .selected(active)
    .accessibility_label(tooltip)
    .tooltip(tooltip)
    .icon(Icon::new(icon).size(px(12.0)))
    .on_click(move |event, window, cx| {
        cx.stop_propagation();
        handler(action.clone(), event, window, cx);
    })
}
fn state_icon(theme: Theme, icon: MaterialIcon, tooltip: &'static str) -> impl IntoElement {
    div()
        .id(gpui_kit::SharedString::from(format!(
            "clipboard-state-icon-{tooltip}"
        )))
        .debug_selector(move || format!("clipboard-state-{tooltip}"))
        .map(|indicator| {
            #[cfg(test)]
            let indicator = indicator.child(feedback_tests::paint_probe(tooltip));
            indicator
        })
        .size(px(16.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
        .child(Icon::new(icon).size(px(12.0)).text_color(theme.accent))
}

fn action_from_click(
    modifiers: gpui_kit::Modifiers,
    modifier_actions: ClipboardModifierActions,
) -> Option<ClipboardAction> {
    if modifiers.modified() {
        action_from_modifiers(modifiers, modifier_actions)
    } else {
        Some(ClipboardAction::OriginalPaste)
    }
}

pub(crate) fn color_swatch(
    theme: Theme,
    color: nxtools_clipboard::ParsedColor,
) -> impl IntoElement {
    let packed = ((u32::from(color.r)) << 24)
        | ((u32::from(color.g)) << 16)
        | ((u32::from(color.b)) << 8)
        | u32::from(color.a);
    let fill = gpui_kit::rgba(packed);
    let light_cell = gpui_kit::rgba(0xE4E4E7FF);
    let dark_cell = gpui_kit::rgba(0xA1A1AAFF);
    div()
        .debug_selector(|| "clipboard-color-swatch".into())
        .relative()
        .mt(px(2.0))
        .size(px(14.0))
        .flex_none()
        .rounded(px(RADIUS_CONTROL))
        .overflow_hidden()
        .border_1()
        .border_color(theme.border)
        .when(color.has_alpha(), |swatch| {
            swatch.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_wrap()
                    .child(div().size(px(6.0)).bg(light_cell))
                    .child(div().size(px(6.0)).bg(dark_cell))
                    .child(div().size(px(6.0)).bg(dark_cell))
                    .child(div().size(px(6.0)).bg(light_cell)),
            )
        })
        .child(div().absolute().inset_0().bg(fill))
}

#[allow(clippy::too_many_arguments)]
fn text_content(
    theme: Theme,
    entry: &ClipboardItem,
    character_count: Option<usize>,
    search_snippet: Option<nxtools_clipboard::SearchSnippet>,
    html_preview: Option<nxtools_clipboard::ParsedHtmlPreview>,
    effective_card_bg: gpui_kit::Hsla,
    show_inline_metric: bool,
    maximum_height: f32,
    selected: bool,
    group: String,
) -> gpui_kit::AnyElement {
    let character_count = character_count.unwrap_or_else(|| entry.text.chars().count());
    let parsed_color = (character_count <= 96)
        .then(|| nxtools_clipboard::parse_color_literal(&entry.text))
        .flatten();
    let body: gpui_kit::AnyElement = if let Some(snippet) =
        search_snippet.filter(|s| !s.highlight_ranges.is_empty())
    {
        let highlight = gpui_kit::HighlightStyle {
            color: Some(theme.accent_text.into()),
            background_color: Some(theme.accent_soft.into()),
            font_weight: Some(gpui_kit::FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let styled = gpui_kit::StyledText::new(snippet.snippet).with_highlights(
            snippet
                .highlight_ranges
                .into_iter()
                .map(move |range| (range, highlight)),
        );
        div()
            .debug_selector(|| "clipboard-history-search-snippet".into())
            .w_full()
            .min_w_0()
            .max_h(px(maximum_height))
            .overflow_hidden()
            .text_size(px(TEXT_BODY))
            .line_height(px(LINE_HEIGHT_BODY))
            .whitespace_normal()
            .text_color(theme.text)
            .child(styled)
            .into_any_element()
    } else if let Some(parsed_html) = html_preview.filter(|p| p.has_rich_formatting) {
        let styled =
            super::html_preview::render_adaptive_html_text(&parsed_html, effective_card_bg, theme);
        div()
            .debug_selector(|| "clipboard-history-html-preview".into())
            .w_full()
            .min_w_0()
            .max_h(px(maximum_height))
            .overflow_hidden()
            .text_size(px(TEXT_BODY))
            .line_height(px(LINE_HEIGHT_BODY))
            .whitespace_normal()
            .text_color(theme.text)
            .child(styled)
            .into_any_element()
    } else {
        let source: String = entry
            .text
            .chars()
            .take(nxtools_clipboard::CLIPBOARD_SUMMARY_CHARACTERS)
            .collect();
        HistoryText {
            id: entry.id,
            source,
            maximum_height,
            selected,
            group,
        }
        .into_any_element()
    };
    div()
        .debug_selector(|| "clipboard-history-content".into())
        .min_w_0()
        .min_h(px(TEXT_CONTENT_HEIGHT.min(maximum_height)))
        .max_h(px(maximum_height))
        .flex_shrink_0()
        .overflow_hidden()
        .flex()
        .items_start()
        .gap(px(8.0))
        .when_some(parsed_color, |row, color| {
            row.child(color_swatch(theme, color))
        })
        .child(div().min_w_0().flex_1().overflow_hidden().child(body))
        .when(show_inline_metric, |row| {
            row.child(metric_chip(theme, format!("{character_count} 字符")))
        })
        .into_any_element()
}

#[cfg(test)]
thread_local! {
    pub(super) static RENDERED_MARKDOWN: std::cell::RefCell<std::collections::HashMap<i64, gpui_kit::WeakEntity<super::markdown_document::MarkdownDocument>>> = std::cell::RefCell::default();
}
/// Scoped to the mounted virtual row, never a full-payload cache.
struct HistoryMarkdown {
    source: String,
    state: Option<Entity<super::markdown_document::MarkdownDocument>>,
}
impl HistoryMarkdown {
    fn new(source: String, window: &mut Window, cx: &mut gpui_kit::Context<Self>) -> Self {
        let state = super::markdown_document::document(
            &source,
            super::markdown_document::automatic_mode(&source),
            window,
            cx,
        );
        Self { source, state }
    }
}

#[derive(gpui_kit::IntoElement)]
struct HistoryText {
    id: i64,
    source: String,
    maximum_height: f32,
    selected: bool,
    group: String,
}
impl RenderOnce for HistoryText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let source = self.source;
        let cache = window.use_keyed_state(
            SharedString::from(format!("clipboard-row-markdown-{}", self.id)),
            cx,
            |window, cx| HistoryMarkdown::new(source.clone(), window, cx),
        );
        if cache.read(cx).source != source {
            cache.update(cx, |cached, cx| {
                *cached = HistoryMarkdown::new(source.clone(), window, cx)
            });
        }
        let state = cache.read(cx).state.clone();
        let maximum_height = self.maximum_height;
        let selected = self.selected;
        let group = self.group;
        #[cfg(test)]
        if let Some(state) = &state {
            RENDERED_MARKDOWN.with_borrow_mut(|rows| {
                rows.retain(|_, state| state.upgrade().is_some());
                rows.insert(self.id, state.downgrade());
            });
        }
        match state {
            Some(state) => div()
                .debug_selector(|| "clipboard-history-markdown".into())
                .w_full()
                .relative()
                .max_h(px(maximum_height))
                .overflow_hidden()
                .child(state.clone())
                .when(finish_enabled(), |body| {
                    body.child(body_feather(state.clone(), selected, group, cx))
                })
                .into_any_element(),
            None => Label::new(source).text_sm().truncate().into_any_element(),
        }
    }
}

pub(super) const BODY_FEATHER_HEIGHT: f32 = 20.0;
const FROSTED_BODY_FEATHER_ALPHA: f32 = 0.92;

fn effective_card_background(theme: Theme, card_fill: gpui_kit::Rgba, cx: &App) -> gpui_kit::Hsla {
    if theme.canvas.a == 0.0 {
        crate::theme::material::frosted_card_surface(card_fill, cx).into()
    } else {
        theme.surface_on_canvas(card_fill).into()
    }
}

fn feather_color(theme: Theme, card_fill: gpui_kit::Rgba, cx: &App) -> gpui_kit::Rgba {
    if theme.canvas.a == 0.0 {
        let mut blended = crate::theme::material::frosted_card_surface(card_fill, cx);
        blended.a = FROSTED_BODY_FEATHER_ALPHA;
        blended
    } else {
        theme.surface_on_canvas(card_fill)
    }
}

fn body_feather(
    document: Entity<super::markdown_document::MarkdownDocument>,
    selected: bool,
    group: String,
    cx: &App,
) -> impl IntoElement {
    let kit = gpui_kit::component::Theme::global(cx);
    let theme = Theme::active(cx);
    let surface = Theme::active(cx).surface;
    let selected_background = if kit.list.active_highlight {
        kit.colors.list_active
    } else {
        kit.colors.accent
    };
    let normal = feather_color(
        theme,
        if selected {
            selected_background.to_rgb()
        } else {
            surface
        },
        cx,
    );
    let hovered = if selected {
        normal
    } else {
        feather_color(theme, kit.tokens.list_hover.to_rgb(), cx)
    };
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .w_full()
        .h(px(BODY_FEATHER_HEIGHT))
        .text_color(normal)
        .group_hover(group, move |style| style.text_color(hovered))
        .child(
            gpui_kit::canvas(
                move |bounds, _, cx| {
                    document.read(cx).bounds().bottom() > bounds.bottom() + px(0.5)
                },
                move |bounds, clipped, window, _| {
                    if clipped {
                        let color = window.text_style().color;
                        window.paint_quad(gpui_kit::fill(
                            bounds,
                            gpui_kit::linear_gradient(
                                180.0,
                                gpui_kit::linear_color_stop(color.opacity(0.0), 0.0),
                                gpui_kit::linear_color_stop(color, 1.0),
                            ),
                        ));
                    }
                },
            )
            .size_full(),
        )
}

fn files_content(
    theme: Theme,
    entry: &ClipboardItem,
    show_inline_metric: bool,
) -> gpui_kit::AnyElement {
    if entry.file_paths.len() <= 1 {
        let preview = entry
            .file_paths
            .first()
            .map(|path| {
                PathBuf::from(path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone())
            })
            .unwrap_or_default();
        return div()
            .debug_selector(|| "clipboard-history-content".into())
            .min_w_0()
            .h(px(TEXT_CONTENT_HEIGHT))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(Label::new(preview).min_w_0().flex_1().text_sm().truncate())
            .when(show_inline_metric, |row| {
                row.child(metric_chip(theme, format!("{} 项", entry.file_paths.len())))
            })
            .into_any_element();
    }

    let total = entry.file_paths.len();
    let rows = entry.file_paths.iter().take(3).map(|raw_path| {
        let path = PathBuf::from(raw_path);
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| raw_path.clone());
        let icon = if path.is_dir() {
            MaterialIcon::Folder
        } else {
            MaterialIcon::DataObject
        };
        div()
            .min_w_0()
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                Icon::new(icon)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_secondary),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_BODY))
                            .line_height(px(16.0))
                            .text_color(theme.text)
                            .child(file_name),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_META))
                            .line_height(px(14.0))
                            .text_color(theme.text_muted)
                            .child(raw_path.clone()),
                    ),
            )
    });

    div()
        .debug_selector(|| "clipboard-history-content".into())
        .min_w_0()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .children(rows)
        .when(total > 3 || show_inline_metric, |col| {
            col.child(
                div()
                    .text_size(px(TEXT_META))
                    .text_color(theme.text_muted)
                    .child(if total > 3 {
                        format!("共 {total} 个文件（另有 {} 项）", total - 3)
                    } else {
                        format!("共 {total} 个文件")
                    }),
            )
        })
        .into_any_element()
}

fn image_content(
    theme: Theme,
    entry: &ClipboardItem,
    available_image_width: f32,
    list_image: Option<PathBuf>,
) -> gpui_kit::AnyElement {
    let preview_height =
        image_list_preview_height(entry.image_width, entry.image_height, available_image_width);
    let image_path = list_image.unwrap_or_else(|| PathBuf::from(&entry.image_path));
    let image_exists = !image_path.as_os_str().is_empty();
    div()
        .w_full()
        .h(px(preview_height + 8.0))
        .p(px(4.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(theme.image_well)
        .flex()
        .items_center()
        .justify_center()
        .when(image_exists, |preview| {
            preview.child(
                img(image_path)
                    .w_full()
                    .h_full()
                    .object_fit(ObjectFit::Contain),
            )
        })
        .when(!image_exists, |preview| {
            preview.child(
                div()
                    .text_size(px(TEXT_BODY))
                    .line_height(px(LINE_HEIGHT_BODY))
                    .text_color(theme.text_secondary)
                    .child("图片文件已失效"),
            )
        })
        .into_any_element()
}

struct ReorderDragGhost {
    label: String,
    theme: Theme,
}

impl gpui_kit::Render for ReorderDragGhost {
    fn render(
        &mut self,
        _window: &mut Window,
        _cx: &mut gpui_kit::Context<Self>,
    ) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .max_w(px(220.0))
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(self.theme.accent)
            .bg(self.theme.surface_raised)
            .shadow_md()
            .text_size(px(TEXT_META))
            .text_color(self.theme.text)
            .truncate()
            .child(self.label.clone())
    }
}

fn source_icon(
    theme: Theme,
    source: String,
    process_icon_path: String,
    index: usize,
    item_id: i64,
    kind: ClipboardKind,
    color: Option<[u8; 3]>,
) -> impl IntoElement {
    let icon = if process_icon_path.is_empty() {
        Icon::new(match kind {
            ClipboardKind::Text => MaterialIcon::TextFields,
            ClipboardKind::Image => MaterialIcon::Image,
            ClipboardKind::Files => MaterialIcon::Folder,
        })
        .size(px(16.0))
        .text_color(theme.text_secondary)
        .into_any_element()
    } else {
        img(PathBuf::from(process_icon_path))
            .size(px(16.0))
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    };
    let tooltip_source = source.clone();
    div()
        .id(("clipboard-source", item_id as u64))
        .debug_selector(move || format!("clipboard-source-{index}"))
        .flex_1()
        .min_w_0()
        .h(px(METADATA_HEIGHT))
        .flex()
        .items_center()
        .gap(px(4.0))
        .overflow_hidden()
        .tooltip(move |window, cx| Tooltip::new(tooltip_source.clone()).build(window, cx))
        .child(SourceIconTint {
            color,
            content: div()
                .size_full()
                .flex()
                .items_center()
                .gap(px(4.0))
                .px_1()
                .child(div().size(px(16.0)).flex_none().child(icon))
                .child(
                    div()
                        .debug_selector(move || format!("clipboard-source-name-{index}"))
                        .min_w_0()
                        .flex_1()
                        .child(
                            Label::new(source)
                                .text_xs()
                                .text_color(theme.text_secondary)
                                .truncate(),
                        ),
                )
                .into_any_element(),
        })
}

#[derive(gpui_kit::IntoElement)]
struct SourceIconTint {
    color: Option<[u8; 3]>,
    content: AnyElement,
}
impl RenderOnce for SourceIconTint {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self
            .color
            .map(|[r, g, b]| {
                gpui_kit::rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
                    .opacity(0.36)
            })
            .unwrap_or_else(|| {
                gpui_kit::component::Theme::global(cx)
                    .colors
                    .muted_foreground
                    .to_rgb()
                    .opacity(0.22)
            });
        div()
            .w_full()
            .h(px(METADATA_HEIGHT))
            .rounded_sm()
            .overflow_hidden()
            .bg(gpui_kit::linear_gradient(
                90.0,
                gpui_kit::linear_color_stop(color, 0.0),
                gpui_kit::linear_color_stop(color.opacity(0.0), 1.0),
            ))
            .child(self.content)
    }
}

fn usage_badge(theme: Theme, text: String) -> impl IntoElement {
    Label::new(text)
        .text_xs()
        .text_color(theme.text_muted)
        .flex_none()
        .whitespace_nowrap()
        .min_w(px(20.0))
        .truncate()
}

fn time_label(theme: Theme, text: String) -> impl IntoElement {
    Label::new(text)
        .text_xs()
        .text_color(theme.text_muted)
        .flex_none()
        .whitespace_nowrap()
        .max_w(px(92.0))
        .px_1()
        .truncate()
}

fn metric_chip(_theme: Theme, text: String) -> impl IntoElement {
    Label::new(text).text_xs()
}

pub(super) fn row_card_height(entry: &ClipboardItem, available_image_width: f32) -> f32 {
    if entry.kind == ClipboardKind::Image {
        image_list_preview_height(entry.image_width, entry.image_height, available_image_width)
            + IMAGE_ROW_CHROME_HEIGHT
    } else if entry.kind == ClipboardKind::Text {
        // Only a fallback for rows not measured by ListState yet, never a rendered size.
        TEXT_ROW_HEIGHT
    } else {
        TEXT_ROW_HEIGHT
    }
}

fn image_list_preview_height(width: u32, height: u32, available_width: f32) -> f32 {
    image_preview_height_with_cap(width, height, available_width, IMAGE_LIST_MAX_HEIGHT)
}
#[cfg(test)]
fn image_preview_height(width: u32, height: u32, available_width: f32) -> f32 {
    image_preview_height_with_cap(width, height, available_width, IMAGE_PREVIEW_MAX_HEIGHT)
}

fn image_preview_height_with_cap(
    width: u32,
    height: u32,
    available_width: f32,
    max_height: f32,
) -> f32 {
    if width == 0 || height == 0 || available_width <= 0.0 {
        return IMAGE_PREVIEW_FALLBACK_HEIGHT.min(max_height);
    }
    let scale = 1.0_f32
        .min(available_width / width as f32)
        .min(max_height / height as f32);
    (height as f32 * scale).max(1.0)
}

pub(super) fn relative_time(timestamp_ms: i64) -> String {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(timestamp_ms);
    let seconds = now_ms.saturating_sub(timestamp_ms).max(0) / 1_000;
    match seconds {
        0..=59 => "刚刚".into(),
        60..=3_599 => format!("{} 分钟前", seconds / 60),
        3_600..=86_399 => format!("{} 小时前", seconds / 3_600),
        _ => format!("{} 天前", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_metrics_keep_large_preview_and_compact_list_caps_separate() {
        assert_eq!(IMAGE_PREVIEW_MAX_HEIGHT, 270.0);
        assert_eq!(IMAGE_LIST_MAX_HEIGHT, 144.0);
        assert_eq!(image_preview_height(1_000, 2_000, 246.0), 270.0);
        assert_eq!(image_list_preview_height(1_000, 2_000, 246.0), 144.0);
    }

    #[test]
    fn row_metrics_match_the_reference_panel() {
        assert_eq!(TEXT_ROW_HEIGHT, 62.0);
        assert_eq!(ROW_GAP, 8.0);
        assert_eq!(IMAGE_ROW_CHROME_HEIGHT, 46.0);
    }

    #[test]
    fn image_preview_preserves_aspect_ratio_without_upscaling() {
        assert!((image_preview_height(270, 33, 246.0) - 30.07).abs() < 0.01);
        assert_eq!(image_preview_height(100, 120, 246.0), 120.0);
        assert_eq!(image_preview_height(1_000, 2_000, 246.0), 270.0);
        assert!((image_preview_height(1_000, 10, 246.0) - 2.46).abs() < 0.01);
        assert_eq!(image_preview_height(100, 120, 186.0), 120.0);
        assert_eq!(image_preview_height(100, 120, 506.0), 120.0);
        assert_eq!(image_preview_height(900, 1_800, 186.0), 270.0);
    }

    #[test]
    fn history_text_retains_only_compact_minimum_not_fixed_multiline_height() {
        assert_eq!(TEXT_CONTENT_HEIGHT, 24.0);
        assert_eq!(TEXT_ROW_HEIGHT, 62.0);
    }

    #[test]
    fn history_rows_keep_multiple_hover_actions() {
        let source = include_str!("history.rs");
        let row = source
            .split("pub fn history_row(")
            .nth(1)
            .and_then(|source| source.split("fn open_targets_button(").next())
            .expect("history row implementation");
        assert!(row.contains("open_targets_button("));
        assert!(row.contains("management_button("));
    }
    #[test]
    fn history_rows_keep_official_states_with_requested_cell_separation() {
        // User requests separate bordered cells; official selected/hover states remain.
        let source = include_str!("history.rs");
        let row = source
            .split("pub fn history_row(")
            .nth(1)
            .and_then(|source| source.split("fn open_targets_button(").next())
            .expect("production row");
        assert!(row.contains("ListItem::new("));
        assert!(row.contains(".selected(selected)"));
        assert!(!row.contains("compact_result_row("));
        let source = include_str!("history.rs");
        for function in ["fn image_content(", "fn time_label(", "fn metric_chip("] {
            let body = source
                .split(function)
                .nth(1)
                .and_then(|source| source.split("\n}").next())
                .expect("visual helper source");
            assert!(
                !body.contains(".border_1()"),
                "{function} should not add a nested outline"
            );
        }
    }
}

#[cfg(test)]
#[path = "history_menu_tests.rs"]
mod menu_tests;

#[cfg(test)]
#[path = "history_feedback_tests.rs"]
mod feedback_tests;
