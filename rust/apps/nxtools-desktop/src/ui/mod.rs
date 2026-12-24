mod capture_controls;
pub(crate) mod components;
mod efficiency;
mod extension_feedback;
#[cfg(debug_assertions)]
pub(crate) mod final_gallery;
mod floating_toolbar;
mod heat_scrollbar;
mod history;
mod history_filters;
mod html_preview;
mod icon_colors;
pub(crate) mod image_release;
mod info_row;
pub(crate) mod markdown_document;
mod markdown_edit;
pub(crate) mod material;
pub(crate) mod materials;
pub(crate) mod metrics;
pub(crate) mod monitor_placement;
pub(crate) mod motion;
#[cfg(debug_assertions)]
pub(crate) mod native_acceptance;
pub(crate) mod ocr_overlay;
mod panel_group3;
pub(crate) mod popup_surface;
mod preview;
pub(crate) mod preview_image;
mod preview_text;
pub(crate) mod queue_capsule;
pub(crate) mod quick_paste;
mod reorder;
mod search_input;
mod smart_paste;
mod smooth_scroll;
pub(crate) mod sticky_note;
mod summary_targets;
mod tab_bar;
mod tags_panel;
pub(crate) mod typography;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::EntityInputHandler as _;
use gpui_kit::component::Icon;
use gpui_kit::component::WindowExt;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle};
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::input::{
    InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupButton,
};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::tab::Tab;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Selectable, Sizable};
use gpui_kit::{
    App, AppContext, Bounds, Context, Div, Entity, Focusable, KeystrokeEvent, ListAlignment,
    ListState, MouseButton, Pixels, Point, Render, ScrollHandle, Subscription, WeakEntity, Window,
    div, list, point, prelude::*, px, size,
};
use nxtools_clipboard::{
    BUILTIN_ALL_CATEGORY_ID, ClipboardAction, ClipboardCategory, ClipboardCategoryKind,
    ClipboardHistoryError, ClipboardHistoryPage, ClipboardItem, ClipboardKind, ClipboardPageCursor,
    ClipboardSearchScope,
};
use nxtools_core::{ClipboardClickAction, ClipboardClickModifier, ClipboardModifierActions};
use nxtools_protocol::{ClipboardPanelRequest, PlatformCommandResult};
use tracing::{error, info, warn};
use unicode_width::UnicodeWidthStr;

use crate::clipboard::ClipboardApplication;
use crate::icons::MaterialIcon;
use crate::popup_lifecycle::PopupCloseReason;
use crate::theme::Theme;
use crate::ui::components::action::focused_action;
use crate::ui::components::menu::{MenuTone, context_menu_item, context_menu_shell};
use crate::ui::components::state::progress_state;
use crate::ui::metrics::{
    CONTROL_HEIGHT_ACTION, CONTROL_HEIGHT_INPUT, GROUP_HEADER_HEIGHT,
    NOTIFICATION_META_BLOCK_HEIGHT, RADIUS_CONTROL,
};
use crate::ui::typography::{LINE_HEIGHT_BODY, TEXT_BODY, TEXT_META};
use history::{
    CategorySourceMenu, CategorySourceOption, ClipboardItemAction, HistoryMenuContext,
    HistoryRowHandlers, TagMenuOption, history_row,
};
pub(crate) use preview::{
    ClipboardPreview, PREVIEW_APPEAR_DURATION, PreviewLayout, preview_layout_with_image_mode,
    preview_media_surface, preview_shell,
};

const CATEGORY_GAP: f32 = 4.0;
const CATEGORY_ICON_WIDTH: f32 = 12.0;
const CATEGORY_ICON_TEXT_GAP: f32 = 4.0;
const CATEGORY_HORIZONTAL_PADDING: f32 = 16.0;
const CATEGORY_TEXT_CELL_WIDTH: f32 = 7.0;
const PANEL_CONTENT_INSET: f32 = 8.0;
const CATEGORY_EDITOR_TOP: f32 = 104.0;
const CATEGORY_EDITOR_HEIGHT: f32 = 244.0;
const CATEGORY_EDITOR_SOURCE_LIST_HEIGHT: f32 = 72.0;
// 180 ms lost the race against the OS returning focus to the summoning
// app after a hotkey summon: the foreground-changed dismissal fired before
// the user could move the mouse in, so the panel opened and instantly hid.
const POPUP_OPEN_GRACE: Duration = Duration::from_millis(900);
const HISTORY_PAGE_PREFETCH_ITEMS: usize = 8;
const CLIPBOARD_ACTION_TIMEOUT: Duration = Duration::from_secs(12);
// Up to five 20px actions plus four 4px gaps, with 4px leading clearance.
pub(crate) const HOVER_ACTION_RAIL_WIDTH: f32 = 140.0;
const IMAGE_RESOURCE_CACHE_CAPACITY: usize = 96;
const CLIPBOARD_SEARCH_DEBOUNCE: Duration = Duration::from_millis(100);
const HISTORY_PAGE_SIZE: usize = 80;
const HISTORY_WINDOW_SIZE: usize = HISTORY_PAGE_SIZE * 4;
fn schedule_entity_update<T, F>(entity: WeakEntity<T>, update: F, cx: &mut App)
where
    T: 'static,
    F: FnOnce(&mut T, &mut Context<T>) + 'static,
{
    cx.defer(move |cx| {
        let _ = entity.update(cx, update);
    });
}

fn panel_list_width(viewport_width: f32) -> f32 {
    (viewport_width - PANEL_CONTENT_INSET * 2.0).max(28.0)
}

fn source_process_names_from_entries(entries: &[ClipboardItem]) -> Vec<String> {
    let mut names = HashMap::new();
    for entry in entries {
        let source = entry.source.process_name.trim();
        if !source.is_empty() {
            names
                .entry(source.to_lowercase())
                .or_insert_with(|| source.to_owned());
        }
    }
    let mut names = names.into_values().collect::<Vec<_>>();
    names.sort_by_key(|source| source.to_lowercase());
    names
}

fn next_clipboard_selection(current: Option<usize>, delta: isize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let Some(current) = current else {
        return Some(if delta < 0 { count - 1 } else { 0 });
    };
    Some((current as isize + delta).rem_euclid(count as isize) as usize)
}

fn clipboard_search_is_current(
    captured_generation: u64,
    current_generation: u64,
    captured_query: &str,
    current_query: &str,
) -> bool {
    captured_generation == current_generation && captured_query == current_query
}
#[allow(clippy::too_many_arguments)]
fn clipboard_query_state_is_current(
    captured_generation: u64,
    current_generation: u64,
    captured_query: &str,
    current_query: &str,
    captured_category: &str,
    current_category: &str,
    captured_scope: ClipboardSearchScope,
    current_scope: ClipboardSearchScope,
) -> bool {
    captured_generation == current_generation
        && captured_query == current_query
        && captured_category == current_category
        && captured_scope == current_scope
}

fn inset_panel_section<T: gpui_kit::Styled>(section: T) -> T {
    section.mx(px(PANEL_CONTENT_INSET))
}

fn panel_resize_hitbox(handle: Div) -> Div {
    handle.absolute().right_0().bottom_0().size(px(16.0))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PanelStatus {
    Ready(String),
    Notice(String),
    Pending(&'static str),
    Error(String),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipboardPageRequest {
    Replace,
    Append,
    Prepend,
}

#[derive(Debug, Clone)]
struct CategoryEditorState {
    category_id: Option<String>,
    selected_sources: HashSet<String>,
}

#[derive(Debug)]
struct BoundedImageResourceCache {
    capacity: usize,
    entries: HashSet<PathBuf>,
    recency: VecDeque<PathBuf>,
}

impl BoundedImageResourceCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: HashSet::new(),
            recency: VecDeque::new(),
        }
    }

    fn touch(&mut self, path: &Path) -> Option<PathBuf> {
        if path.as_os_str().is_empty() {
            return None;
        }
        if self.entries.contains(path) {
            if let Some(index) = self.recency.iter().position(|entry| entry == path) {
                self.recency.remove(index);
            }
            self.recency.push_back(path.to_path_buf());
            return None;
        }

        let path = path.to_path_buf();
        self.entries.insert(path.clone());
        self.recency.push_back(path);
        if self.entries.len() <= self.capacity {
            return None;
        }

        let evicted = self.recency.pop_front()?;
        self.entries.remove(&evicted);
        Some(evicted)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Clone)]
struct CategoryDrag {
    category: ClipboardCategory,
    position: Point<Pixels>,
}

impl CategoryDrag {
    fn at(mut self, position: Point<Pixels>) -> Self {
        self.position = position;
        self
    }
}

impl Render for CategoryDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::active(cx);
        div()
            .pl(self.position.x - px(36.0))
            .pt(self.position.y - px(13.0))
            .child(
                div()
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(RADIUS_CONTROL))
                    .border_1()
                    .border_color(theme.border_active)
                    .bg(theme.surface_raised)
                    .shadow_md()
                    .text_size(px(TEXT_META))
                    .text_color(theme.accent_text)
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(Icon::new(category_icon(self.category.kind)).size(px(12.0)))
                    .child(self.category.name.clone()),
            )
    }
}

fn category_icon(kind: ClipboardCategoryKind) -> MaterialIcon {
    match kind {
        ClipboardCategoryKind::All => MaterialIcon::Dashboard,
        ClipboardCategoryKind::Favorite => MaterialIcon::Star,
        ClipboardCategoryKind::Text => MaterialIcon::TextFields,
        ClipboardCategoryKind::Image => MaterialIcon::Image,
        ClipboardCategoryKind::Files | ClipboardCategoryKind::Custom => MaterialIcon::Folder,
    }
}

impl PanelStatus {
    fn label(&self) -> &str {
        match self {
            Self::Ready(label) | Self::Notice(label) | Self::Error(label) => label,
            Self::Pending(label) => label,
        }
    }

    #[cfg(test)]
    fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    #[cfg(test)]
    fn should_render(&self) -> bool {
        !matches!(self, Self::Ready(_))
    }
}

#[cfg(all(windows, not(test)))]
pub(crate) fn native_window_handle(window: &Window) -> Option<i64> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as i64),
        _ => None,
    }
}

#[cfg(any(not(windows), test))]
pub(crate) fn native_window_handle(_window: &Window) -> Option<i64> {
    None
}

#[derive(Clone, Default)]
pub(crate) struct ClipboardPanelPrefs {
    pub(crate) preview_trigger: nxtools_core::ClipboardPreviewTrigger,
    pub(crate) number_key_scope: nxtools_core::ClipboardNumberKeyScope,
    pub(crate) pinned_cleanup_rules: Vec<nxtools_core::ClipboardCleanupRule>,
    pub(crate) edge_hide_disabled_processes: HashSet<String>,
    pub(crate) ui_prefs: nxtools_core::ClipboardUiPreferences,
}

impl ClipboardPanelPrefs {
    pub(crate) fn from_settings(settings: &nxtools_core::ClipboardSettings) -> Self {
        Self {
            preview_trigger: settings.preview_trigger,
            number_key_scope: settings.number_key_scope,
            pinned_cleanup_rules: settings
                .cleanup_rules
                .iter()
                .filter(|rule| rule.enabled && rule.show_in_menu && rule.is_valid())
                .cloned()
                .collect(),
            edge_hide_disabled_processes: settings
                .app_rules
                .iter()
                .filter(|rule| rule.disable_edge_hide)
                .map(|rule| nxtools_core::normalize_process_stem(&rule.process))
                .filter(|stem| !stem.is_empty())
                .collect(),
            ui_prefs: settings.ui_prefs.clone(),
        }
    }

    pub(crate) fn is_edge_hide_disabled_for(&self, process_name: &str) -> bool {
        let stem = nxtools_core::normalize_process_stem(process_name);
        !stem.is_empty() && self.edge_hide_disabled_processes.contains(&stem)
    }
}

pub(crate) struct ClipboardPanel {
    theme: Theme,
    history_worker: crate::clipboard_worker::ClipboardCaptureWorkerHandle,
    application: WeakEntity<ClipboardApplication>,
    session_id: uuid::Uuid,
    target: nxtools_protocol::ForegroundContext,
    entries: Rc<RefCell<Vec<ClipboardItem>>>,
    window_start_offset: usize,
    next_page_cursor: Option<ClipboardPageCursor>,
    // Row metadata shared with each frame's list closure; writers go through `Rc::make_mut`.
    summary_counts: Rc<HashMap<i64, usize>>,
    search_snippets: Rc<HashMap<i64, nxtools_clipboard::SearchSnippet>>,
    tags: Rc<Vec<nxtools_clipboard::ClipboardTag>>,
    item_tags: Rc<HashMap<i64, Vec<nxtools_clipboard::ClipboardTag>>>,
    item_notes: Rc<HashMap<i64, String>>,
    edited_overlay_items: Rc<HashSet<i64>>,
    hovered_item_id: Option<i64>,
    pointer_inside_panel: bool,
    panel_prefs: ClipboardPanelPrefs,
    tag_manager_open: bool,
    tag_create_open: bool,
    tag_search_input: Entity<InputState>,
    tag_name_input: Entity<InputState>,
    tag_selected_color: String,
    search_expanded: bool,
    note_editor_item_id: Option<i64>,
    note_editor_input: Entity<TextareaState>,
    full_item_request: Option<uuid::Uuid>,
    smart_paste: Option<smart_paste::SmartPaste>,
    capture_pause: crate::clipboard::CapturePauseSnapshot,
    ocr_available: bool,
    active_ocr_operation: Option<uuid::Uuid>,
    open_targets: Rc<HashMap<i64, Vec<nxtools_clipboard::ClipboardOpenTarget>>>,
    open_targets_pending: bool,
    paste_queue: crate::clipboard::paste_queue::PasteQueueSnapshot,
    multi_select: crate::clipboard::multi_select::MultiSelectState,
    total_entries: usize,
    has_more_entries: bool,
    page_request_pending: bool,
    status: PanelStatus,
    notification_source: gpui_kit::AnyWindowHandle,
    pending_action: Option<(uuid::Uuid, ClipboardAction, i64)>,
    pending_action_started_at: Option<(uuid::Uuid, Instant)>,
    is_open: bool,
    fixed_display: bool,
    hide_suppressed_until: Instant,
    last_observed_size: gpui_kit::Size<Pixels>,
    last_observed_origin: Point<Pixels>,
    size_tracking_enabled: bool,
    categories: Vec<ClipboardCategory>,
    source_process_names: Vec<String>,
    category_editor: Option<CategoryEditorState>,
    active_category_id: String,
    category_scroll: ScrollHandle,
    category_tab_focus: HashMap<String, gpui_kit::FocusHandle>,
    category_sources: Rc<HashMap<String, HashSet<String>>>,
    category_request_generation: u64,
    modifier_actions: ClipboardModifierActions,
    text_card_max_height: u32,
    active_modifier_action: Option<(ClipboardClickModifier, ClipboardClickAction)>,
    suppressed_summon_modifiers: Rc<std::cell::Cell<gpui_kit::Modifiers>>,
    list_scroll: ListState,
    preview_motion_anchor: Rc<std::cell::Cell<Option<Point<Pixels>>>>,
    scroll_hover_recovery: Rc<std::cell::Cell<bool>>,
    image_resource_cache: Rc<RefCell<BoundedImageResourceCache>>,
    list_thumbnails: Rc<HashMap<String, Option<PathBuf>>>,
    thumbnail_pending: HashSet<String>,
    thumbnail_batch_pending: bool,
    source_icon_colors: Rc<HashMap<String, Option<[u8; 3]>>>,
    icon_colors_pending: bool,
    list_is_scrolled: bool,
    list_width: f32,
    focus_scope: gpui_kit::FocusHandle,
    search_input: Entity<InputState>,
    search_scope: ClipboardSearchScope,
    history_filters: history_filters::HistoryFilters,
    armed_number_key: Option<efficiency::ArmedNumberKey>,
    last_shortcut_rejection: Option<(&'static str, Instant)>,
    selected_entry_index: Option<usize>,
    query_dispatch_generation: u64,
    search_pending: bool,
    query_error: Option<String>,
    edit_input: Entity<TextareaState>,
    edit_rich: Entity<markdown_editor::BlockEditorState>,
    edit_original: String,
    edit_rich_baseline: String,
    edit_source_mode: bool,
    edit_rich_source: String,
    edit_generation: u64,
    edit_save_pending: Option<uuid::Uuid>,
    category_name_input: Entity<InputState>,
    editing_item_id: Option<i64>,
    last_deleted_item_id: Option<i64>,
    dialog_owned_keystroke: bool,
    extension_feedback: HashMap<i64, Entity<extension_feedback::InlineExtensionFeedback>>,
    // Group 3: responsive dual-layer nav, dual-pane split, heat scrollbar, floating toolbar,
    // smooth scroll, 160ms hover info row, drag reorder, HTML contrast previews & materials.
    active_view_tab: tab_bar::ClipboardViewTab,
    previous_view_tab_index: usize,
    sidebar_collapsed: bool,
    active_split_pane: tab_bar::ClipboardViewTab,
    split_divider_drag: Option<panel_group3::SplitDividerDrag>,
    split_container_bounds: Bounds<Pixels>,
    info_row_state: info_row::InfoRowState,
    reorder_state: reorder::ReorderPreviewState,
    list_smooth_scroll: smooth_scroll::SmoothScroll,
    horizontal_scroll: ScrollHandle,
    materials: materials::MaterialsState,
    use_counts: Rc<HashMap<i64, u32>>,
    html_format_ids: Rc<HashSet<i64>>,
    html_previews: Rc<HashMap<i64, Option<nxtools_clipboard::ParsedHtmlPreview>>>,
    html_preview_pending: HashSet<i64>,
    heat_map: heat_scrollbar::ListHeatmap,
    heat_scrollbar: heat_scrollbar::HeatScrollbarState,
    floating_toolbar_bottom: f32,
    floating_toolbar_drag: Option<floating_toolbar::FloatingToolbarDrag>,
    list_viewport_bounds: Bounds<Pixels>,
    new_favorite_open: bool,
    new_favorite_input: Entity<TextareaState>,
    new_favorite_note_input: Entity<InputState>,
    favorites_entries: Rc<RefCell<Vec<ClipboardItem>>>,
    favorites_total: usize,
    favorites_list_scroll: ListState,
    favorites_query_generation: u64,
    favorites_split_initialized: bool,
    _subscriptions: Vec<Subscription>,
}
impl ClipboardPanel {
    /// Puts keyboard focus into the clipboard search box so typed text lands
    /// there by default, even when the panel window was re-shown after the OS
    /// handed focus elsewhere.
    pub(crate) fn focus_search_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.search_input.focus_handle(cx);
        if !focus.is_focused(window) {
            focus.focus(window, cx);
            info!(event = "clipboard.search.focus_restored", session_id = %self.session_id);
            cx.notify();
        }
    }

    pub(crate) fn focus_search_for_session(
        &self,
        session_id: uuid::Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session_id == session_id && self.search_input_ready(window, cx) {
            self.focus_search_input(window, cx);
        }
    }

    fn hover_preview_ready(&self) -> bool {
        self.is_open
            && self.smart_paste.is_none()
            && self.category_editor.is_none()
            && self.editing_item_id.is_none()
            && !self.tag_manager_open
            && self.note_editor_item_id.is_none()
            && !self.new_favorite_open
            && self.active_view_tab != tab_bar::ClipboardViewTab::Materials
            && self.armed_number_key.is_none()
            && self.pending_action.is_none()
            && self.pending_action_started_at.is_none()
            && self.full_item_request.is_none()
            && !self.search_pending
            && self.query_error.is_none()
    }

    pub(crate) fn with_summon_modifiers(self, modifiers: gpui_kit::Modifiers) -> Self {
        self.suppressed_summon_modifiers.set(modifiers);
        self
    }

    pub(crate) fn enable_size_tracking(&mut self, window: &Window) {
        // Capture confirmed initial viewport, not hidden HWND defaults.
        self.last_observed_size = window.viewport_size();
        self.last_observed_origin = window.bounds().origin;
        self.size_tracking_enabled = true;
    }

    fn observe_panel_bounds(&mut self, window: &Window, cx: &mut Context<Self>) {
        let origin = window.bounds().origin;
        let viewport = window.viewport_size();
        if !self.size_tracking_enabled || !self.is_open {
            return;
        }
        if origin != self.last_observed_origin || viewport != self.last_observed_size {
            // Suppress stationary-pointer hover only when an already-open popup
            // moves or resizes under the cursor, never during initial placement.
            self.last_observed_origin = origin;
            self.scroll_hover_recovery.set(false);
            self.preview_motion_anchor
                .set(Some(origin + window.mouse_position()));
        }
        if viewport == self.last_observed_size {
            return;
        }
        self.last_observed_size = viewport;
        let session_id = self.session_id;
        let handle = window.window_handle();
        schedule_entity_update(
            self.application.clone(),
            move |application, cx| {
                application.observe_panel_size(session_id, handle, viewport, cx);
            },
            cx,
        );
    }

    pub(crate) fn begin_ocr_status(&mut self, operation_id: uuid::Uuid, cx: &mut Context<Self>) {
        self.active_ocr_operation = Some(operation_id);
        self.set_operation_status_for(operation_id, PanelStatus::Pending("正在识别图片文字…"), cx);
    }

    pub(crate) fn finish_ocr_status(
        &mut self,
        operation_id: uuid::Uuid,
        outcome: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        if self.active_ocr_operation == Some(operation_id) {
            self.active_ocr_operation = None;
        }
        match outcome {
            Ok(notice) => {
                self.set_operation_status_for(operation_id, PanelStatus::Notice(notice), cx);
            }
            Err(error) => {
                self.set_operation_status_for(operation_id, PanelStatus::Error(error), cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn clear_ocr_status(&mut self, operation_id: uuid::Uuid, cx: &mut Context<Self>) {
        if self.active_ocr_operation == Some(operation_id) {
            self.active_ocr_operation = None;
            self.status = PanelStatus::Ready(String::new());
        } else if self.active_ocr_operation.is_none()
            && matches!(self.status, PanelStatus::Pending(_))
        {
            self.status = PanelStatus::Ready(String::new());
        }
        let id = format!("clipboard-operation-{}-{operation_id}", self.session_id);
        if let Some(center) = crate::notifications::current(cx) {
            cx.defer(move |cx| {
                center.update(cx, |center, cx| {
                    center.dismiss_current(id, cx);
                });
            });
        }
        cx.notify();
    }

    pub(crate) fn handle_platform_reconnected(&mut self, cx: &mut Context<Self>) {
        self.full_item_request = None;
        self.abandon_pending_action(
            "Windows 适配器已重连，请重试粘贴",
            "platform_reconnected",
            cx,
        );
    }

    pub(crate) fn handle_platform_disconnected(&mut self, cx: &mut Context<Self>) {
        self.full_item_request = None;
        self.abandon_pending_action(
            "Windows 适配器已断开，请重试粘贴",
            "platform_disconnected",
            cx,
        );
    }

    fn abandon_pending_action(
        &mut self,
        message: &'static str,
        failure_kind: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.end_smart_paste(failure_kind, cx);
        let pending_action = self.pending_action.take();
        let pending_started_at = self.pending_action_started_at.take();
        if pending_action.is_some() || pending_started_at.is_some() {
            let operation_id = pending_action
                .map(|(command_id, _, _)| command_id)
                .or_else(|| pending_started_at.map(|(operation_id, _)| operation_id));
            let elapsed_ms = pending_started_at
                .map(|(_, started_at)| started_at.elapsed().as_millis())
                .unwrap_or_default();
            warn!(
                event = "clipboard.action.failed",
                session_id = %self.session_id,
                correlation_id = ?operation_id,
                operation_id = ?operation_id,
                failure_kind,
                elapsed_ms,
                "clipboard action invalidated by PlatformHost lifecycle"
            );
            self.set_operation_status_for(
                operation_id.unwrap_or_else(uuid::Uuid::new_v4),
                PanelStatus::Error(message.into()),
                cx,
            );
            cx.notify();
        }
    }

    fn set_operation_status(&mut self, status: PanelStatus, cx: &mut Context<Self>) {
        self.set_operation_status_for(uuid::Uuid::new_v4(), status, cx);
    }

    fn set_operation_status_for(
        &mut self,
        operation_id: uuid::Uuid,
        status: PanelStatus,
        cx: &mut Context<Self>,
    ) {
        let level = match &status {
            PanelStatus::Ready(_) => return,
            PanelStatus::Notice(_) => crate::notifications::NotificationLevel::Success,
            PanelStatus::Pending(_) => crate::notifications::NotificationLevel::Progress,
            PanelStatus::Error(_) => crate::notifications::NotificationLevel::Error,
        };
        let message = status.label().to_owned();
        self.status = status;
        let source = self.notification_source;
        let id = format!("clipboard-operation-{}-{operation_id}", self.session_id);
        if let Some(center) = crate::notifications::current(cx) {
            cx.defer(move |cx| {
                center.update(cx, |center, cx| {
                    center.push(
                        crate::notifications::AppNotification::new(id, level, "剪贴板", message)
                            .in_window(source),
                        cx,
                    )
                });
            });
        }
    }
    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(next) = next_clipboard_selection(
            self.selected_entry_index,
            delta,
            self.entries.borrow().len(),
        ) else {
            return false;
        };
        self.selected_entry_index = Some(next);
        self.list_scroll.scroll_to_reveal_item(next);
        cx.notify();
        true
    }

    fn request_visible_thumbnails(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if self.thumbnail_batch_pending || !self.is_open {
            return;
        }
        let paths = paths
            .into_iter()
            .filter(|path| {
                !path.is_empty()
                    && !self.list_thumbnails.contains_key(path)
                    && !self.thumbnail_pending.contains(path)
            })
            .take(4)
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return;
        }
        self.thumbnail_batch_pending = true;
        self.thumbnail_pending.extend(paths.iter().cloned());
        let worker = self.history_worker.clone();
        let generation = self.query_dispatch_generation;
        cx.spawn(async move |panel, cx| {
            let result = worker
                .list_thumbnails_async(paths.iter().map(PathBuf::from).collect())
                .await;
            let _ = panel.update(cx, |panel, cx| {
                panel.thumbnail_batch_pending = false;
                for path in &paths {
                    panel.thumbnail_pending.remove(path);
                }
                if !panel.is_open || panel.query_dispatch_generation != generation {
                    cx.notify();
                    return;
                }
                let active = panel
                    .entries
                    .borrow()
                    .iter()
                    .map(|item| item.image_path.clone())
                    .collect::<HashSet<_>>();
                let list_thumbnails = Rc::make_mut(&mut panel.list_thumbnails);
                list_thumbnails.retain(|path, _| active.contains(path));
                if let Ok(results) = result {
                    for (path, thumbnail) in results {
                        let path = path.to_string_lossy().into_owned();
                        if active.contains(&path) {
                            list_thumbnails.insert(path, thumbnail);
                        }
                    }
                } else {
                    for path in paths {
                        if active.contains(&path) {
                            list_thumbnails.insert(path, None);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Turns a row reorder into a native drag once the pointer is outside the panel window.
    fn drag_row_out_of_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item_id) = self.reorder_state.source_id else {
            return;
        };
        let Some(source_window_handle) = native_window_handle(window) else {
            return;
        };
        self.reorder_state.cancel();
        cx.stop_active_drag(window);
        cx.notify();
        let application = self.application.clone();
        cx.defer(move |cx| {
            let _ = application.update(cx, |app, cx| {
                app.begin_clipboard_drag(item_id, source_window_handle, cx);
            });
        });
    }

    fn activate_selected_from_keyboard(
        &mut self,
        action: ClipboardAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self.selected_entry_index else {
            return false;
        };
        let Some(entry) = self.entries.borrow().get(index).cloned() else {
            return false;
        };
        self.activate_entry(&entry, action, window, cx);
        true
    }

    fn delete_selected_from_keyboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self.selected_entry_index else {
            return false;
        };
        let Some(entry) = self.entries.borrow().get(index).cloned() else {
            return false;
        };
        self.handle_item_action(&entry, ClipboardItemAction::Delete, window, cx);
        true
    }

    fn toggle_selected_preview_from_keyboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let entry = self
            .hovered_item_id
            .and_then(|hovered_id| {
                self.entries
                    .borrow()
                    .iter()
                    .find(|entry| entry.id == hovered_id)
                    .cloned()
            })
            .or_else(|| {
                let index = match self.selected_entry_index {
                    Some(index) => index,
                    None => {
                        if self.entries.borrow().is_empty() {
                            return None;
                        }
                        self.selected_entry_index = Some(0);
                        0
                    }
                };
                self.entries.borrow().get(index).cloned()
            });
        let Some(entry) = entry else {
            return false;
        };
        let panel_bounds = window.bounds();
        let anchor = point(
            panel_bounds.origin.x + panel_bounds.size.width * 0.5,
            panel_bounds.origin.y + panel_bounds.size.height * 0.35,
        );
        let scale_factor = window.scale_factor();
        schedule_entity_update(
            self.application.clone(),
            move |application, cx| {
                application.toggle_keyboard_preview(entry, panel_bounds, anchor, scale_factor, cx);
            },
            cx,
        );
        true
    }

    pub(crate) fn prune_deleted_item_ids(&mut self, deleted_ids: &[i64], cx: &mut Context<Self>) {
        if deleted_ids.is_empty() {
            return;
        }
        for &item_id in deleted_ids {
            self.multi_select.prune_item(item_id);
            Rc::make_mut(&mut self.html_previews).remove(&item_id);
            self.html_preview_pending.remove(&item_id);
        }
        if self.is_open {
            self.refresh_entries(cx);
        }
    }

    fn has_blocking_overlay(&self, window: &mut Window, cx: &mut App) -> bool {
        self.category_editor.is_some()
            || self.editing_item_id.is_some()
            || self.tag_manager_open
            || self.note_editor_item_id.is_some()
            || self.new_favorite_open
            || window.has_active_dialog(cx)
    }

    pub(super) fn sync_after_programmatic_scroll(
        &mut self,
        horizontal: bool,
        cx: &mut Context<Self>,
    ) {
        self.preview_motion_anchor.set(None);
        self.scroll_hover_recovery.set(true);
        schedule_entity_update(
            self.application.clone(),
            |application, cx| application.suspend_preview_for_scroll(cx),
            cx,
        );
        self.observe_heat_scroll_activity(horizontal, cx);
        if horizontal {
            return;
        }
        let top_ix = self.list_scroll.logical_scroll_top().item_ix;
        let offset_y = self.list_scroll.scroll_px_offset_for_scrollbar().y;
        let is_scrolled = top_ix > 0 || offset_y < px(-1.0);
        if self.list_is_scrolled != is_scrolled {
            self.list_is_scrolled = is_scrolled;
        }
        let count = self.entries.borrow().len();
        let should_load_previous = self.window_start_offset > 0
            && !self.page_request_pending
            && !self.search_pending
            && top_ix <= HISTORY_PAGE_PREFETCH_ITEMS;
        let should_load_next = self.has_more_entries
            && !self.page_request_pending
            && !self.search_pending
            && top_ix
                .saturating_add(16)
                .saturating_add(HISTORY_PAGE_PREFETCH_ITEMS)
                >= count;
        if should_load_previous {
            self.page_request_pending = true;
            let panel = cx.entity().downgrade();
            schedule_entity_update(panel, |panel, cx| panel.load_previous_page(cx), cx);
        } else if should_load_next {
            self.page_request_pending = true;
            let panel = cx.entity().downgrade();
            schedule_entity_update(panel, |panel, cx| panel.load_next_page(cx), cx);
        }
    }

    pub(super) fn search_bar_visible(&self, cx: &App) -> bool {
        self.search_expanded
            || !self.search_input.read(cx).value().is_empty()
            || self.history_filters.query.source_process.is_some()
            || self
                .history_filters
                .query
                .captured_between_unix_ms
                .is_some()
            || self.history_filters.query.note_only
            || self.search_scope == ClipboardSearchScope::Extended
            || self.multi_select.is_visible()
    }

    pub(super) fn toggle_search_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_bar_visible(cx) {
            if !self.search_input.read(cx).value().is_empty() {
                self.clear_search_query(window, cx);
            } else {
                self.search_expanded = false;
                self.focus_search_input(window, cx);
                cx.notify();
            }
        } else {
            self.search_expanded = true;
            self.focus_search_input(window, cx);
            cx.notify();
        }
    }

    fn clear_search_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_preview_for_input("search_cleared", cx);
        self.search_expanded = false;
        // `InputState::set_value` suppresses `InputEvent::Change` internally (`emit_events = false`),
        // so clearing here dispatches only the single immediate `Replace` request below.
        if !self.search_input.read(cx).value().is_empty() {
            self.search_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.query_dispatch_generation = self.query_dispatch_generation.wrapping_add(1).max(1);
        self.search_pending = false;
        self.page_request_pending = false;
        let generation = self.query_dispatch_generation;
        self.request_entries(
            String::new(),
            generation,
            0,
            ClipboardPageRequest::Replace,
            None,
            None,
            cx,
        );
        if self.panel_prefs.ui_prefs.list_layout != nxtools_core::ClipboardListLayout::Single {
            self.refresh_favorites_split_pane(cx);
        }
        self.focus_search_input(window, cx);
        cx.notify();
    }

    fn scroll_to_top_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_preview_for_input("scroll_to_top", cx);
        if self.window_start_offset > 0 {
            self.query_dispatch_generation = self.query_dispatch_generation.wrapping_add(1).max(1);
            self.search_pending = false;
            self.page_request_pending = false;
            let query = self.search_input.read(cx).value().to_string();
            let generation = self.query_dispatch_generation;
            self.request_entries(
                query,
                generation,
                0,
                ClipboardPageRequest::Replace,
                None,
                None,
                cx,
            );
        } else {
            self.list_scroll.scroll_to(Default::default());
            self.list_is_scrolled = false;
            self.selected_entry_index = (!self.entries.borrow().is_empty()).then_some(0);
        }
        self.focus_search_input(window, cx);
        cx.notify();
    }

    fn schedule_search(&mut self, query: String, generation: u64, cx: &mut Context<Self>) {
        let panel = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(CLIPBOARD_SEARCH_DEBOUNCE)
                .await;
            let _ = panel.update(cx, |panel, cx| {
                let current_query = panel.search_input.read(cx).value().to_string();
                if !panel.is_open
                    || !clipboard_search_is_current(
                        generation,
                        panel.query_dispatch_generation,
                        &query,
                        &current_query,
                    )
                {
                    return;
                }
                panel.request_entries(
                    query.clone(),
                    generation,
                    0,
                    ClipboardPageRequest::Replace,
                    None,
                    None,
                    cx,
                );
                if panel.panel_prefs.ui_prefs.list_layout
                    != nxtools_core::ClipboardListLayout::Single
                {
                    panel.refresh_favorites_split_pane(cx);
                }
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        page: ClipboardHistoryPage,
        categories: Vec<ClipboardCategory>,
        category_sources: HashMap<String, HashSet<String>>,
        source_process_names: Vec<String>,
        modifier_actions: ClipboardModifierActions,
        target: nxtools_protocol::ForegroundContext,
        history_worker: crate::clipboard_worker::ClipboardCaptureWorkerHandle,
        application: WeakEntity<ClipboardApplication>,
        session_id: uuid::Uuid,
        initial_error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        markdown_document::init(cx);
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索剪贴板历史"));
        search_input.focus_handle(cx).focus(window, cx);
        let edit_input = cx.new(|cx| TextareaState::new(window, cx).placeholder("输入剪贴板文本"));
        let edit_rich = cx.new(|cx| {
            markdown_editor::BlockEditorState::new(window, cx)
                .with_image_policy(markdown_editor::ImagePolicy::Placeholder)
        });
        let category_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("分类名称"));
        let tag_search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索标签…"));
        let tag_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("新建标签名称"));
        let note_editor_input =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("输入条目标注（备注）…"));
        let new_favorite_input =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("输入要收藏的文本内容…"));
        let new_favorite_note_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("可选备注"));
        let tag_search_subscription = cx.subscribe_in(
            &tag_search_input,
            window,
            |this, _, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) && this.tag_manager_open {
                    cx.notify();
                }
            },
        );
        let tag_name_subscription = cx.subscribe_in(
            &tag_name_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && this.tag_manager_open {
                    this.create_new_tag(window, cx);
                }
            },
        );
        let category_name_subscription = cx.subscribe_in(
            &category_name_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && this.category_editor.is_some()
                {
                    this.save_category_editor(window, cx);
                }
            },
        );

        let search_subscription = cx.subscribe_in(
            &search_input,
            window,
            |this, state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.dismiss_preview_for_input("search_changed", cx);
                    let query = state.read(cx).value().to_string();
                    if !query.is_empty() {
                        this.search_expanded = true;
                    }
                    this.query_dispatch_generation =
                        this.query_dispatch_generation.wrapping_add(1).max(1);
                    let generation = this.query_dispatch_generation;
                    this.search_pending = true;
                    this.schedule_search(query, generation, cx);
                    cx.notify();
                }
            },
        );
        let key_listener = cx.listener(|this, event: &KeystrokeEvent, window, cx| {
            if window.window_handle() != this.notification_source {
                return;
            }
            this.dialog_owned_keystroke = window.has_active_dialog(cx);
            if this.dialog_owned_keystroke {
                return;
            }
            if this.smart_paste.is_some() {
                this.smart_key(event, window, cx);
                return;
            }
            if !this.history_keyboard_ready(window, cx) || this.search_is_composing(window, cx) {
                if window.window_handle() == this.notification_source {
                    this.log_rejected_number_shortcut(&event.keystroke, window, cx);
                }
                return;
            }
            if window.focused(cx).is_none() {
                this.focus_search_input(window, cx);
                let key_event = gpui_kit::KeyDownEvent {
                    keystroke: event.keystroke.clone(),
                    is_held: this.armed_number_key.is_some(),
                    prefer_character_input: false,
                };
                this.number_key_down(&key_event, window, cx);
                // The dispatch path was captured before restoring focus.
                if this.armed_number_key.is_some() {
                    cx.stop_propagation();
                    return;
                }
            }
            let key = event.keystroke.key.as_str();
            let key_lower = key.to_ascii_lowercase();
            let modifiers = event.keystroke.modifiers;
            let plain_modifiers = !modifiers.modified();
            let only_control =
                modifiers.control && !modifiers.shift && !modifiers.alt && !modifiers.platform;
            let only_shift =
                modifiers.shift && !modifiers.control && !modifiers.alt && !modifiers.platform;
            let only_alt =
                modifiers.alt && !modifiers.control && !modifiers.shift && !modifiers.platform;
            let search_focused = this.search_input.focus_handle(cx).is_focused(window);
            let active_category_tab_focused = this
                .category_tab_focus
                .get(&this.active_category_id)
                .is_some_and(|handle| handle.is_focused(window));
            let any_category_tab_focused = active_category_tab_focused
                || this
                    .category_tab_focus
                    .values()
                    .any(|handle| handle.is_focused(window));
            let handled = match key_lower.as_str() {
                "f" if only_control => {
                    this.search_expanded = true;
                    this.focus_search_input(window, cx);
                    cx.notify();
                    true
                }
                "p" if only_control => this.toggle_selected_preview_from_keyboard(window, cx),
                "q" if only_control => this.trigger_toggle_selected_paste_queue(window, cx),
                "m" if only_control => {
                    this.toggle_multi_select_mode(cx);
                    true
                }
                "space" if only_alt => this.toggle_selected_preview_from_keyboard(window, cx),
                "space"
                    if plain_modifiers
                        && (!search_focused || this.search_input.read(cx).value().is_empty())
                        && this.panel_prefs.preview_trigger
                            == nxtools_core::ClipboardPreviewTrigger::Space =>
                {
                    this.toggle_selected_preview_from_keyboard(window, cx)
                }
                "pageup" if plain_modifiers => this.move_page(-1, window, cx),
                "pagedown" if plain_modifiers => this.move_page(1, window, cx),
                "up" if plain_modifiers => {
                    let moved = this.move_selection(-1, cx);
                    if !search_focused && (moved || any_category_tab_focused) {
                        this.focus_search_input(window, cx);
                    }
                    moved || any_category_tab_focused
                }
                "down" if plain_modifiers => {
                    let moved = this.move_selection(1, cx);
                    if !search_focused && (moved || any_category_tab_focused) {
                        this.focus_search_input(window, cx);
                    }
                    moved || any_category_tab_focused
                }
                "enter"
                    if event.keystroke.modifiers.control
                        && event.keystroke.modifiers.shift
                        && !event.keystroke.modifiers.alt
                        && !event.keystroke.modifiers.platform =>
                {
                    this.trigger_paste_next_from_queue(ClipboardAction::OriginalPaste, cx)
                }
                "enter"
                    if only_control
                        || only_shift
                        || ((search_focused || active_category_tab_focused) && plain_modifiers) =>
                {
                    if this.multi_select.is_active() {
                        this.trigger_multi_select_merge(!only_control, cx);
                        true
                    } else {
                        let action = if only_control {
                            ClipboardAction::CopyOnly
                        } else if only_shift {
                            ClipboardAction::PlainText
                        } else {
                            ClipboardAction::OriginalPaste
                        };
                        this.activate_selected_from_keyboard(action, window, cx)
                    }
                }
                "delete" if only_shift => {
                    if this.multi_select.is_active() {
                        this.trigger_multi_select_delete(cx);
                        true
                    } else {
                        this.delete_selected_from_keyboard(window, cx)
                    }
                }
                "delete"
                    if plain_modifiers
                        && (!search_focused || this.search_input.read(cx).value().is_empty()) =>
                {
                    if this.multi_select.is_active() {
                        this.trigger_multi_select_delete(cx);
                        true
                    } else {
                        this.delete_selected_from_keyboard(window, cx)
                    }
                }
                _ => false,
            };
            if handled {
                cx.stop_propagation();
            }
        });
        let navigation_subscription = cx.intercept_keystrokes(key_listener);
        let keystroke_subscription = cx.observe_keystrokes(|this, event, window, cx| {
            if window.window_handle() != this.notification_source {
                return;
            }
            if std::mem::take(&mut this.dialog_owned_keystroke) || window.has_active_dialog(cx) {
                return;
            }
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                this.full_item_request = None;
                if this.category_editor.is_some() {
                    this.cancel_category_editor(window, cx);
                } else if this.editing_item_id.is_some() {
                    this.cancel_edit(window, cx);
                } else if this.note_editor_item_id.is_some() {
                    this.cancel_note_edit(window, cx);
                } else if this.new_favorite_open {
                    this.new_favorite_open = false;
                    this.focus_search_input(window, cx);
                    cx.notify();
                } else if this.tag_manager_open {
                    this.close_tag_manager(window, cx);
                } else if this.materials.creating_gallery_group {
                    this.materials.creating_gallery_group = false;
                    this.focus_search_input(window, cx);
                    cx.notify();
                } else if this.multi_select.is_visible() {
                    this.clear_multi_select(cx);
                } else if !this.search_is_composing(window, cx)
                    && !this.search_input.read(cx).value().is_empty()
                {
                    this.clear_search_query(window, cx);
                } else if !this.search_is_composing(window, cx) && this.search_expanded {
                    this.search_expanded = false;
                    cx.notify();
                } else if !this.search_is_composing(window, cx) {
                    this.close_with_reason(window, cx, PopupCloseReason::Escape);
                }
            } else if this.category_editor.is_some()
                && event.keystroke.key.eq_ignore_ascii_case("enter")
                && event.keystroke.modifiers.control
            {
                this.save_category_editor(window, cx);
            } else if this.editing_item_id.is_some()
                && event.keystroke.key.eq_ignore_ascii_case("enter")
                && event.keystroke.modifiers.control
            {
                this.save_edit(window, cx);
            } else if this.note_editor_item_id.is_some()
                && event.keystroke.key.eq_ignore_ascii_case("enter")
                && event.keystroke.modifiers.control
            {
                this.save_note_edit(window, cx);
            } else if this.new_favorite_open
                && event.keystroke.key.eq_ignore_ascii_case("enter")
                && event.keystroke.modifiers.control
            {
                this.save_new_favorite(window, cx);
            }
        });

        let activation_subscription = cx.observe_window_activation(window, |panel, window, cx| {
            if window.is_window_active() && panel.search_input_ready(window, cx) {
                panel.focus_search_input(window, cx);
            }
        });
        let focus_scope = cx.focus_handle();
        let focus_lost_subscription = cx.on_focus_lost(window, |panel, window, cx| {
            // A strong handle can outlive its row. Restore only while this panel is
            // still the mounted ancestor, never after a different owner replaced it.
            if window.focus_lost_restore_target(cx).as_ref() == Some(&panel.focus_scope)
                && panel.search_input_ready(window, cx)
            {
                panel.focus_search_input(window, cx);
            }
        });
        let bounds_subscription = cx.observe_window_bounds(window, |panel, window, cx| {
            panel.observe_panel_bounds(window, cx);
        });
        let mut status = if target.process_name.is_empty() {
            PanelStatus::Ready("选择一条记录进行粘贴".into())
        } else {
            PanelStatus::Ready(format!("将粘贴到 {}", target.process_name))
        };
        if let Some(error) = initial_error.clone() {
            status = PanelStatus::Error(error);
        }
        let entries = page.items;
        let source_process_names = if source_process_names.is_empty() {
            source_process_names_from_entries(&entries)
        } else {
            source_process_names
        };
        let next_page_cursor = entries.last().map(ClipboardPageCursor::from);
        let list_scroll = ListState::new(entries.len(), ListAlignment::Top, px(180.0));
        list_scroll.set_estimated_item_height(px(history::TEXT_ROW_HEIGHT + history::ROW_GAP));
        let panel = cx.entity().downgrade();
        let preview_application = application.clone();
        list_scroll.set_scroll_handler(move |event, _window, app| {
            schedule_entity_update(
                preview_application.clone(),
                |application, cx| application.suspend_preview_for_scroll(cx),
                app,
            );
            schedule_entity_update(
                panel.clone(),
                |panel, cx| panel.observe_heat_scroll_activity(false, cx),
                app,
            );
            let load_request = panel.update(app, |panel, cx| {
                panel.preview_motion_anchor.set(None);
                panel.scroll_hover_recovery.set(true);
                if panel.list_is_scrolled != event.is_scrolled {
                    panel.list_is_scrolled = event.is_scrolled;
                    cx.notify();
                }
                let should_load_previous = panel.window_start_offset > 0
                    && !panel.page_request_pending
                    && !panel.search_pending
                    && event.visible_range.start <= HISTORY_PAGE_PREFETCH_ITEMS;
                let should_load_next = panel.has_more_entries
                    && !panel.page_request_pending
                    && !panel.search_pending
                    && event
                        .visible_range
                        .end
                        .saturating_add(HISTORY_PAGE_PREFETCH_ITEMS)
                        >= event.count;
                let request = if should_load_previous {
                    Some(ClipboardPageRequest::Prepend)
                } else if should_load_next {
                    Some(ClipboardPageRequest::Append)
                } else {
                    None
                };
                if request.is_some() {
                    panel.page_request_pending = true;
                }
                request
            });
            match load_request {
                Ok(Some(ClipboardPageRequest::Append)) => {
                    schedule_entity_update(
                        panel.clone(),
                        |panel, cx| panel.load_next_page(cx),
                        app,
                    );
                }
                Ok(Some(ClipboardPageRequest::Prepend)) => {
                    schedule_entity_update(
                        panel.clone(),
                        |panel, cx| panel.load_previous_page(cx),
                        app,
                    );
                }
                _ => {}
            }
        });
        let category_sources = Rc::new(category_sources);
        let active_category_id = categories
            .iter()
            .find(|category| category.id == BUILTIN_ALL_CATEGORY_ID)
            .or_else(|| categories.first())
            .map(|category| category.id.clone())
            .unwrap_or_else(|| BUILTIN_ALL_CATEGORY_ID.into());
        let has_entries = !entries.is_empty();
        let notification_subscription = crate::notifications::current(cx)
            .map(|center| cx.observe(&center, |_, _, cx| cx.notify()));
        Self {
            history_worker,
            theme: Theme::zed_dark(),
            application,
            session_id,
            target,
            entries: Rc::new(RefCell::new(entries)),
            window_start_offset: 0,
            next_page_cursor,
            total_entries: page.total,
            summary_counts: Rc::default(),
            search_snippets: Rc::default(),
            tags: Rc::default(),
            item_tags: Rc::default(),
            item_notes: Rc::default(),
            edited_overlay_items: Rc::default(),
            hovered_item_id: None,
            pointer_inside_panel: false,
            panel_prefs: ClipboardPanelPrefs::default(),
            tag_manager_open: false,
            tag_create_open: false,
            tag_search_input,
            tag_name_input,
            tag_selected_color: nxtools_clipboard::DEFAULT_TAG_COLOR.to_owned(),
            search_expanded: false,
            note_editor_item_id: None,
            note_editor_input,
            full_item_request: None,
            smart_paste: None,
            capture_pause: crate::clipboard::CapturePauseSnapshot::default(),
            ocr_available: false,
            active_ocr_operation: None,
            open_targets: Rc::default(),
            open_targets_pending: false,
            paste_queue: crate::clipboard::paste_queue::PasteQueueSnapshot::default(),
            multi_select: crate::clipboard::multi_select::MultiSelectState::default(),
            has_more_entries: page.has_more,
            page_request_pending: false,
            notification_source: window.window_handle(),
            status,
            pending_action: None,
            pending_action_started_at: None,
            is_open: true,
            fixed_display: false,
            categories,
            hide_suppressed_until: Instant::now() + POPUP_OPEN_GRACE,
            last_observed_size: window.viewport_size(),
            last_observed_origin: window.bounds().origin,
            size_tracking_enabled: false,
            category_sources,
            source_process_names,
            active_category_id,
            category_request_generation: 0,
            category_editor: None,
            category_scroll: ScrollHandle::new(),
            category_tab_focus: HashMap::new(),
            modifier_actions,
            text_card_max_height: nxtools_core::default_clipboard_text_card_max_height(),
            active_modifier_action: None,
            suppressed_summon_modifiers: Rc::new(std::cell::Cell::new(
                gpui_kit::Modifiers::default(),
            )),
            list_scroll,
            preview_motion_anchor: Rc::new(std::cell::Cell::new(Some(
                window.bounds().origin + window.mouse_position(),
            ))),
            scroll_hover_recovery: Rc::new(std::cell::Cell::new(false)),
            image_resource_cache: Rc::new(RefCell::new(BoundedImageResourceCache::new(
                IMAGE_RESOURCE_CACHE_CAPACITY,
            ))),
            list_thumbnails: Rc::default(),
            thumbnail_pending: HashSet::new(),
            thumbnail_batch_pending: false,
            source_icon_colors: Rc::default(),
            icon_colors_pending: false,
            list_is_scrolled: false,
            list_width: 0.0,
            focus_scope,
            search_input,
            search_scope: ClipboardSearchScope::Content,
            history_filters: history_filters::HistoryFilters::default(),
            query_dispatch_generation: 0,
            selected_entry_index: has_entries.then_some(0),
            search_pending: false,
            armed_number_key: None,
            last_shortcut_rejection: None,
            query_error: initial_error,
            edit_input,
            edit_rich,
            edit_original: String::new(),
            edit_rich_baseline: String::new(),
            edit_rich_source: String::new(),
            edit_source_mode: false,
            edit_generation: 0,
            edit_save_pending: None,
            category_name_input,
            editing_item_id: None,
            last_deleted_item_id: None,
            dialog_owned_keystroke: false,
            extension_feedback: HashMap::new(),
            active_view_tab: tab_bar::ClipboardViewTab::History,
            previous_view_tab_index: 0,
            sidebar_collapsed: false,
            active_split_pane: tab_bar::ClipboardViewTab::History,
            split_divider_drag: None,
            split_container_bounds: Bounds::default(),
            info_row_state: info_row::InfoRowState::default(),
            reorder_state: reorder::ReorderPreviewState::default(),
            list_smooth_scroll: smooth_scroll::SmoothScroll::new(true),
            horizontal_scroll: ScrollHandle::new(),
            materials: materials::MaterialsState::default(),
            use_counts: Rc::default(),
            html_format_ids: Rc::default(),
            html_previews: Rc::default(),
            html_preview_pending: HashSet::new(),
            heat_map: heat_scrollbar::ListHeatmap::default(),
            heat_scrollbar: heat_scrollbar::HeatScrollbarState::default(),
            floating_toolbar_bottom: f32::from(
                nxtools_core::ClipboardUiPreferences::default().floating_toolbar_bottom_px,
            ),
            floating_toolbar_drag: None,
            list_viewport_bounds: Bounds::default(),
            new_favorite_open: false,
            new_favorite_input,
            new_favorite_note_input,
            favorites_entries: Rc::new(RefCell::new(Vec::new())),
            favorites_total: 0,
            favorites_list_scroll: ListState::new(0, ListAlignment::Top, px(180.0)),
            favorites_query_generation: 0,
            favorites_split_initialized: false,
            _subscriptions: vec![
                search_subscription,
                category_name_subscription,
                tag_search_subscription,
                tag_name_subscription,
                keystroke_subscription,
                navigation_subscription,
                bounds_subscription,
                activation_subscription,
                focus_lost_subscription,
            ]
            .into_iter()
            .chain(notification_subscription)
            .collect(),
        }
    }

    #[cfg(test)]
    pub(crate) fn text_card_max_height_for_test(&self) -> u32 {
        self.text_card_max_height
    }

    pub(crate) fn with_text_card_max_height(mut self, height: u32) -> Self {
        self.text_card_max_height = height.clamp(
            nxtools_core::CLIPBOARD_TEXT_CARD_MIN_HEIGHT,
            nxtools_core::CLIPBOARD_TEXT_CARD_MAX_HEIGHT,
        );
        self
    }

    pub(crate) fn with_paste_queue(
        mut self,
        paste_queue: crate::clipboard::paste_queue::PasteQueueSnapshot,
    ) -> Self {
        self.paste_queue = paste_queue;
        self
    }

    pub(crate) fn sync_paste_queue_snapshot(
        &mut self,
        snapshot: crate::clipboard::paste_queue::PasteQueueSnapshot,
        cx: &mut Context<Self>,
    ) {
        if self.paste_queue.positions != snapshot.positions {
            self.invalidate_smart_route(cx);
        }
        self.paste_queue = snapshot;
        cx.notify();
    }

    pub(crate) fn set_operation_status_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.set_operation_status(PanelStatus::Notice(message), cx);
        cx.notify();
    }

    pub(crate) fn set_operation_status_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.set_operation_status(PanelStatus::Error(message), cx);
        cx.notify();
    }

    pub(crate) fn handle_sequential_paste_success(
        &mut self,
        command_id: uuid::Uuid,
        remaining_after: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_operation_status(
            PanelStatus::Notice(if remaining_after == 0 {
                "顺序粘贴完成，队列已清空".into()
            } else {
                format!("已粘贴队列首项（剩余 {remaining_after} 项）")
            }),
            cx,
        );
        if !self.fixed_display {
            self.close_with_reason(window, cx, PopupCloseReason::PasteSuccess { command_id });
        } else {
            cx.notify();
        }
    }

    fn trigger_toggle_selected_paste_queue(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self.selected_entry_index else {
            return false;
        };
        let Some(entry) = self.entries.borrow().get(index).cloned() else {
            return false;
        };
        self.handle_item_action(&entry, ClipboardItemAction::TogglePasteQueue, window, cx);
        true
    }

    fn trigger_paste_next_from_queue(
        &mut self,
        action: ClipboardAction,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.paste_queue.len == 0 {
            return false;
        }
        let target = self.target.clone();
        let panel = cx.entity().downgrade();
        schedule_entity_update(
            self.application.clone(),
            move |application, cx| {
                application.paste_next_in_queue(target, action, Some(panel), cx);
            },
            cx,
        );
        true
    }

    fn render_paste_queue_bar(&self, cx: &mut Context<Self>) -> Div {
        if self.paste_queue.len == 0 {
            return div();
        }
        let theme = self.theme;
        let len = self.paste_queue.len;
        let next_preview = self
            .paste_queue
            .next_preview
            .as_deref()
            .unwrap_or("待粘贴项");
        let summary = format!("顺序队列 · {len} 项 · 下一项：{next_preview}");
        let paste_panel = cx.entity().downgrade();
        let skip_panel = cx.entity().downgrade();
        let clear_panel = cx.entity().downgrade();
        let capsule_app = self.application.clone();
        let skip_app = self.application.clone();
        let clear_app = self.application.clone();
        div()
            .debug_selector(|| "clipboard-paste-queue-bar".into())
            .mt(px(4.0))
            .px_2()
            .py_1()
            .rounded(px(RADIUS_CONTROL))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div().min_w_0().flex_1().child(
                    gpui_kit::component::label::Label::new(summary)
                        .text_size(px(TEXT_META))
                        .text_color(theme.text_secondary),
                ),
            )
            .child(
                Button::new("clipboard-queue-paste-next")
                    .debug_selector(|| "clipboard-queue-paste-next".into())
                    .primary()
                    .xsmall()
                    .label("粘贴下一项")
                    .on_click(move |_, _, app| {
                        app.stop_propagation();
                        schedule_entity_update(
                            paste_panel.clone(),
                            |panel, cx| {
                                panel.trigger_paste_next_from_queue(
                                    ClipboardAction::OriginalPaste,
                                    cx,
                                );
                            },
                            app,
                        );
                    }),
            )
            .child(
                Button::new("clipboard-queue-open-capsule")
                    .debug_selector(|| "clipboard-queue-open-capsule".into())
                    .outline()
                    .xsmall()
                    .label("胶囊")
                    .tooltip("展开顶部粘贴队列胶囊")
                    .on_click(move |_, _, app| {
                        app.stop_propagation();
                        schedule_entity_update(
                            capsule_app.clone(),
                            move |application, cx| {
                                application.toggle_queue_capsule_expanded(cx);
                            },
                            app,
                        );
                    }),
            )
            .child(
                Button::new("clipboard-queue-skip")
                    .debug_selector(|| "clipboard-queue-skip".into())
                    .outline()
                    .xsmall()
                    .label("跳过")
                    .on_click(move |_, _, app| {
                        app.stop_propagation();
                        let panel = skip_panel.clone();
                        schedule_entity_update(
                            skip_app.clone(),
                            move |application, cx| {
                                application.skip_paste_queue_next(Some(panel), cx);
                            },
                            app,
                        );
                    }),
            )
            .child(
                Button::new("clipboard-queue-clear")
                    .debug_selector(|| "clipboard-queue-clear".into())
                    .outline()
                    .xsmall()
                    .label("清空")
                    .on_click(move |_, _, app| {
                        app.stop_propagation();
                        let panel = clear_panel.clone();
                        schedule_entity_update(
                            clear_app.clone(),
                            move |application, cx| {
                                application.clear_paste_queue(Some(panel), cx);
                            },
                            app,
                        );
                    }),
            )
    }

    pub(crate) fn toggle_multi_select_mode(&mut self, cx: &mut Context<Self>) {
        self.multi_select.toggle_mode();
        cx.notify();
    }

    pub(crate) fn clear_multi_select(&mut self, cx: &mut Context<Self>) {
        if self.multi_select.is_visible() {
            self.multi_select.clear();
            cx.notify();
        }
    }

    fn toggle_multi_select_item(&mut self, item_id: i64, cx: &mut Context<Self>) {
        self.multi_select.toggle(item_id);
        cx.notify();
    }

    fn select_multi_select_range(&mut self, target_id: i64, cx: &mut Context<Self>) {
        let visible_ids: Vec<i64> = self.entries.borrow().iter().map(|e| e.id).collect();
        self.multi_select.select_range(&visible_ids, target_id);
        cx.notify();
    }

    pub(crate) fn trigger_multi_select_merge(
        &mut self,
        paste_after_write: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.multi_select.is_active() {
            return;
        }
        let ids = self.multi_select.selected_ids.clone();
        let target = self.target.clone();
        let panel = cx.entity().downgrade();
        schedule_entity_update(
            self.application.clone(),
            move |application, cx| {
                application.execute_multi_select_merge(
                    ids,
                    target,
                    paste_after_write,
                    Some(panel),
                    cx,
                );
            },
            cx,
        );
    }

    pub(crate) fn trigger_multi_select_enqueue(&mut self, cx: &mut Context<Self>) {
        if !self.multi_select.is_active() {
            return;
        }
        let ids = self.multi_select.selected_ids.clone();
        let panel = cx.entity().downgrade();
        schedule_entity_update(
            self.application.clone(),
            move |application, cx| {
                application.enqueue_multi_select_items(ids, Some(panel), cx);
            },
            cx,
        );
    }

    pub(crate) fn trigger_multi_select_delete(&mut self, cx: &mut Context<Self>) {
        if !self.multi_select.is_active() {
            return;
        }
        let ids = self.multi_select.selected_ids.clone();
        let panel = cx.entity().downgrade();
        schedule_entity_update(
            self.application.clone(),
            move |application, cx| {
                application.delete_multi_select_items(ids, Some(panel), cx);
            },
            cx,
        );
    }

    pub(crate) fn handle_multi_select_merge_completed(
        &mut self,
        success: bool,
        error: Option<String>,
        pasted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if success {
            let count = self.multi_select.len();
            self.multi_select.clear();
            self.set_operation_status(
                PanelStatus::Notice(if pasted {
                    format!("已合并粘贴 {count} 项")
                } else {
                    format!("已合并复制 {count} 项")
                }),
                cx,
            );
            if pasted && !self.fixed_display {
                self.close_with_reason(
                    window,
                    cx,
                    PopupCloseReason::PasteSuccess {
                        command_id: uuid::Uuid::new_v4(),
                    },
                );
                return;
            }
        } else {
            let reason = error.unwrap_or_else(|| "未知 Windows 错误".into());
            self.set_operation_status(PanelStatus::Error(format!("合并失败：{reason}")), cx);
        }
        cx.notify();
    }

    pub(crate) fn handle_multi_select_deleted(&mut self, count: usize, cx: &mut Context<Self>) {
        self.multi_select.clear();
        if count > 0 {
            self.set_operation_status(PanelStatus::Notice(format!("已批量删除 {count} 项")), cx);
            self.refresh_entries(cx);
        }
        cx.notify();
    }

    fn render_multi_select_bar(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let count = self.multi_select.len();
        let has_selection = count > 0;
        let panel_paste = cx.entity().downgrade();
        let panel_copy = cx.entity().downgrade();
        let panel_enqueue = cx.entity().downgrade();
        let panel_tag = cx.entity().downgrade();
        let panel_delete = cx.entity().downgrade();
        let panel_cancel = cx.entity().downgrade();

        div()
            .debug_selector(|| "clipboard-multi-select-bar".into())
            .mb(px(PANEL_CONTENT_INSET))
            .px_2()
            .py(px(6.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_active)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(TEXT_META))
                    .text_color(theme.accent_text)
                    .child(if has_selection {
                        format!("已选 {count} 项")
                    } else {
                        "多选模式 · 点击条目勾选".into()
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        Button::new("clipboard-multi-merge-paste")
                            .debug_selector(|| "clipboard-multi-merge-paste".into())
                            .primary()
                            .xsmall()
                            .disabled(!has_selection)
                            .label("合并粘贴")
                            .on_click(move |_, _, app| {
                                app.stop_propagation();
                                schedule_entity_update(
                                    panel_paste.clone(),
                                    |panel, cx| panel.trigger_multi_select_merge(true, cx),
                                    app,
                                );
                            }),
                    )
                    .child(
                        Button::new("clipboard-multi-merge-copy")
                            .debug_selector(|| "clipboard-multi-merge-copy".into())
                            .outline()
                            .xsmall()
                            .disabled(!has_selection)
                            .label("合并复制")
                            .on_click(move |_, _, app| {
                                app.stop_propagation();
                                schedule_entity_update(
                                    panel_copy.clone(),
                                    |panel, cx| panel.trigger_multi_select_merge(false, cx),
                                    app,
                                );
                            }),
                    )
                    .child(
                        Button::new("clipboard-multi-enqueue")
                            .debug_selector(|| "clipboard-multi-enqueue".into())
                            .outline()
                            .xsmall()
                            .disabled(!has_selection)
                            .label("入队")
                            .tooltip("按勾选顺序批量加入粘贴队列")
                            .on_click(move |_, _, app| {
                                app.stop_propagation();
                                schedule_entity_update(
                                    panel_enqueue.clone(),
                                    |panel, cx| panel.trigger_multi_select_enqueue(cx),
                                    app,
                                );
                            }),
                    )
                    .child(
                        Button::new("clipboard-multi-tag")
                            .debug_selector(|| "clipboard-multi-tag".into())
                            .outline()
                            .xsmall()
                            .disabled(!has_selection)
                            .label("批量标签")
                            .on_click(move |_, window, app| {
                                app.stop_propagation();
                                let _ = panel_tag.update(app, |panel, cx| {
                                    panel.open_tag_manager(window, cx);
                                });
                            }),
                    )
                    .child(
                        Button::new("clipboard-multi-delete")
                            .debug_selector(|| "clipboard-multi-delete".into())
                            .outline()
                            .danger()
                            .xsmall()
                            .disabled(!has_selection)
                            .label("删除")
                            .on_click(move |_, _, app| {
                                app.stop_propagation();
                                schedule_entity_update(
                                    panel_delete.clone(),
                                    |panel, cx| panel.trigger_multi_select_delete(cx),
                                    app,
                                );
                            }),
                    )
                    .child(
                        Button::new("clipboard-multi-cancel")
                            .debug_selector(|| "clipboard-multi-cancel".into())
                            .ghost()
                            .xsmall()
                            .label("取消")
                            .on_click(move |_, _, app| {
                                app.stop_propagation();
                                schedule_entity_update(
                                    panel_cancel.clone(),
                                    |panel, cx| panel.clear_multi_select(cx),
                                    app,
                                );
                            }),
                    ),
            )
    }

    pub(crate) fn with_panel_prefs(mut self, prefs: ClipboardPanelPrefs) -> Self {
        self.floating_toolbar_bottom = f32::from(prefs.ui_prefs.floating_toolbar_bottom_px);
        self.list_smooth_scroll
            .set_enabled(prefs.ui_prefs.smooth_scroll_enabled);
        self.panel_prefs = prefs;
        self
    }

    pub(crate) fn update_panel_prefs(
        &mut self,
        prefs: ClipboardPanelPrefs,
        cx: &mut Context<Self>,
    ) {
        self.floating_toolbar_bottom = f32::from(prefs.ui_prefs.floating_toolbar_bottom_px);
        self.list_smooth_scroll
            .set_enabled(prefs.ui_prefs.smooth_scroll_enabled);
        let item_display_changed =
            self.panel_prefs.ui_prefs.item_display != prefs.ui_prefs.item_display;
        if !prefs.ui_prefs.materials_tab_enabled
            && self.active_view_tab == tab_bar::ClipboardViewTab::Materials
        {
            self.materials.release_images(None, cx);
            self.materials.creating_gallery_group = false;
            self.active_view_tab = tab_bar::ClipboardViewTab::History;
        }
        let entered_split = self.panel_prefs.ui_prefs.list_layout
            == nxtools_core::ClipboardListLayout::Single
            && prefs.ui_prefs.list_layout != nxtools_core::ClipboardListLayout::Single;
        self.panel_prefs = prefs;
        if item_display_changed {
            self.info_row_state.reset();
            self.list_scroll.remeasure();
        }
        if entered_split {
            self.favorites_split_initialized = true;
            if self.active_category_id == nxtools_clipboard::BUILTIN_FAVORITE_CATEGORY_ID {
                self.active_category_id = BUILTIN_ALL_CATEGORY_ID.into();
                self.refresh_entries(cx);
            } else {
                self.refresh_favorites_split_pane(cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn set_text_card_max_height(&mut self, height: u32, cx: &mut Context<Self>) {
        let height = height.clamp(
            nxtools_core::CLIPBOARD_TEXT_CARD_MIN_HEIGHT,
            nxtools_core::CLIPBOARD_TEXT_CARD_MAX_HEIGHT,
        );
        if self.text_card_max_height != height {
            self.text_card_max_height = height;
            let scroll_top = self.list_scroll.logical_scroll_top();
            self.list_scroll.reset(self.entries.borrow().len());
            self.list_scroll.scroll_to(scroll_top);
            cx.notify();
        }
    }

    fn update_next_page_cursor(&mut self) {
        self.next_page_cursor = self.entries.borrow().last().map(ClipboardPageCursor::from);
    }

    fn trim_history_window_from_front(&mut self) {
        let current_len = self.entries.borrow().len();
        let removed = current_len.saturating_sub(HISTORY_WINDOW_SIZE);
        if removed == 0 {
            return;
        }
        self.entries.borrow_mut().drain(..removed);
        self.list_scroll.splice(0..removed, 0);
        self.window_start_offset = self.window_start_offset.saturating_add(removed);
        self.selected_entry_index = self
            .selected_entry_index
            .and_then(|index| index.checked_sub(removed));
        self.update_next_page_cursor();
    }

    fn trim_history_window_from_back(&mut self) {
        let current_len = self.entries.borrow().len();
        let keep_len = current_len.min(HISTORY_WINDOW_SIZE);
        let removed = current_len.saturating_sub(keep_len);
        if removed == 0 {
            return;
        }
        self.entries.borrow_mut().truncate(keep_len);
        self.list_scroll.splice(keep_len..current_len, 0);
        if self
            .selected_entry_index
            .is_some_and(|index| index >= keep_len)
        {
            self.selected_entry_index = None;
        }
        self.update_next_page_cursor();
    }

    #[allow(clippy::too_many_arguments)]
    fn request_entries(
        &mut self,
        query: String,
        generation: u64,
        offset: usize,
        request: ClipboardPageRequest,
        known_total: Option<usize>,
        cursor: Option<ClipboardPageCursor>,
        cx: &mut Context<Self>,
    ) {
        let category_id = self.active_category_id.clone();
        let search_scope = self.search_scope;
        let filters = self.history_filters.query.clone();
        let filter_diagnostic = self.history_filters.pending.take();
        let replacing = request == ClipboardPageRequest::Replace;
        self.query_error = None;
        if replacing {
            self.search_pending = true;
            self.page_request_pending = false;
            self.status = PanelStatus::Pending("正在搜索…");
        } else {
            self.page_request_pending = true;
            self.status = PanelStatus::Pending("正在加载更多…");
        }
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        let captured_category = category_id.clone();
        cx.spawn(async move |_, cx| {
            let result = worker
                .query_summary_page_async(
                    &query,
                    &category_id,
                    search_scope,
                    offset,
                    HISTORY_PAGE_SIZE,
                    known_total,
                    cursor,
                    filters,
                )
                .await;
            if let Some((id, started)) = filter_diagnostic {
                let outcome = match &result {
                    Ok(_) => "loaded",
                    Err(ClipboardHistoryError::QuerySuperseded) => "superseded",
                    Err(_) => "failed",
                };
                info!(event = "clipboard.history_filter.finished", correlation_id = %id,
                    outcome, elapsed_ms = started.elapsed().as_millis() as u64);
            }
            let _ = panel.update(cx, |panel, cx| {
                let current_query = panel.search_input.read(cx).value().to_string();
                if !clipboard_query_state_is_current(
                    generation,
                    panel.query_dispatch_generation,
                    &query,
                    &current_query,
                    &captured_category,
                    &panel.active_category_id,
                    search_scope,
                    panel.search_scope,
                ) {
                    return;
                }
                let request_is_stale = match request {
                    ClipboardPageRequest::Replace => false,
                    ClipboardPageRequest::Append => {
                        offset
                            != panel
                                .window_start_offset
                                .saturating_add(panel.entries.borrow().len())
                    }
                    ClipboardPageRequest::Prepend => offset >= panel.window_start_offset,
                };
                if request_is_stale {
                    panel.page_request_pending = false;
                    panel.status = PanelStatus::Ready(String::new());
                    cx.notify();
                    return;
                }
                let result = result.map(|page| panel.unpack_summary_page(page));
                match result {
                    Ok(page) => match request {
                        ClipboardPageRequest::Append => {
                            let appended = page.items.len();
                            let old_len = panel.entries.borrow().len();
                            panel.entries.borrow_mut().extend(page.items);
                            if appended > 0 {
                                panel.list_scroll.splice(old_len..old_len, appended);
                            }
                            panel.total_entries = page.total;
                            panel.page_request_pending = false;
                            panel.query_error = None;
                            panel.status = PanelStatus::Ready(String::new());
                            panel.trim_history_window_from_front();
                            panel.update_next_page_cursor();
                            panel.has_more_entries = panel
                                .window_start_offset
                                .saturating_add(panel.entries.borrow().len())
                                < panel.total_entries;
                            let snapshot = panel.entries.borrow().clone();
                            panel.rebuild_heatmap_from_entries(&snapshot);
                        }
                        ClipboardPageRequest::Prepend => {
                            let prepended = page.items.len();
                            panel.entries.borrow_mut().splice(0..0, page.items);
                            if prepended > 0 {
                                panel.list_scroll.splice(0..0, prepended);
                                panel.selected_entry_index = panel
                                    .selected_entry_index
                                    .map(|index| index.saturating_add(prepended));
                            }
                            panel.window_start_offset = offset;
                            panel.total_entries = page.total;
                            panel.page_request_pending = false;
                            panel.query_error = None;
                            panel.status = PanelStatus::Ready(String::new());
                            panel.trim_history_window_from_back();
                            panel.update_next_page_cursor();
                            panel.has_more_entries = panel
                                .window_start_offset
                                .saturating_add(panel.entries.borrow().len())
                                < panel.total_entries;
                            let snapshot = panel.entries.borrow().clone();
                            panel.rebuild_heatmap_from_entries(&snapshot);
                        }
                        ClipboardPageRequest::Replace => {
                            panel.open_targets = Rc::default();
                            let has_entries = !page.items.is_empty();
                            let next_page_cursor = page.items.last().map(ClipboardPageCursor::from);
                            *panel.entries.borrow_mut() = page.items;
                            panel.window_start_offset = 0;
                            panel.next_page_cursor = next_page_cursor;
                            panel.total_entries = page.total;
                            panel.has_more_entries = page.has_more;
                            panel.page_request_pending = false;
                            panel.search_pending = false;
                            panel.selected_entry_index = has_entries.then_some(0);
                            panel.list_scroll.reset(panel.entries.borrow().len());
                            panel.list_is_scrolled = false;
                            panel.query_error = None;
                            panel.status = PanelStatus::Ready(String::new());
                            let snapshot = panel.entries.borrow().clone();
                            panel.rebuild_heatmap_from_entries(&snapshot);
                        }
                    },
                    Err(ClipboardHistoryError::QuerySuperseded) => {
                        panel.page_request_pending = false;
                        if replacing {
                            panel.search_pending = false;
                        }
                        panel.query_error = None;
                        panel.status = PanelStatus::Ready(String::new());
                    }
                    Err(error) => {
                        let message = error.to_string();
                        error!(%error, offset, ?request, "clipboard worker query failed");
                        panel.page_request_pending = false;
                        panel.search_pending = false;
                        panel.query_error = Some(message.clone());
                        if replacing {
                            panel.selected_entry_index = None;
                            *panel.entries.borrow_mut() = Vec::new();
                            panel.window_start_offset = 0;
                            panel.next_page_cursor = None;
                            panel.total_entries = 0;
                            panel.has_more_entries = false;
                            panel.list_scroll.reset(0);
                            panel.rebuild_heatmap_from_entries(&[]);
                        }
                        panel.status = PanelStatus::Error(if replacing {
                            "查询失败，请查看日志".into()
                        } else {
                            format!("加载更多失败：{message}")
                        });
                    }
                }
                panel.prune_list_metadata();
                cx.notify();
            });
        })
        .detach();
    }

    fn load_next_page(&mut self, cx: &mut Context<Self>) {
        if !self.has_more_entries {
            self.page_request_pending = false;
            return;
        }
        let query = self.search_input.read(cx).value().to_string();
        let generation = self.query_dispatch_generation;
        let offset = self
            .window_start_offset
            .saturating_add(self.entries.borrow().len());
        let cursor = self.next_page_cursor;
        self.request_entries(
            query,
            generation,
            offset,
            ClipboardPageRequest::Append,
            Some(self.total_entries),
            cursor,
            cx,
        );
    }

    fn load_previous_page(&mut self, cx: &mut Context<Self>) {
        if self.window_start_offset == 0 {
            self.page_request_pending = false;
            return;
        }
        let query = self.search_input.read(cx).value().to_string();
        let generation = self.query_dispatch_generation;
        let offset = self.window_start_offset.saturating_sub(HISTORY_PAGE_SIZE);
        self.request_entries(
            query,
            generation,
            offset,
            ClipboardPageRequest::Prepend,
            Some(self.total_entries),
            None,
            cx,
        );
    }

    fn toggle_search_scope(&mut self, cx: &mut Context<Self>) {
        self.search_scope = match self.search_scope {
            ClipboardSearchScope::Content => ClipboardSearchScope::Extended,
            ClipboardSearchScope::Extended => ClipboardSearchScope::Content,
        };
        self.query_dispatch_generation = self.query_dispatch_generation.wrapping_add(1).max(1);
        self.search_pending = false;
        self.page_request_pending = false;
        let query = self.search_input.read(cx).value().to_string();
        let generation = self.query_dispatch_generation;
        self.request_entries(
            query,
            generation,
            0,
            ClipboardPageRequest::Replace,
            None,
            None,
            cx,
        );
        if self.panel_prefs.ui_prefs.list_layout != nxtools_core::ClipboardListLayout::Single {
            self.refresh_favorites_split_pane(cx);
        }
        cx.notify();
    }

    fn select_category(&mut self, category_id: String, cx: &mut Context<Self>) {
        if !self
            .categories
            .iter()
            .any(|category| category.id == category_id)
        {
            return;
        }
        if self.active_view_tab == tab_bar::ClipboardViewTab::Materials {
            self.materials.release_images(None, cx);
            self.materials.creating_gallery_group = false;
        }
        self.active_category_id = category_id;
        self.active_view_tab = if self.active_category_id
            == nxtools_clipboard::BUILTIN_FAVORITE_CATEGORY_ID
            && self.panel_prefs.ui_prefs.list_layout == nxtools_core::ClipboardListLayout::Single
        {
            tab_bar::ClipboardViewTab::Favorites
        } else {
            tab_bar::ClipboardViewTab::History
        };
        self.dismiss_preview_for_input("category_changed", cx);
        self.query_dispatch_generation = self.query_dispatch_generation.wrapping_add(1).max(1);
        self.search_pending = false;
        self.page_request_pending = false;
        let query = self.search_input.read(cx).value().to_string();
        let generation = self.query_dispatch_generation;
        self.request_entries(
            query,
            generation,
            0,
            ClipboardPageRequest::Replace,
            None,
            None,
            cx,
        );
        cx.notify();
    }

    fn active_category(&self) -> Option<&ClipboardCategory> {
        self.categories
            .iter()
            .find(|category| category.id == self.active_category_id)
    }

    fn category_source_choices(&self) -> Vec<String> {
        let mut choices = HashMap::new();
        for source in &self.source_process_names {
            let source = source.trim();
            if !source.is_empty() {
                choices
                    .entry(source.to_lowercase())
                    .or_insert_with(|| source.to_owned());
            }
        }
        for sources in self.category_sources.values() {
            for source in sources {
                let source = source.trim();
                if !source.is_empty() {
                    choices
                        .entry(source.to_lowercase())
                        .or_insert_with(|| source.to_owned());
                }
            }
        }
        let mut choices = choices.into_values().collect::<Vec<_>>();
        choices.sort_by_key(|source| source.to_lowercase());
        choices
    }

    fn toggle_category_editor_source(&mut self, process_name: &str, cx: &mut Context<Self>) {
        let process_name = process_name.trim().to_lowercase();
        if process_name.is_empty() {
            return;
        }
        let Some(editor) = self.category_editor.as_mut() else {
            return;
        };
        if !editor.selected_sources.remove(&process_name) {
            editor.selected_sources.insert(process_name);
        }
        cx.notify();
    }

    fn begin_category_editor(
        &mut self,
        category: Option<&ClipboardCategory>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = category
            .map(|category| category.name.clone())
            .unwrap_or_default();
        let category_id = category.map(|category| category.id.clone());
        let selected_sources = category_id
            .as_deref()
            .and_then(|category_id| self.category_sources.get(category_id))
            .cloned()
            .unwrap_or_default();
        self.editing_item_id = None;
        self.category_editor = Some(CategoryEditorState {
            category_id,
            selected_sources,
        });
        schedule_entity_update(
            self.application.clone(),
            |application, cx| application.dismiss_preview(cx),
            cx,
        );
        self.category_name_input
            .update(cx, |state, cx| state.set_value(value, window, cx));
        self.category_name_input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn cancel_category_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.category_editor = None;
        self.search_input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn save_category_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.category_editor.clone() else {
            return;
        };
        let name = self.category_name_input.read(cx).value().to_string();
        let selected_sources = editor.selected_sources.iter().cloned().collect::<Vec<_>>();
        let source_count = selected_sources.len();
        let operation_id = uuid::Uuid::new_v4();
        let category_id_for_log = editor.category_id.clone().unwrap_or_default();
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        let window_handle = window.window_handle();
        self.set_operation_status_for(operation_id, PanelStatus::Pending("正在保存分类…"), cx);
        info!(
            correlation_id = %operation_id,
            category_id = %category_id_for_log,
            source_count,
            "clipboard.category.save_started"
        );
        cx.spawn(async move |_, cx| {
            let result = async {
                let category = if let Some(category_id) = editor.category_id.as_deref() {
                    worker.rename_category_async(category_id, &name).await?
                } else {
                    worker.create_category_async(&name).await?
                };
                worker
                    .replace_category_sources_async(&category.id, &selected_sources)
                    .await?;
                Ok::<_, ClipboardHistoryError>(category)
            }
            .await;
            let _ = panel.update(cx, |panel, cx| {
                match result {
                    Ok(category) => {
                        info!(
                            correlation_id = %operation_id,
                            category_id = %category.id,
                            source_count,
                            "clipboard.category.save_completed"
                        );
                        panel.category_editor = None;
                        panel.active_category_id = category.id;
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Notice("分类已保存".into()),
                            cx,
                        );
                        panel.reload_categories(cx);
                        let panel_for_focus = cx.entity().downgrade();
                        cx.defer(move |cx| {
                            let _ = window_handle.update(cx, |_, window, app| {
                                let _ = panel_for_focus.update(app, |panel, cx| {
                                    panel.search_input.focus_handle(cx).focus(window, cx);
                                });
                            });
                        });
                    }
                    Err(error) => {
                        error!(
                            correlation_id = %operation_id,
                            category_id = %category_id_for_log,
                            source_count,
                            error = %error,
                            "clipboard.category.save_failed"
                        );
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Error(format!("保存分类失败：{error}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_category(&mut self, category_id: &str, cx: &mut Context<Self>) {
        let category_id = category_id.to_owned();
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        let operation_id = uuid::Uuid::new_v4();
        self.set_operation_status_for(operation_id, PanelStatus::Pending("正在删除分类…"), cx);
        cx.spawn(async move |_, cx| {
            let result = worker.delete_category_async(&category_id).await;
            let _ = panel.update(cx, |panel, cx| {
                match result {
                    Ok(()) => {
                        if panel.active_category_id == category_id {
                            panel.active_category_id = BUILTIN_ALL_CATEGORY_ID.into();
                        }
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Notice("分类已删除".into()),
                            cx,
                        );
                        panel.reload_categories(cx);
                    }
                    Err(error) => {
                        error!(%error, "failed to delete clipboard category");
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Error(format!("删除分类失败：{error}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reorder_category(
        &mut self,
        source_id: &str,
        target_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if target_id == Some(source_id) {
            return;
        }
        let current_ids = self
            .categories
            .iter()
            .map(|category| category.id.clone())
            .collect::<Vec<_>>();
        let Some(ordered_ids) = reordered_category_ids(&current_ids, source_id, target_id) else {
            return;
        };
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        let operation_id = uuid::Uuid::new_v4();
        self.set_operation_status_for(operation_id, PanelStatus::Pending("正在保存分类排序…"), cx);
        cx.spawn(async move |_, cx| {
            let result = worker.reorder_categories_async(&ordered_ids).await;
            let _ = panel.update(cx, |panel, cx| {
                match result {
                    Ok(categories) => {
                        panel.categories = categories;
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Notice("分类排序已保存".into()),
                            cx,
                        );
                    }
                    Err(error) => {
                        error!(%error, "failed to reorder clipboard categories");
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Error(format!("分类排序失败：{error}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_categories(&mut self, cx: &mut Context<Self>) {
        self.category_request_generation = self.category_request_generation.wrapping_add(1).max(1);
        let generation = self.category_request_generation;
        self.status = PanelStatus::Pending("正在加载分类…");
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = async {
                let categories = worker.categories_async().await?;
                let mut sources = HashMap::new();
                for category in categories
                    .iter()
                    .filter(|category| category.kind == ClipboardCategoryKind::Custom)
                {
                    let values = worker.category_sources_async(&category.id).await?;
                    sources.insert(
                        category.id.clone(),
                        values
                            .into_iter()
                            .map(|source| source.to_lowercase())
                            .collect(),
                    );
                }
                let source_process_names = worker.source_process_names_async().await?;
                Ok::<_, ClipboardHistoryError>((categories, sources, source_process_names))
            }
            .await;
            let _ = panel.update(cx, |panel, cx| {
                if panel.category_request_generation != generation {
                    return;
                }
                match result {
                    Ok((categories, sources, source_process_names)) => {
                        panel.categories = categories;
                        panel.category_sources = Rc::new(sources);
                        panel.source_process_names = source_process_names;
                        if !panel
                            .categories
                            .iter()
                            .any(|category| category.id == panel.active_category_id)
                        {
                            panel.active_category_id = BUILTIN_ALL_CATEGORY_ID.into();
                        }
                        panel.status = PanelStatus::Ready(String::new());
                        panel.refresh_entries(cx);
                    }
                    Err(error) => {
                        error!(%error, "failed to load clipboard categories");
                        panel.set_operation_status(
                            PanelStatus::Error("分类加载失败，请重试".into()),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_entries(&mut self, cx: &mut Context<Self>) {
        self.query_dispatch_generation = self.query_dispatch_generation.wrapping_add(1).max(1);
        self.search_pending = false;
        self.page_request_pending = false;
        let query = self.search_input.read(cx).value().to_string();
        let generation = self.query_dispatch_generation;
        self.request_entries(
            query,
            generation,
            0,
            ClipboardPageRequest::Replace,
            None,
            None,
            cx,
        );
        if self.panel_prefs.ui_prefs.list_layout != nxtools_core::ClipboardListLayout::Single {
            self.refresh_favorites_split_pane(cx);
        }
    }

    fn handle_item_action(
        &mut self,
        entry: &ClipboardItem,
        action: ClipboardItemAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.smart_paste.is_some() {
            return;
        }
        match action {
            ClipboardItemAction::SmartPaste => self.open_smart_paste(entry.id, window, cx),
            ClipboardItemAction::RunExtension { action } => {
                if self.summary_counts.contains_key(&entry.id) {
                    self.load_full_item_for_management(
                        entry.id,
                        ClipboardItemAction::RunExtension { action },
                        window,
                        cx,
                    );
                    return;
                }
                let Some(context) = crate::extensions::manual_actions::clipboard_context(entry)
                else {
                    return;
                };
                let origin = crate::extensions::manual_actions::ClipboardOrigin {
                    panel: cx.entity().downgrade(),
                    session_id: self.session_id,
                    window: window.window_handle(),
                    item_id: entry.id,
                };
                let source = origin.window;
                cx.defer(move |cx| {
                    let _ = source.update(cx, |_, window, cx| {
                        crate::extensions::manual_actions::invoke_selected(
                            "clipboard",
                            action,
                            context,
                            Some(origin),
                            window,
                            cx,
                        );
                    });
                });
            }
            ClipboardItemAction::Edit => self.begin_edit(entry, window, cx),
            ClipboardItemAction::RestoreOriginalText => {
                self.restore_original_text_item(entry.id, window, cx);
            }
            ClipboardItemAction::TogglePasteQueue => {
                if self.summary_counts.contains_key(&entry.id) {
                    self.load_full_item_for_management(
                        entry.id,
                        ClipboardItemAction::TogglePasteQueue,
                        window,
                        cx,
                    );
                    return;
                }
                let panel = cx.entity().downgrade();
                let entry = entry.clone();
                schedule_entity_update(
                    self.application.clone(),
                    move |application, cx| {
                        application.toggle_paste_queue_item(entry, Some(panel), cx);
                    },
                    cx,
                );
            }
            ClipboardItemAction::ToggleMultiSelect => {
                self.toggle_multi_select_item(entry.id, cx);
            }
            ClipboardItemAction::SelectMultiSelectRange => {
                self.select_multi_select_range(entry.id, cx);
            }
            ClipboardItemAction::ToggleTag { tag_id } => {
                self.toggle_item_tag(entry.id, tag_id, cx);
            }
            ClipboardItemAction::OpenTagManager => {
                self.open_tag_manager(window, cx);
            }
            ClipboardItemAction::EditNote => {
                self.begin_note_edit(entry.id, window, cx);
            }
            ClipboardItemAction::PinToScreen | ClipboardItemAction::WordSplit => {
                let start_word_split = action == ClipboardItemAction::WordSplit;
                if self.summary_counts.contains_key(&entry.id) {
                    self.load_full_item_for_management(entry.id, action, window, cx);
                    return;
                }
                let entry = entry.clone();
                schedule_entity_update(
                    self.application.clone(),
                    move |application, cx| {
                        application.open_sticky_note(entry, start_word_split, cx);
                    },
                    cx,
                );
            }
            ClipboardItemAction::SaveImageAs => {
                let panel = cx.entity().downgrade();
                let entry = entry.clone();
                let source_window_handle = native_window_handle(window).unwrap_or(0);
                schedule_entity_update(
                    self.application.clone(),
                    move |application, cx| {
                        application.request_save_clipboard_image_as(
                            entry,
                            source_window_handle,
                            Some(panel),
                            cx,
                        );
                    },
                    cx,
                );
            }
            ClipboardItemAction::SaveToGallery => {
                if entry.kind == ClipboardKind::Image && !entry.image_path.is_empty() {
                    self.save_clipboard_image_to_gallery(&entry.image_path, cx);
                }
            }
            ClipboardItemAction::QuickAction(quick_action) => {
                if self.summary_counts.contains_key(&entry.id) {
                    self.load_full_item_for_management(
                        entry.id,
                        ClipboardItemAction::QuickAction(quick_action),
                        window,
                        cx,
                    );
                    return;
                }
                let panel = cx.entity().downgrade();
                let entry = entry.clone();
                schedule_entity_update(
                    self.application.clone(),
                    move |application, cx| {
                        application.execute_text_quick_action(entry, quick_action, Some(panel), cx);
                    },
                    cx,
                );
            }
            ClipboardItemAction::RecognizeText => {
                if entry.kind != ClipboardKind::Image || entry.image_path.is_empty() {
                    self.set_operation_status(
                        PanelStatus::Error("仅支持对图片条目识别文字".into()),
                        cx,
                    );
                    cx.notify();
                    return;
                }
                self.dismiss_preview_for_input("ocr", cx);
                let operation_id = uuid::Uuid::new_v4();
                let item_id = entry.id;
                let image_path = PathBuf::from(&entry.image_path);
                let panel = cx.entity().downgrade();
                self.begin_ocr_status(operation_id, cx);
                schedule_entity_update(
                    self.application.clone(),
                    move |application, cx| {
                        application.start_clipboard_image_ocr(
                            item_id,
                            image_path,
                            panel,
                            operation_id,
                            cx,
                        );
                    },
                    cx,
                );
                cx.notify();
            }
            ClipboardItemAction::TogglePinned => {
                let worker = self.history_worker.clone();
                let panel = cx.entity().downgrade();
                let item_id = entry.id;
                let value = !entry.is_pinned;
                let operation_id = uuid::Uuid::new_v4();
                self.set_operation_status_for(
                    operation_id,
                    PanelStatus::Pending("正在更新置顶…"),
                    cx,
                );
                cx.spawn(async move |_, cx| {
                    let result = worker.set_pinned_async(item_id, value).await;
                    let _ = panel.update(cx, |panel, cx| {
                        match result {
                            Ok(_) => {
                                panel.set_operation_status_for(
                                    operation_id,
                                    PanelStatus::Notice(if value {
                                        "已置顶".into()
                                    } else {
                                        "已取消置顶".into()
                                    }),
                                    cx,
                                );
                                panel.refresh_entries(cx);
                            }
                            Err(error) => {
                                error!(%error, "failed to update clipboard pinned state");
                                panel.set_operation_status_for(
                                    operation_id,
                                    PanelStatus::Error(format!("置顶失败：{error}")),
                                    cx,
                                );
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ClipboardItemAction::ToggleFavorite => {
                let worker = self.history_worker.clone();
                let panel = cx.entity().downgrade();
                let item_id = entry.id;
                let value = !entry.is_favorite;
                let operation_id = uuid::Uuid::new_v4();
                self.set_operation_status_for(
                    operation_id,
                    PanelStatus::Pending("正在更新收藏…"),
                    cx,
                );
                cx.spawn(async move |_, cx| {
                    let result = worker.set_favorite_async(item_id, value).await;
                    let _ = panel.update(cx, |panel, cx| {
                        match result {
                            Ok(_) => {
                                panel.set_operation_status_for(
                                    operation_id,
                                    PanelStatus::Notice(if value {
                                        "已收藏".into()
                                    } else {
                                        "已取消收藏".into()
                                    }),
                                    cx,
                                );
                                panel.refresh_entries(cx);
                            }
                            Err(error) => {
                                error!(%error, "failed to update clipboard favorite state");
                                panel.set_operation_status_for(
                                    operation_id,
                                    PanelStatus::Error(format!("收藏失败：{error}")),
                                    cx,
                                );
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ClipboardItemAction::Delete => {
                let worker = self.history_worker.clone();
                let panel = cx.entity().downgrade();
                let item_id = entry.id;
                let operation_id = uuid::Uuid::new_v4();
                self.set_operation_status_for(operation_id, PanelStatus::Pending("正在删除…"), cx);
                cx.spawn(async move |_, cx| {
                    let result = worker
                        .soft_delete_async(item_id, nxtools_ipc::unix_time_ms())
                        .await;
                    let _ = panel.update(cx, |panel, cx| {
                        match result {
                            Ok(()) => {
                                panel.last_deleted_item_id = Some(item_id);
                                panel.multi_select.prune_item(item_id);
                                schedule_entity_update(
                                    panel.application.clone(),
                                    move |application, cx| {
                                        application.remove_from_paste_queue(item_id, cx);
                                    },
                                    cx,
                                );
                                panel.set_operation_status_for(
                                    operation_id,
                                    PanelStatus::Notice("已删除，可在底部撤销".into()),
                                    cx,
                                );
                                panel.refresh_entries(cx);
                            }
                            Err(error) => {
                                error!(%error, "failed to delete clipboard item");
                                panel.set_operation_status_for(
                                    operation_id,
                                    PanelStatus::Error(format!("删除失败：{error}")),
                                    cx,
                                );
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ClipboardItemAction::ToggleCategorySource {
                category_id,
                remove,
            } => {
                let process_name = entry.source.process_name.trim().to_owned();
                if process_name.is_empty() {
                    self.set_operation_status(
                        PanelStatus::Error("该条目没有可用的来源程序".into()),
                        cx,
                    );
                    cx.notify();
                    return;
                }
                let worker = self.history_worker.clone();
                let panel = cx.entity().downgrade();
                let operation_id = uuid::Uuid::new_v4();
                self.set_operation_status_for(
                    operation_id,
                    PanelStatus::Pending("正在更新来源分类…"),
                    cx,
                );
                cx.spawn(async move |_, cx| {
                    let result = if remove {
                        worker
                            .remove_category_source_async(&category_id, &process_name)
                            .await
                    } else {
                        worker
                            .add_category_source_async(&category_id, &process_name)
                            .await
                    };
                    let _ = panel.update(cx, |panel, cx| {
                        match result {
                            Ok(sources) => {
                                Rc::make_mut(&mut panel.category_sources).insert(
                                    category_id.clone(),
                                    sources
                                        .into_iter()
                                        .map(|source| source.to_lowercase())
                                        .collect(),
                                );
                                if panel.active_category_id == category_id {
                                    panel.refresh_entries(cx);
                                }
                                panel.set_operation_status_for(
                                    operation_id,
                                    PanelStatus::Notice(if remove {
                                        "已从分类移除来源".into()
                                    } else {
                                        "已将来源加入分类".into()
                                    }),
                                    cx,
                                );
                            }
                            Err(error) => {
                                error!(%error, "failed to update clipboard category source");
                                panel.set_operation_status_for(
                                    operation_id,
                                    PanelStatus::Error(format!("更新来源分类失败：{error}")),
                                    cx,
                                );
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn begin_edit(&mut self, entry: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if self.summary_counts.contains_key(&entry.id) {
            self.load_full_item_for_management(entry.id, ClipboardItemAction::Edit, window, cx);
            return;
        }
        if entry.kind != ClipboardKind::Text {
            self.set_operation_status(PanelStatus::Error("只有文本条目可以编辑".into()), cx);
            cx.notify();
            return;
        }
        self.category_editor = None;
        self.edit_generation = self.edit_generation.wrapping_add(1);
        self.edit_save_pending = None;
        self.editing_item_id = Some(entry.id);
        self.edit_input.update(cx, |state, cx| {
            state.set_value(entry.text.clone(), window, cx)
        });
        self.prepare_markdown_edit(&entry.text, window, cx);
        cx.notify();
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_generation = self.edit_generation.wrapping_add(1);
        self.edit_save_pending = None;
        self.full_item_request = None;
        self.editing_item_id = None;
        self.search_input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item_id) = self.editing_item_id else {
            return;
        };
        if self.edit_save_pending.is_some() {
            return;
        }
        if !self.edit_source_mode && self.edit_rich.read(cx).is_composing() {
            return;
        }
        if self.edit_source_mode
            && self.edit_input.update(cx, |state, cx| {
                state.marked_text_range(window, cx).is_some()
            })
        {
            return;
        }
        let text = self.markdown_edit_value(cx);
        if text == self.edit_original {
            self.cancel_edit(window, cx);
            return;
        }
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        let window_handle = window.window_handle();
        let operation_id = uuid::Uuid::new_v4();
        let edit_generation = self.edit_generation;
        self.edit_save_pending = Some(operation_id);
        let started = Instant::now();
        info!(event = "clipboard.edit.save.accepted", correlation_id = %operation_id, mode = if self.edit_source_mode { "source" } else { "rich" }, "clipboard edit save accepted");
        self.set_operation_status_for(operation_id, PanelStatus::Pending("正在保存文本…"), cx);
        cx.spawn(async move |_, cx| {
            let result = worker.set_edited_text_async(item_id, &text).await;
            info!(event = "clipboard.edit.save.completed", correlation_id = %operation_id, success = result.is_ok(), elapsed_ms = started.elapsed().as_millis(), "clipboard edit save completed");
            let _ = panel.update(cx, |panel, cx| {
                if panel.edit_generation != edit_generation || panel.edit_save_pending != Some(operation_id) || panel.editing_item_id != Some(item_id) {
                    return;
                }
                panel.edit_save_pending = None;
                match result {
                    Ok(_) => {
                        Rc::make_mut(&mut panel.edited_overlay_items).insert(item_id);
                        Rc::make_mut(&mut panel.html_previews).remove(&item_id);
                        panel.html_preview_pending.remove(&item_id);
                        // An accepted write may finish after the user has continued typing.
                        // Keep that newer draft open; only the submitted value is durable.
                        let draft_unchanged = panel.markdown_edit_value(cx) == text;
                        panel.edit_original = text.clone();
                        if !draft_unchanged {
                            panel.set_operation_status_for(operation_id, PanelStatus::Notice("已保存提交的文本，当前草稿仍有修改".into()), cx);
                            cx.notify();
                            return;
                        }
                        panel.editing_item_id = None;
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Notice("文本已保存（保留原格式，可随时还原）".into()),
                            cx,
                        );
                        panel.refresh_entries(cx);
                        let panel_for_focus = cx.entity().downgrade();
                        cx.defer(move |cx| {
                            let _ = window_handle.update(cx, |_, window, app| {
                                let _ = panel_for_focus.update(app, |panel, cx| {
                                    panel.search_input.focus_handle(cx).focus(window, cx);
                                });
                            });
                        });
                    }
                    Err(error) => {
                        warn!(event = "clipboard.edit.save.failed", correlation_id = %operation_id, "clipboard text save failed");
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Error(format!("保存失败：{error}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn restore_original_text_item(
        &mut self,
        item_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        let window_handle = window.window_handle();
        let operation_id = uuid::Uuid::new_v4();
        let started = Instant::now();
        info!(event = "clipboard.edit.restore.accepted", correlation_id = %operation_id, item_id);
        self.set_operation_status_for(
            operation_id,
            PanelStatus::Pending("正在还原原文与原格式…"),
            cx,
        );
        cx.spawn(async move |_, cx| {
            let result = worker.restore_original_text_async(item_id).await;
            info!(
                event = "clipboard.edit.restore.completed",
                correlation_id = %operation_id,
                item_id,
                success = result.is_ok(),
                elapsed_ms = started.elapsed().as_millis()
            );
            let _ = panel.update(cx, |panel, cx| {
                match result {
                    Ok(_) => {
                        Rc::make_mut(&mut panel.edited_overlay_items).remove(&item_id);
                        Rc::make_mut(&mut panel.html_previews).remove(&item_id);
                        panel.html_preview_pending.remove(&item_id);
                        if panel.editing_item_id == Some(item_id) {
                            panel.editing_item_id = None;
                        }
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Notice("已还原原文与原始格式".into()),
                            cx,
                        );
                        panel.refresh_entries(cx);
                        let panel_for_focus = cx.entity().downgrade();
                        cx.defer(move |cx| {
                            let _ = window_handle.update(cx, |_, window, app| {
                                let _ = panel_for_focus.update(app, |panel, cx| {
                                    panel.search_input.focus_handle(cx).focus(window, cx);
                                });
                            });
                        });
                    }
                    Err(error) => {
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Error(format!("还原失败：{error}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn preview_and_confirm_cleanup_rule(
        &mut self,
        rule: nxtools_core::ClipboardCleanupRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        let win = window.window_handle();
        let spec = crate::clipboard::quick_paste::cleanup_rule_to_spec(&rule);
        let now = nxtools_ipc::unix_time_ms();
        let operation_id = uuid::Uuid::new_v4();
        self.set_operation_status_for(
            operation_id,
            PanelStatus::Pending("正在预览清理命中数…"),
            cx,
        );
        cx.spawn(async move |_, cx| {
            let preview = worker.preview_cleanup_rule_async(spec.clone(), now).await;
            let _ = win.update(cx, |_, window, app| {
                let _ = panel.update(app, |panel, cx| {
                    if !panel.is_open {
                        return;
                    }
                    match preview {
                    Ok(report) => {
                        if report.eligible_ids.is_empty() {
                            panel.set_operation_status_for(
                                operation_id,
                                PanelStatus::Notice(format!(
                                    "「{}」命中 {} 条，受保护跳过后无可清理条目",
                                    report.rule_name, report.total_matched
                                )),
                                cx,
                            );
                            cx.notify();
                            return;
                        }
                        panel.status = PanelStatus::Ready(String::new());
                        let eligible_count = report.eligible_ids.len();
                        let protected_total = report.total_matched.saturating_sub(eligible_count);
                        let summary = format!(
                            "规则「{}」共命中 {} 条记录，其中 {} 条将被移入回收站，{} 条受保护保留（置顶 {} / 收藏 {} / 标签 {} / 备注 {}）。",
                            report.rule_name,
                            report.total_matched,
                            eligible_count,
                            protected_total,
                            report.protected_pinned,
                            report.protected_favorites,
                            report.protected_tagged,
                            report.protected_noted,
                        );
                        let eligible_ids = report.eligible_ids;
                        let worker_apply = panel.history_worker.clone();
                        let panel_apply = cx.entity().downgrade();
                        let app_apply = panel.application.clone();
                        let rule_name = report.rule_name;
                        window.open_dialog(cx, move |dialog, _, cx| {
                            let dialog = dialog.bg(crate::theme::overlay_background(cx));
                            let spec_apply = spec.clone();
                            let eligible_ids = eligible_ids.clone();
                            let worker_apply = worker_apply.clone();
                            let panel_apply = panel_apply.clone();
                            let app_apply = app_apply.clone();
                            let rule_name = rule_name.clone();
                            dialog
                                .title(format!("确认执行清理 · {rule_name}"))
                                .child(div().text_sm().child(summary.clone()))
                                .footer(
                                    gpui_kit::component::dialog::DialogFooter::new()
                                        .child(
                                            gpui_kit::component::dialog::DialogClose::new()
                                                .trigger(|b| b.label("取消")),
                                        )
                                        .child(
                                            gpui_kit::component::dialog::DialogAction::new().child(
                                                Button::new("clipboard-confirm-rule-cleanup")
                                                    .danger()
                                                    .label("确认清理")
                                                    .on_click(move |_, window, cx| {
                                                        window.close_dialog(cx);
                                                        let spec_apply = spec_apply.clone();
                                                        let eligible_ids = eligible_ids.clone();
                                                        let worker_apply = worker_apply.clone();
                                                        let panel_apply = panel_apply.clone();
                                                        let app_apply = app_apply.clone();
                                                        let rule_name = rule_name.clone();
                                                        let apply_now = nxtools_ipc::unix_time_ms();
                                                        cx.spawn(async move |cx| {
                                                            let res = worker_apply
                                                                .apply_cleanup_rule_async(
                                                                    spec_apply,
                                                                    eligible_ids,
                                                                    apply_now,
                                                                )
                                                                .await;
                                                            let _ = panel_apply.update(cx, |panel, cx| {
                                                                match res {
                                                                    Ok(done) => {
                                                                        if !done.deleted_ids.is_empty() {
                                                                            let deleted = done.deleted_ids;
                                                                            schedule_entity_update(
                                                                                app_apply.clone(),
                                                                                move |app, cx| {
                                                                                    app.prune_deleted_items(&deleted, cx);
                                                                                },
                                                                                cx,
                                                                            );
                                                                        }
                                                                        panel.set_operation_status(
                                                                            PanelStatus::Notice(format!(
                                                                                "「{rule_name}」已清理 {} 条{}",
                                                                                done.soft_deleted,
                                                                                if done.skipped_changed > 0 {
                                                                                    format!(
                                                                                        "（跳过 {} 条变动项）",
                                                                                        done.skipped_changed
                                                                                    )
                                                                                } else {
                                                                                    String::new()
                                                                                }
                                                                            )),
                                                                            cx,
                                                                        );
                                                                        panel.refresh_entries(cx);
                                                                    }
                                                                    Err(err) => {
                                                                        panel.set_operation_status(
                                                                            PanelStatus::Error(format!(
                                                                                "清理失败：{err}"
                                                                            )),
                                                                            cx,
                                                                        );
                                                                    }
                                                                }
                                                                cx.notify();
                                                            });
                                                        })
                                                        .detach();
                                                    }),
                                            ),
                                        ),
                                )
                        });
                    }
                    Err(error) => {
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Error(format!("规则预览失败：{error}")),
                            cx,
                        );
                        cx.notify();
                    }
                }
                });
            });
        })
        .detach();
    }

    pub(super) fn preview_and_confirm_invalid_files(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        let win = window.window_handle();
        let operation_id = uuid::Uuid::new_v4();
        self.set_operation_status_for(
            operation_id,
            PanelStatus::Pending("正在扫描失效文件项…"),
            cx,
        );
        cx.spawn(async move |_, cx| {
            let preview = worker.preview_invalid_file_items_async(true, true).await;
            let _ = win.update(cx, |_, window, app| {
                let _ = panel.update(app, |panel, cx| {
                    if !panel.is_open {
                        return;
                    }
                    match preview {
                    Ok(report) => {
                        if report.invalid_ids.is_empty() {
                            panel.set_operation_status_for(
                                operation_id,
                                PanelStatus::Notice(format!(
                                    "共扫描 {} 条文件记录，未发现可清理的失效文件项（受保护 {} 条）",
                                    report.total_file_items, report.protected_count
                                )),
                                cx,
                            );
                            cx.notify();
                            return;
                        }
                        panel.status = PanelStatus::Ready(String::new());
                        let invalid_count = report.invalid_ids.len();
                        let summary = format!(
                            "共扫描 {} 条文件记录，发现 {} 条源路径已全部失效的条目（另有 {} 条置顶/收藏项受保护保留）。确认移入回收站？",
                            report.total_file_items, invalid_count, report.protected_count
                        );
                        let invalid_ids = report.invalid_ids;
                        let worker_apply = panel.history_worker.clone();
                        let panel_apply = cx.entity().downgrade();
                        let app_apply = panel.application.clone();
                        window.open_dialog(cx, move |dialog, _, cx| {
                            let dialog = dialog.bg(crate::theme::overlay_background(cx));
                            let invalid_ids = invalid_ids.clone();
                            let worker_apply = worker_apply.clone();
                            let panel_apply = panel_apply.clone();
                            let app_apply = app_apply.clone();
                            dialog
                                .title("清理失效文件项")
                                .child(div().text_sm().child(summary.clone()))
                                .footer(
                                    gpui_kit::component::dialog::DialogFooter::new()
                                        .child(
                                            gpui_kit::component::dialog::DialogClose::new()
                                                .trigger(|b| b.label("取消")),
                                        )
                                        .child(
                                            gpui_kit::component::dialog::DialogAction::new().child(
                                                Button::new("clipboard-confirm-invalid-files")
                                                    .danger()
                                                    .label("确认清理")
                                                    .on_click(move |_, window, cx| {
                                                        window.close_dialog(cx);
                                                        let invalid_ids = invalid_ids.clone();
                                                        let worker_apply = worker_apply.clone();
                                                        let panel_apply = panel_apply.clone();
                                                        let app_apply = app_apply.clone();
                                                        let now = nxtools_ipc::unix_time_ms();
                                                        cx.spawn(async move |cx| {
                                                            let res = worker_apply
                                                                .cleanup_invalid_file_items_async(
                                                                    invalid_ids,
                                                                    true,
                                                                    true,
                                                                    now,
                                                                )
                                                                .await;
                                                            let _ = panel_apply.update(cx, |panel, cx| {
                                                                match res {
                                                                    Ok(done) => {
                                                                        if !done.deleted_ids.is_empty() {
                                                                            let deleted = done.deleted_ids;
                                                                            schedule_entity_update(
                                                                                app_apply.clone(),
                                                                                move |app, cx| {
                                                                                    app.prune_deleted_items(&deleted, cx);
                                                                                },
                                                                                cx,
                                                                            );
                                                                        }
                                                                        panel.set_operation_status(
                                                                            PanelStatus::Notice(format!(
                                                                                "已清理 {} 条失效文件项",
                                                                                done.soft_deleted
                                                                            )),
                                                                            cx,
                                                                        );
                                                                        panel.refresh_entries(cx);
                                                                    }
                                                                    Err(err) => {
                                                                        panel.set_operation_status(
                                                                            PanelStatus::Error(format!(
                                                                                "清理失败：{err}"
                                                                            )),
                                                                            cx,
                                                                        );
                                                                    }
                                                                }
                                                                cx.notify();
                                                            });
                                                        })
                                                        .detach();
                                                    }),
                                            ),
                                        ),
                                )
                        });
                    }
                    Err(error) => {
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Error(format!("扫描失效文件失败：{error}")),
                            cx,
                        );
                        cx.notify();
                    }
                    }
                });
            });
        })
        .detach();
    }

    fn restore_last_deleted(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.last_deleted_item_id else {
            return;
        };
        let worker = self.history_worker.clone();
        let panel = cx.entity().downgrade();
        let operation_id = uuid::Uuid::new_v4();
        self.set_operation_status_for(operation_id, PanelStatus::Pending("正在撤销删除…"), cx);
        cx.spawn(async move |_, cx| {
            let result = worker.restore_async(item_id).await;
            let _ = panel.update(cx, |panel, cx| {
                match result {
                    Ok(_) => {
                        panel.last_deleted_item_id = None;
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Notice("已撤销删除".into()),
                            cx,
                        );
                        panel.refresh_entries(cx);
                    }
                    Err(error) => {
                        error!(%error, "failed to restore clipboard item");
                        panel.set_operation_status_for(
                            operation_id,
                            PanelStatus::Error(format!("撤销删除失败：{error}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn activate_entry(
        &mut self,
        entry: &ClipboardItem,
        action: ClipboardAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_entry_correlated(entry, action, window, uuid::Uuid::new_v4(), cx);
    }

    fn activate_entry_correlated(
        &mut self,
        entry: &ClipboardItem,
        action: ClipboardAction,
        _window: &mut Window,
        action_operation_id: uuid::Uuid,
        cx: &mut Context<Self>,
    ) {
        if self.pending_action.is_some() || self.pending_action_started_at.is_some() {
            let operation_id = self
                .pending_action
                .map(|(id, _, _)| id)
                .or_else(|| self.pending_action_started_at.map(|(id, _)| id))
                .expect("pending clipboard action identity");
            self.set_operation_status_for(
                operation_id,
                PanelStatus::Pending("正在等待剪贴板操作结果…"),
                cx,
            );
            cx.notify();
            return;
        }
        let smart = self.smart_dispatch(action_operation_id);
        if self.smart_paste.is_some() && smart.is_none() {
            return;
        }
        self.dismiss_preview_for_input("item_action", cx);
        if action == ClipboardAction::WithoutLineBreaks && entry.kind != ClipboardKind::Text {
            self.set_operation_status(PanelStatus::Error("去换行仅适用于文本条目".into()), cx);
            cx.notify();
            return;
        }
        if action != ClipboardAction::CopyOnly && self.target.window_handle == 0 {
            self.set_operation_status(PanelStatus::Error("原目标窗口已经不可用".into()), cx);
            cx.notify();
            return;
        }
        let worker = self.history_worker.clone();
        let action_query_generation = self.query_dispatch_generation;
        // Smart Paste has already hydrated and transformed the source. Recheck its
        // identity without replacing the previewed text with the original row.
        let hydrate_full_item = smart.is_none() && self.summary_counts.contains_key(&entry.id);
        let application = self.application.clone();
        let panel = cx.entity().downgrade();
        let entry = entry.clone();
        let target = self.target.clone();
        self.set_operation_status_for(
            action_operation_id,
            PanelStatus::Pending(if action == ClipboardAction::CopyOnly {
                "正在复制…"
            } else {
                "正在粘贴…"
            }),
            cx,
        );
        self.pending_action = Some((action_operation_id, action, entry.id));
        self.pending_action_started_at = Some((action_operation_id, Instant::now()));
        info!(
            event = "clipboard.action.started",
            session_id = %self.session_id,
            correlation_id = %action_operation_id,
            operation_id = %action_operation_id,
            item_id = entry.id,
            ?action,
            "clipboard action preparation started"
        );
        let panel_for_timeout = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(CLIPBOARD_ACTION_TIMEOUT)
                .await;
            let _ = panel_for_timeout.update(cx, |panel, cx| {
                if panel
                    .pending_action_started_at
                    .is_some_and(|(operation_id, _)| operation_id == action_operation_id)
                {
                    let elapsed_ms = panel
                        .pending_action_started_at
                        .map(|(_, started_at)| started_at.elapsed().as_millis());
                    panel.end_smart_paste("timeout", cx);
                    panel.pending_action = None;
                    panel.pending_action_started_at = None;
                    panel.set_operation_status_for(
                        action_operation_id,
                        PanelStatus::Error("剪贴板操作超时，请重试".into()),
                        cx,
                    );
                    warn!(
                        event = "clipboard.action.failed",
                        session_id = %panel.session_id,
                        correlation_id = %action_operation_id,
                        operation_id = %action_operation_id,
                        failure_kind = "timeout",
                        elapsed_ms = elapsed_ms.unwrap_or_default(),
                        "clipboard action timed out"
                    );
                    cx.notify();
                }
            });
        })
        .detach();
        cx.spawn(async move |_, cx| {
            let result = async {
                if let Some(route) = &smart {
                    route.recheck(&worker).await?;
                }
                let (entry, native_formats) = if hydrate_full_item {
                    let (item, formats) = worker
                        .action_item_async(entry.id)
                        .await
                        .map_err(anyhow::Error::from)?;
                    (
                        item,
                        if matches!(
                            action,
                            ClipboardAction::OriginalPaste | ClipboardAction::CopyOnly
                        ) {
                            formats
                        } else {
                            Vec::new()
                        },
                    )
                } else {
                    let formats = if matches!(
                        action,
                        ClipboardAction::OriginalPaste | ClipboardAction::CopyOnly
                    ) {
                        worker
                            .native_formats_async(entry.id)
                            .await
                            .map_err(anyhow::Error::from)?
                    } else {
                        Vec::new()
                    };
                    (entry.clone(), formats)
                };
                let route_is_current =
                    panel
                        .update(cx, |panel, _| {
                            panel.pending_action == Some((action_operation_id, action, entry.id))
                                && panel.is_open
                                && panel.query_dispatch_generation == action_query_generation
                                && !panel.search_pending
                                && (smart.is_none() || (panel.smart_current(action_operation_id)
                                    && panel.smart_paste_text() == Some(entry.text.as_str())))
                                && panel.pending_action_started_at.is_some_and(
                                    |(operation_id, _)| operation_id == action_operation_id,
                                )
                        })
                        .unwrap_or(false);
                if !route_is_current {
                    return Ok(None);
                }
                application
                    .update(cx, |application, _| {
                        if let Some(route) = &smart {
                            application.validate_smart_paste(route.session, &route.queue, route.ocr)?;
                        }
                        application.send_clipboard_action_with_native_formats(
                            &entry,
                            &target,
                            action,
                            native_formats,
                            action_operation_id,
                        )
                    })
                    .map_err(|error| anyhow::anyhow!("clipboard application unavailable: {error}"))
                    .and_then(|result| result.map(Some))
            }
            .await;
            let _ = panel.update(cx, |panel, cx| {
                if panel
                    .pending_action_started_at
                    .is_none_or(|(operation_id, _)| operation_id != action_operation_id)
                {
                    return;
                }
                match result {
                    Ok(Some(command_id)) => {
                        debug_assert_eq!(command_id, action_operation_id);
                        panel.smart_sent(command_id);
                    }
                    Ok(None) => {
                        info!(event = "clipboard.action.cancelled", correlation_id = %action_operation_id,
                            session_id = %panel.session_id, reason = "route_superseded",
                            elapsed_ms = panel.pending_action_started_at.map(|(_, at)| at.elapsed().as_millis() as u64).unwrap_or_default());
                        panel.end_smart_paste("route_superseded", cx);
                        panel.pending_action = None;
                        panel.pending_action_started_at = None;
                        panel.status = PanelStatus::Ready(String::new());
                    }
                    Err(error) => {
                        let elapsed_ms = panel
                            .pending_action_started_at
                            .map(|(_, started_at)| started_at.elapsed().as_millis())
                            .unwrap_or_default();
                        panel.end_smart_paste("preparation_or_dispatch_failed", cx);
                        panel.pending_action = None;
                        panel.pending_action_started_at = None;
                        warn!(
                            event = "clipboard.action.failed",
                            correlation_id = %action_operation_id,
                            operation_id = %action_operation_id,
                            session_id = %panel.session_id,
                            item_id = entry.id,
                            ?action,
                            failure_kind = "preparation_or_dispatch",
                            error_present = true,
                            elapsed_ms,
                            "clipboard action failed before terminal result"
                        );
                        panel.set_operation_status_for(
                            action_operation_id,
                            PanelStatus::Error(format!("无法粘贴：{error}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn handle_command_result(
        &mut self,
        correlation_id: uuid::Uuid,
        result: PlatformCommandResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((pending_id, action, item_id)) = self.pending_action else {
            return;
        };
        if pending_id != correlation_id {
            return;
        }
        let elapsed_ms = self
            .pending_action_started_at
            .take()
            .map(|(_, started_at)| started_at.elapsed().as_millis());
        self.pending_action = None;
        self.end_smart_paste(
            if result.success {
                "success"
            } else {
                "platform_failed"
            },
            cx,
        );
        if result.success {
            info!(
                event = "clipboard.action.completed",
                correlation_id = %correlation_id,
                session_id = %self.session_id,
                item_id,
                ?action,
                elapsed_ms = elapsed_ms.unwrap_or_default(),
                "clipboard action completed"
            );
            let worker = self.history_worker.clone();
            let panel = (action == ClipboardAction::CopyOnly).then(|| cx.entity().downgrade());
            cx.spawn(async move |_, cx| {
                let result = worker
                    .mark_used_async(item_id, nxtools_ipc::unix_time_ms())
                    .await;
                if let Err(error) = result {
                    warn!(%error, item_id, "clipboard action succeeded but usage could not be recorded");
                }
                if let Some(panel) = panel {
                    let _ = panel.update(cx, |panel, cx| panel.refresh_entries(cx));
                }
            })
            .detach();
            if action == ClipboardAction::CopyOnly {
                self.set_operation_status_for(
                    correlation_id,
                    PanelStatus::Notice("已复制".into()),
                    cx,
                );
                window.activate_window();
                cx.notify();
            } else if self.fixed_display {
                // Native paste already restored the target. Do not reactivate this panel.
                cx.notify();
            } else {
                self.close_with_reason(
                    window,
                    cx,
                    PopupCloseReason::PasteSuccess {
                        command_id: correlation_id,
                    },
                );
            }
        } else {
            warn!(
                event = "clipboard.action.failed",
                correlation_id = %correlation_id,
                session_id = %self.session_id,
                item_id,
                ?action,
                failure_kind = "platform_result",
                error_present = result.error.is_some(),
                native_error_code = ?result.native_error_code,
                elapsed_ms = elapsed_ms.unwrap_or_default(),
                "clipboard action failed"
            );
            let reason = result.error.unwrap_or_else(|| "Windows 未返回原因".into());
            self.set_operation_status_for(
                correlation_id,
                PanelStatus::Error(format!("粘贴失败：{}", reason)),
                cx,
            );
            window.activate_window();
            cx.notify();
        }
    }

    pub(crate) fn handle_hide_failure(
        &mut self,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_open = true;
        self.set_operation_status(PanelStatus::Error(format!("隐藏面板失败：{reason}")), cx);
        window.activate_window();
        self.focus_search_input(window, cx);
        cx.notify();
    }

    pub(crate) fn handle_topmost_failure(
        &mut self,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_operation_status(PanelStatus::Error(format!("面板置顶失败：{reason}")), cx);
        window.activate_window();
        cx.notify();
    }

    pub(crate) fn handle_foreground_changed(
        &mut self,
        popup_window_handle: i64,
        preview_window_handle: i64,
        foreground: &nxtools_protocol::ForegroundContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fixed_display {
            if foreground.window_handle != popup_window_handle
                && foreground.window_handle != preview_window_handle
                && foreground.process_id != std::process::id()
                && foreground.window_handle != 0
                && !is_transient_foreground_host(&foreground.process_name)
            {
                if &self.target != foreground {
                    self.invalidate_smart_route(cx);
                }
                self.target = foreground.clone();
                self.dismiss_preview_for_input("fixed_focus_left", cx);
            }
            return;
        }
        if crate::notifications::screen::owns_native_window(foreground.window_handle, cx) {
            return;
        }
        if components::native_context_menu::active(window, cx) {
            return;
        }
        // Cross-process foreground snapshots may precede GPUI activation delivery
        // or arrive after this panel regained focus. Recheck only this same session
        // next turn instead of hiding an actively used panel from a stale snapshot.
        if window.is_window_active() && foreground.window_handle != popup_window_handle {
            let panel = cx.entity().downgrade();
            let popup_window = window.window_handle();
            let session_id = self.session_id;
            let foreground = foreground.clone();
            cx.defer(move |cx| {
                let _ = popup_window.update(cx, |_, window, app| {
                    let _ = panel.update(app, |panel, cx| {
                        if panel.session_id == session_id && !window.is_window_active() {
                            panel.handle_foreground_changed(
                                popup_window_handle,
                                preview_window_handle,
                                &foreground,
                                window,
                                cx,
                            );
                        }
                    });
                });
            });
            return;
        }
        if self
            .panel_prefs
            .is_edge_hide_disabled_for(&foreground.process_name)
        {
            if foreground.window_handle != popup_window_handle
                && foreground.window_handle != preview_window_handle
                && foreground.process_id != std::process::id()
                && foreground.window_handle != 0
                && !is_transient_foreground_host(&foreground.process_name)
            {
                if &self.target != foreground {
                    self.invalidate_smart_route(cx);
                }
                self.target = foreground.clone();
                self.dismiss_preview_for_input("edge_hide_disabled_focus_left", cx);
            }
            return;
        }
        let dismiss = PopupDismissContext {
            popup_window_handle,
            preview_window_handle,
            current_process_id: std::process::id(),
            paste_pending: self.pending_action.is_some(),
            is_open: self.is_open,
        };
        if should_hide_for_foreground_change(
            dismiss,
            foreground.window_handle,
            foreground.process_id,
            &foreground.process_name,
            Instant::now() < self.hide_suppressed_until,
        ) {
            self.close_with_reason(
                window,
                cx,
                PopupCloseReason::Foreground {
                    window_handle: foreground.window_handle,
                    process_id: foreground.process_id,
                    process_name: foreground.process_name.clone(),
                },
            );
            return;
        }
        if foreground_kept_panel_without_focus(
            dismiss,
            foreground.window_handle,
            foreground.process_id,
            &foreground.process_name,
        ) {
            // A transient text-services host took the foreground while the user
            // keeps interacting with the panel. Re-assert topmost without
            // activation so the panel cannot sink below the new foreground.
            let application = self.application.clone();
            schedule_entity_update(
                application,
                move |application, _cx| {
                    application.reassert_popup_topmost(popup_window_handle);
                },
                cx,
            );
        }
    }

    pub(crate) fn handle_pointer_pressed(
        &mut self,
        press: PopupPointerPressContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fixed_display
            || self
                .panel_prefs
                .is_edge_hide_disabled_for(&self.target.process_name)
        {
            return;
        }
        if crate::notifications::screen::owns_native_window(press.pressed_root_window_handle, cx) {
            return;
        }
        if components::native_context_menu::active(window, cx) {
            return;
        }
        let dismiss = PopupDismissContext {
            popup_window_handle: press.popup_window_handle,
            preview_window_handle: press.preview_window_handle,
            current_process_id: std::process::id(),
            paste_pending: self.pending_action.is_some(),
            is_open: self.is_open,
        };
        if should_hide_for_pointer_press_with_session(
            dismiss,
            press.pressed_root_window_handle,
            press.pressed_process_id,
            press.popup_requested_at_unix_ms,
            press.popup_event_sequence,
            press.pressed_at_unix_ms,
            press.pressed_event_sequence,
        ) {
            self.close_with_reason(
                window,
                cx,
                PopupCloseReason::Pointer {
                    window_handle: press.pressed_window_handle,
                    root_window_handle: press.pressed_root_window_handle,
                    process_id: press.pressed_process_id,
                },
            );
        }
    }

    pub(crate) fn close_from_native_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fixed_display {
            self.close_with_reason(window, cx, PopupCloseReason::Escape);
        }
    }

    pub(crate) fn close_with_reason(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        reason: PopupCloseReason,
    ) {
        if !self.is_open {
            return;
        }
        let Some(window_handle) = native_window_handle(window) else {
            warn!(
                session_id = %self.session_id,
                reason = reason.kind(),
                "clipboard.popup.close_failed"
            );
            self.set_operation_status(
                PanelStatus::Error("无法隐藏面板：窗口句柄不可用".into()),
                cx,
            );
            cx.notify();
            return;
        };
        let popup_window = window.window_handle();
        let session_id = self.session_id;
        let final_viewport = window.viewport_size();
        self.is_open = false;
        self.end_smart_paste("panel_closed", cx);
        self.fixed_display = false;
        self.active_ocr_operation = None;
        self.full_item_request = None;
        self.new_favorite_open = false;
        self.reorder_state.cancel();
        self.info_row_state.reset();
        self.list_smooth_scroll.reset();
        self.heat_scrollbar.clear_on_exit();
        self.materials.creating_gallery_group = false;
        self.materials.release_images(Some(window), cx);
        self.extension_feedback.clear();
        if let Some(center) = crate::notifications::current(cx) {
            cx.defer(move |cx| {
                center.update(cx, |center, cx| center.dismiss_window(popup_window, cx))
            });
        }
        window.close_all_dialogs(cx);
        components::project_menu::dismiss_window(window, cx);
        let application = self.application.clone();
        let panel = cx.entity().downgrade();
        schedule_entity_update(
            application,
            move |application, cx| {
                application.observe_panel_size(session_id, popup_window, final_viewport, cx);
                application.dismiss_preview(cx);
                let result =
                    application.hide_popup(popup_window, window_handle, session_id, reason);
                if let Err(error) = result {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.is_open = true;
                        panel.set_operation_status(
                            PanelStatus::Error(format!("无法隐藏面板：{error}")),
                            cx,
                        );
                        cx.notify();
                    });
                    // Recover GPUI input focus only after both application and
                    // panel leases are released; a stale close cannot refocus.
                    let panel = panel.clone();
                    cx.defer(move |cx| {
                        let _ = popup_window.update(cx, |_, window, cx| {
                            let _ = panel.update(cx, |panel, cx| {
                                if panel.session_id == session_id && panel.is_open {
                                    panel.focus_search_input(window, cx);
                                }
                            });
                        });
                    });
                }
            },
            cx,
        );
    }
}

impl Render for ClipboardPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "profiling-tracy")]
        let _trace_span = tracing::info_span!(
            "gpui.ClipboardPanel.render",
            entries = self.entries.borrow().len(),
            tab = ?self.active_view_tab
        )
        .entered();
        crate::profiling::frame_mark();
        crate::theme::observe_theme(window, cx);
        self.theme = Theme::active(cx);
        if self.smart_paste.is_some() {
            return self.render_smart_paste(window, cx);
        }
        if window.focused(cx).is_none() && self.search_input_ready(window, cx) {
            self.focus_search_input(window, cx);
        }
        let theme = self.theme;
        let viewport_size = window.viewport_size();
        let viewport_width = viewport_size.width.as_f32();
        let layout_mode = self.responsive_layout_mode(window);
        let horizontal_mode = layout_mode == tab_bar::ResponsiveLayoutMode::HorizontalEdge;
        let wide_sidebar = layout_mode == tab_bar::ResponsiveLayoutMode::WideSidebar;
        let split_layout =
            if horizontal_mode || self.active_view_tab == tab_bar::ClipboardViewTab::Materials {
                nxtools_core::ClipboardListLayout::Single
            } else {
                self.panel_prefs.ui_prefs.list_layout
            };
        if split_layout != nxtools_core::ClipboardListLayout::Single
            && !self.favorites_split_initialized
        {
            self.favorites_split_initialized = true;
            let panel = cx.entity().downgrade();
            schedule_entity_update(
                panel,
                |panel, cx| panel.refresh_favorites_split_pane(cx),
                cx,
            );
        }
        let split_ratio = self.effective_split_ratio();
        let animations_enabled = crate::ui::motion::motion_allowed(cx);

        self.list_smooth_scroll.set_axis(if horizontal_mode {
            gpui_kit::Axis::Horizontal
        } else {
            gpui_kit::Axis::Vertical
        });
        let smooth_moved = if horizontal_mode {
            self.list_smooth_scroll
                .advance(&self.horizontal_scroll, window)
        } else {
            self.list_smooth_scroll.advance(&self.list_scroll, window)
        };
        if smooth_moved {
            self.sync_after_programmatic_scroll(horizontal_mode, cx);
        }

        let frame_now = Instant::now();
        let (info_row_progress, moved_info_rows, info_row_animating) =
            self.info_row_state.frame(frame_now);
        for idx in moved_info_rows {
            self.list_scroll.remeasure_items(idx..idx + 1);
        }
        if info_row_animating {
            window.request_animation_frame();
        }
        if animations_enabled
            && let Some(target_idx) = self.reorder_state.target_index
            && self
                .reorder_state
                .displacement_for_index(target_idx, 56.0, true, frame_now)
                .1
        {
            window.request_animation_frame();
        }

        let modifier_actions = self.modifier_actions;
        let text_card_max_height = self.text_card_max_height;
        let item_display_config = self.panel_prefs.ui_prefs.item_display;
        let entries_empty = self.entries.borrow().is_empty();
        let search_query = self.search_input.read(cx).value().trim().to_owned();
        let search_loading = self.search_pending;
        let page_loading = self.page_request_pending;
        let query_failed = self.query_error.is_some();
        let query_error_message = self
            .query_error
            .clone()
            .unwrap_or_else(|| "剪贴板查询失败".into());
        let summary = self
            .active_category()
            .map(|category| category.name.clone())
            .unwrap_or_else(|| "全部".into());
        let selected_entry_index = self.selected_entry_index;
        let header_summary = clipboard_header_summary(&summary, self.total_entries);
        let modifier_action = self.active_modifier_action;
        let extra_header_badges_px = if modifier_action.is_some() { 84.0 } else { 0.0 }
            + if page_loading { 88.0 } else { 0.0 };
        let show_header_summary = header_summary_fits(
            &header_summary,
            viewport_width - 236.0 - extra_header_badges_px,
        );
        let is_scrolled = self.list_is_scrolled || self.window_start_offset > 0;
        let is_editing = self.editing_item_id.is_some();
        let is_editing_category = self.category_editor.is_some();
        let category_editor_title = self
            .category_editor
            .as_ref()
            .map(|editor| {
                if editor.category_id.is_some() {
                    "重命名分类"
                } else {
                    "新建分类"
                }
            })
            .unwrap_or("新建分类");
        let category_source_choices = if is_editing_category {
            self.category_source_choices()
        } else {
            Vec::new()
        };
        let selected_category_sources = self
            .category_editor
            .as_ref()
            .map(|editor| editor.selected_sources.clone())
            .unwrap_or_default();
        let can_undo_delete = self.last_deleted_item_id.is_some();
        let sidebar_width_deduction = if wide_sidebar {
            if self.sidebar_collapsed { 44.0 } else { 112.0 }
        } else {
            0.0
        };
        let split_width_factor = if split_layout == nxtools_core::ClipboardListLayout::SideBySide {
            split_ratio
        } else {
            1.0
        };
        let list_width = panel_list_width(
            ((viewport_width - sidebar_width_deduction) * split_width_factor).max(160.0),
        );
        if self.list_width > 0.0 && (self.list_width - list_width).abs() > 0.5 {
            let scroll_top = self.list_scroll.logical_scroll_top();
            self.list_scroll.reset(self.entries.borrow().len());
            self.list_scroll.scroll_to(scroll_top);
            self.list_is_scrolled = scroll_top.item_ix > 0 || scroll_top.offset_in_item > px(1.0);
        }
        self.list_width = list_width;
        // The shared result row supplies 7px on each side; image wells also
        // carry 4px inset each side. Keep the aspect-ratio budget aligned.
        let available_image_width = (list_width - 22.0).max(28.0);
        let mut segmented_nav =
            Some(self.render_segmented_navigation(layout_mode, viewport_width, cx));
        let materials_pane = (self.active_view_tab == tab_bar::ClipboardViewTab::Materials)
            .then(|| self.render_materials_pane(window, cx));
        let heat_scrollbar_overlay = if materials_pane.is_none() {
            Some(self.render_heat_scrollbar_overlay(
                if horizontal_mode {
                    gpui_kit::Axis::Horizontal
                } else {
                    gpui_kit::Axis::Vertical
                },
                cx,
            ))
        } else {
            None
        };
        let floating_toolbar_overlay = if materials_pane.is_none() {
            Some(self.render_draggable_floating_toolbar(horizontal_mode, is_scrolled, cx))
        } else {
            None
        };
        let split_divider_el = match split_layout {
            nxtools_core::ClipboardListLayout::SideBySide => {
                Some(self.render_split_divider(true, cx))
            }
            nxtools_core::ClipboardListLayout::Stacked => {
                Some(self.render_split_divider(false, cx))
            }
            nxtools_core::ClipboardListLayout::Single => None,
        };
        let favorites_split_el = (split_layout != nxtools_core::ClipboardListLayout::Single)
            .then(|| self.render_favorites_pane_column(available_image_width, cx));
        let new_favorite_overlay = self
            .new_favorite_open
            .then(|| self.render_new_favorite_overlay(cx));
        let drag_move_panel = cx.entity().downgrade();
        let drag_up_panel = cx.entity().downgrade();
        let drag_up_out_panel = cx.entity().downgrade();
        let custom_strip_categories: Vec<ClipboardCategory> = if self
            .categories
            .iter()
            .any(|category| category.kind == ClipboardCategoryKind::Custom)
        {
            self.categories
                .iter()
                .filter(|category| {
                    matches!(
                        category.kind,
                        ClipboardCategoryKind::All | ClipboardCategoryKind::Custom
                    )
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let has_custom_category_strip = !custom_strip_categories.is_empty();
        let valid_category_ids: HashSet<&str> = custom_strip_categories
            .iter()
            .map(|category| category.id.as_str())
            .collect();
        self.category_tab_focus
            .retain(|id, _| valid_category_ids.contains(id.as_str()));
        let category_tabs_with_focus: Vec<(ClipboardCategory, gpui_kit::FocusHandle)> =
            custom_strip_categories
                .iter()
                .map(|category| {
                    let focus = self
                        .category_tab_focus
                        .entry(category.id.clone())
                        .or_insert_with(|| cx.focus_handle().tab_stop(true))
                        .clone();
                    (category.clone(), focus)
                })
                .collect();
        let category_strip_width = category_strip_width(&custom_strip_categories);
        let search_row_visible = self.search_bar_visible(cx);
        let active_category_id = self.active_category_id.clone();
        let category_panel = cx.entity().downgrade();
        let add_category_panel = cx.entity().downgrade();
        let category_scroll = self.category_scroll.clone();
        let modifier_panel = cx.entity().downgrade();
        let undo_panel = cx.entity().downgrade();
        let cancel_edit_panel = cx.entity().downgrade();
        let save_edit_panel = cx.entity().downgrade();
        let cancel_category_panel = cx.entity().downgrade();
        let save_category_panel = cx.entity().downgrade();
        let category_source_panel = cx.entity().downgrade();
        let search_scope_panel = cx.entity().downgrade();
        let extended_search = self.search_scope == ClipboardSearchScope::Extended;
        let move_application = self.application.clone();
        let resize_application = self.application.clone();
        let extension_feedback = self.extension_feedback.clone();
        let capture_controls = self.render_capture_controls(cx);
        let preview_motion = Rc::clone(&self.preview_motion_anchor);
        let suppressed_on_down = Rc::clone(&self.suppressed_summon_modifiers);
        let suppressed_on_move = Rc::clone(&self.suppressed_summon_modifiers);
        let suppressed_on_modifiers = Rc::clone(&self.suppressed_summon_modifiers);
        let content = div()
            .track_focus(&self.focus_scope)
            .relative()
            .size_full()
            .text_color(theme.text)
            .flex()
            .flex_col()
            .gap(px(0.0))
            .capture_any_mouse_down(move |event, window, cx| {
                suppressed_on_down.set(reconcile_suppressed_summon_modifiers(
                    suppressed_on_down.get(),
                    event.modifiers,
                ));
                if components::native_context_menu::consume_source_press(window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .capture_any_mouse_up(|_, window, cx| {
                if components::native_context_menu::consume_source_release(window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .on_mouse_move(move |event, window, app| {
                suppressed_on_move.set(reconcile_suppressed_summon_modifiers(
                    suppressed_on_move.get(),
                    event.modifiers,
                ));
                if event.pressed_button.is_none() && !app.has_active_drag() {
                    preview_motion.set(Some(window.bounds().origin + event.position));
                }
                let _ = drag_move_panel.update(app, |panel, cx| {
                    if panel.floating_toolbar_drag.is_some()
                        && event.pressed_button == Some(MouseButton::Left)
                    {
                        panel.update_floating_toolbar_drag(event.position.y, horizontal_mode, cx);
                    }
                    if panel.heat_scrollbar.dragging
                        && event.pressed_button == Some(MouseButton::Left)
                    {
                        panel.scrub_heat_scrollbar_at(event.position, horizontal_mode, cx);
                    }
                    if panel.split_divider_drag.is_some()
                        && event.pressed_button == Some(MouseButton::Left)
                    {
                        panel.update_split_divider_drag(event.position, cx);
                    }
                    if panel.reorder_state.is_active()
                        && panel
                            .reorder_state
                            .cancel_preview_if_outside(event.position, panel.list_viewport_bounds)
                    {
                        cx.notify();
                    }
                });
            })
            .on_mouse_up(MouseButton::Left, move |_, _, app| {
                let panel_defer = drag_up_panel.clone();
                let _ = drag_up_panel.update(app, |panel, cx| {
                    panel.finish_floating_toolbar_drag(cx);
                    panel.finish_heat_scrollbar_drag(cx);
                    panel.finish_split_divider_drag(cx);
                });
                // Defer reorder cleanup past Bubble-phase `on_drop` handlers; `cx.active_drag`
                // is cleared only after Bubble `MouseUp` finishes.
                app.defer(move |cx| {
                    let _ = panel_defer.update(cx, |panel, cx| {
                        if panel.reorder_state.cancel() {
                            cx.notify();
                        }
                    });
                });
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, app| {
                let _ = drag_up_out_panel.update(app, |panel, cx| {
                    panel.finish_floating_toolbar_drag(cx);
                    panel.finish_heat_scrollbar_drag(cx);
                    panel.finish_split_divider_drag(cx);
                    if panel.reorder_state.cancel() {
                        cx.notify();
                    }
                });
            })
            .on_modifiers_changed(move |event, _window, app| {
                let remaining = reconcile_suppressed_summon_modifiers(
                    suppressed_on_modifiers.get(),
                    event.modifiers,
                );
                suppressed_on_modifiers.set(remaining);
                let effective = effective_click_modifiers(event.modifiers, remaining);
                let _ = modifier_panel.update(app, |panel, cx| {
                    let action =
                        modifier_feedback_from_modifiers(effective, modifier_actions);
                    if panel.active_modifier_action != action {
                        panel.active_modifier_action = action;
                        cx.notify();
                    }
                });
            })
            .child(inset_panel_section(
                div()
                    .id("clipboard-panel-header")
                    .debug_selector(|| "clipboard-panel-header".into())
                    .mt(px(0.0))
                    .h(px(CONTROL_HEIGHT_INPUT))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_default()
                    .on_mouse_down(gpui_kit::MouseButton::Left, move |_event, window, cx| {
                        cx.stop_propagation();
                        #[cfg(test)]
                        efficiency_tests::record_header_drag_press();
                        let Some(handle) = native_window_handle(window) else {
                            return;
                        };
                        let _ = move_application.update(cx, |application, _cx| {
                            application.begin_window_move(handle);
                        });
                    })
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Icon::new(MaterialIcon::ContentPaste)
                                    .size(px(16.0))
                                    .text_color(theme.accent),
                            )
                            .child(
                                div()
                                    .whitespace_nowrap()
                                    .text_size(px(TEXT_BODY))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child("剪贴板"),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .when(show_header_summary, |slot| {
                                slot.text_size(px(TEXT_META))
                                    .text_color(theme.text_muted)
                                    .whitespace_nowrap()
                                    .child(header_summary)
                            }),
                    )
                    .when_some(modifier_action, |header, (modifier, action)| {
                        header.child(
                            div()
                                .h(px(NOTIFICATION_META_BLOCK_HEIGHT))
                                .px_2()
                                .rounded(px(RADIUS_CONTROL))
                                .border_1()
                                .border_color(theme.accent)
                                .bg(theme.accent_soft)
                                .text_size(px(TEXT_META))
                                .text_color(theme.accent_text)
                                .flex()
                                .items_center()
                                .child(modifier_action_label(modifier, action)),
                        )
                    })
                    .when(page_loading, |header| {
                        header.child(gpui_kit::component::label::Label::new("正在加载更多…").text_size(px(TEXT_META)))
                    })
                    .child(capture_controls),
            ))
            .child({
                let main_body = div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(0.0))
                    .when(!wide_sidebar, |body| {
                        body.when_some(segmented_nav.take(), |body, nav| {
                            body.child(inset_panel_section(div().mb_1().child(nav)))
                        })
                    })
                    .when(materials_pane.is_none() && has_custom_category_strip, |body| {
                        body.child(inset_panel_section(
                div()
                    .h(px(CONTROL_HEIGHT_ACTION))
                    .mb_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("clipboard-category-scroll")
                            .min_w_0()
                            .h(px(CONTROL_HEIGHT_ACTION))
                            .overflow_x_scroll()
                            .track_scroll(&category_scroll)
                            .on_scroll({
                                let scroll = category_scroll.clone();
                                move |event, window, app| {
                                    app.stop_propagation();
                                    let delta = event.delta.pixel_delta(px(48.0));
                                    let maximum = scroll.max_offset().x.as_f32().max(0.0);
                                    let current = scroll.offset().x.as_f32();
                                    let update = resolve_category_wheel_offset(
                                        current,
                                        maximum,
                                        delta.x.as_f32(),
                                        delta.y.as_f32(),
                                    );
                                    if update.changed {
                                        scroll.set_offset(point(px(update.offset), px(0.0)));
                                        window.refresh();
                                    }
                                }
                            })
                            .child(
                                div()
                                    .h(px(CONTROL_HEIGHT_ACTION))
                                    .w(px(category_strip_width))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap_1()
                                    .children(category_tabs_with_focus.into_iter().map(
                                        |(category, focus)| {
                                            category_tab(
                                                theme,
                                                category.clone(),
                                                category.id == active_category_id,
                                                focus,
                                                category_panel.clone(),
                                                cx,
                                            )
                                        },
                                    )),
                            ),
                    )
                    .child(
                        focused_action(
                            "add-clipboard-category",
                            &window
                                .use_keyed_state("clipboard-category-add-action", cx, |_, cx| {
                                    cx.focus_handle().tab_stop(true)
                                })
                                .read(cx)
                                .clone(),
                            theme,
                            false,
                            window,
                            cx,
                            {
                                let add_panel = add_category_panel.clone();
                                move |_event, window, app| {
                                    let _ = add_panel.update(app, |panel, cx| {
                                        panel.begin_category_editor(None, window, cx);
                                    });
                                }
                            },
                        )
                        .debug_selector(|| "add-clipboard-category".into())
                        .size(px(CONTROL_HEIGHT_ACTION))
                        .rounded(px(RADIUS_CONTROL))
                        .cursor_pointer()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme.text_secondary)
                        .hover(move |style| style.bg(theme.surface_hover))
                        .drag_over::<CategoryDrag>(move |style, _, _, _| {
                            style.bg(theme.accent_soft).text_color(theme.accent_text)
                        })
                        .on_drop({
                            let panel = add_category_panel.clone();
                            move |drag: &CategoryDrag, _window, app| {
                                let _ = panel.update(app, |panel, cx| {
                                    panel.reorder_category(&drag.category.id, None, cx);
                                });
                            }
                        })
                        .active(move |style| style.bg(theme.surface_pressed))
                        .tooltip(|window, cx| Tooltip::new("新建分类").build(window, cx))
                        .child(Icon::new(MaterialIcon::Add).size(px(14.0))),
                    ),
                        ))
                    })
            .when(search_row_visible, |panel| {
                panel.child(inset_panel_section(
                    div()
                        .debug_selector(|| "clipboard-search-row".into())
                        .h(px(24.0))
                        .mb(px(crate::ui::metrics::SPACING_8))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div().min_w_0().flex_1().child(
                                InputGroup::new("clipboard-search-group")
                                    .small()
                                    .input(
                                        Input::new(&self.search_input)
                                            .aria_label("搜索剪贴板历史"),
                                    )
                                    .addon(
                                        InputGroupAddon::new("clipboard-search-icon")
                                            .child(Icon::new(MaterialIcon::Search)),
                                    )
                                    .addon(
                                        InputGroupAddon::new("clipboard-search-actions")
                                            .align(InputGroupAddonAlignment::InlineEnd)
                                            .child(
                                                InputGroupButton::new("search-scope-toggle")
                                                    .xsmall()
                                                    .debug_selector(|| {
                                                        "clipboard-search-scope-control".into()
                                                    })
                                                    .icon(MaterialIcon::ManageSearch)
                                                    .selected(extended_search)
                                                    .tooltip(if extended_search {
                                                        "关闭扩展搜索"
                                                    } else {
                                                        "扩展搜索（文件名/来源）"
                                                    })
                                                    .accessibility_label("搜索范围")
                                                    .on_click(move |_event, _window, app| {
                                                        let _ = search_scope_panel.update(
                                                            app,
                                                            |panel, cx| {
                                                                panel.toggle_search_scope(cx)
                                                            },
                                                        );
                                                    }),
                                            ),
                                    ),
                            ),
                        )
                        .when(materials_pane.is_none(), |row| {
                            row.child(self.render_history_filter_button(cx)).child({
                                let multi_active = self.multi_select.is_visible();
                                let toggle_panel = cx.entity().downgrade();
                                Button::new("clipboard-multi-select-toggle")
                                    .debug_selector(|| "clipboard-multi-select-toggle".into())
                                    .xsmall()
                                    .outline()
                                    .selected(multi_active)
                                    .icon(MaterialIcon::Check)
                                    .tooltip(if multi_active {
                                        "退出多选 (Esc)"
                                    } else {
                                        "多选模式 (Ctrl+M)"
                                    })
                                    .accessibility_label("多选模式")
                                    .on_click(move |_, _, app| {
                                        app.stop_propagation();
                                        schedule_entity_update(
                                            toggle_panel.clone(),
                                            |panel, cx| panel.toggle_multi_select_mode(cx),
                                            app,
                                        );
                                    })
                            })
                        }),
                ))
            })
            .when(!search_row_visible, |panel| {
                // Keep the search InputState mounted at zero height so direct typing,
                // Chinese IME composition, and keyboard focus restoration stay live
                // while visually preserving the compact 2-row header.
                panel.child(
                    div()
                        .h(px(0.0))
                        .w(px(0.0))
                        .overflow_hidden()
                        .opacity(0.0)
                        .child(Input::new(&self.search_input).aria_label("搜索剪贴板历史")),
                )
            })
            .when(materials_pane.is_none(), |panel| {
                panel.child(inset_panel_section(self.render_active_history_filters(cx)))
            })
            .when(self.paste_queue.len > 0, |panel| {
                panel.child(inset_panel_section(self.render_paste_queue_bar(cx)))
            })
            .child(inset_panel_section(self.render_capture_failure()))
            .child(inset_panel_section({
                if let Some(materials_el) = materials_pane {
                    div()
                        .debug_selector(|| "clipboard-materials-viewport".into())
                        .mb(px(PANEL_CONTENT_INSET))
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(materials_el)
                } else {
                    let viewport_bounds_panel = cx.entity().downgrade();
                    let wheel_panel = cx.entity().downgrade();
                    let history_activate_panel = cx.entity().downgrade();
                    let viewport_drop_panel = cx.entity().downgrade();
                    let history_viewport = div()
                        .debug_selector(|| "clipboard-history-viewport".into())
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .when(split_layout != nxtools_core::ClipboardListLayout::Single, |el| {
                            el.on_mouse_down(MouseButton::Left, move |_, _, app| {
                                let _ = history_activate_panel.update(app, |panel, cx| {
                                    if panel.active_split_pane != tab_bar::ClipboardViewTab::History
                                    {
                                        panel.active_split_pane = tab_bar::ClipboardViewTab::History;
                                        cx.notify();
                                    }
                                });
                            })
                        })
                        .on_drop(move |_drag: &reorder::ClipboardItemDrag, window, app| {
                            let pointer = window.mouse_position();
                            let panel = viewport_drop_panel.clone();
                            app.defer(move |cx| {
                                let _ = panel.update(cx, |panel, cx| {
                                    let inside = panel.list_viewport_bounds.size.width <= px(1.0)
                                        || panel.list_viewport_bounds.contains(&pointer);
                                    if let Some((src, dst)) = panel.reorder_state.finish(inside) {
                                        panel.commit_item_reorder(src, dst, cx);
                                    }
                                    cx.notify();
                                });
                            });
                        })
                        .child(
                            gpui_kit::canvas(
                                move |bounds, _, app| {
                                    let _ = viewport_bounds_panel.update(app, |panel, _| {
                                        panel.list_viewport_bounds = bounds;
                                    });
                                    bounds
                                },
                                move |bounds, _, window, _| {
                                    // Element handlers stop at the window edge; the captured
                                    // pointer still reports here once a dragged row leaves it.
                                    let drag_out_panel = wheel_panel.clone();
                                    window.on_mouse_event::<gpui_kit::MouseMoveEvent>(
                                        move |event, phase, window, app| {
                                            if phase != gpui_kit::DispatchPhase::Capture
                                                || event.pressed_button != Some(MouseButton::Left)
                                                || !app.has_active_drag()
                                                || Bounds::new(
                                                    Point::default(),
                                                    window.viewport_size(),
                                                )
                                                .contains(&event.position)
                                            {
                                                return;
                                            }
                                            let _ = drag_out_panel.update(app, |panel, cx| {
                                                panel.drag_row_out_of_window(window, cx);
                                            });
                                        },
                                    );
                                    let wheel_panel = wheel_panel.clone();
                                    window.on_mouse_event::<gpui_kit::ScrollEvent>(
                                        move |event, phase, window, app| {
                                            if phase != gpui_kit::DispatchPhase::Capture
                                                || !bounds.contains(&event.position)
                                            {
                                                return;
                                            }
                                            let consumed = wheel_panel
                                                .update(app, |panel, cx| {
                                                    if panel.has_blocking_overlay(window, cx) {
                                                        return false;
                                                    }
                                                    let animations =
                                                        crate::ui::motion::motion_allowed(cx);
                                                    if horizontal_mode {
                                                        let moved =
                                                            panel.list_smooth_scroll.handle_wheel(
                                                                &panel.horizontal_scroll,
                                                                event,
                                                                window,
                                                                animations,
                                                            );
                                                        if moved {
                                                            panel.sync_after_programmatic_scroll(
                                                                true, cx,
                                                            );
                                                            cx.notify();
                                                        }
                                                        moved
                                                    } else if panel
                                                        .panel_prefs
                                                        .ui_prefs
                                                        .smooth_scroll_enabled
                                                    {
                                                        let moved =
                                                            panel.list_smooth_scroll.handle_wheel(
                                                                &panel.list_scroll,
                                                                event,
                                                                window,
                                                                animations,
                                                            );
                                                        if moved {
                                                            panel.sync_after_programmatic_scroll(
                                                                false, cx,
                                                            );
                                                            cx.notify();
                                                        }
                                                        moved
                                                    } else {
                                                        false
                                                    }
                                                })
                                                .unwrap_or(false);
                                            if consumed {
                                                app.stop_propagation();
                                            }
                                        },
                                    );
                                },
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .when(entries_empty && search_loading, |list| {
                            list.child(progress_state(
                                theme,
                                "clipboard-history-loading",
                                "正在查询剪贴板",
                                "搜索结果加载中…",
                            ))
                        })
                        .when(
                            entries_empty && !search_loading && query_failed,
                            move |list| {
                                list.child(div().id("clipboard-history-query-error")
                                    .debug_selector(|| "clipboard-kit-query-error".into())
                                    .w_full().max_h_full().overflow_y_scroll()
                                    .child(Alert::error("clipboard-history-query-alert", query_error_message)
                                        .xsmall().title("查询失败")))
                            },
                        )
                        .when(entries_empty && !search_loading && !query_failed, |list| {
                            list.child(self.render_history_empty(&search_query, cx))
                        })
                        .when(!entries_empty, |container| {
                            let entries = Rc::clone(&self.entries);
                            let custom_categories = Rc::new(
                                self.categories
                                    .iter()
                                    .filter(|category| {
                                        category.kind == ClipboardCategoryKind::Custom
                                    })
                                    .cloned()
                                    .collect::<Vec<_>>(),
                            );
                            let category_sources = Rc::clone(&self.category_sources);
                            let history_panel = cx.entity().downgrade();
                            let summary_counts = Rc::clone(&self.summary_counts);
                            let search_snippets = Rc::clone(&self.search_snippets);
                            let open_targets = Rc::clone(&self.open_targets);
                            let shell_application = self.application.clone();
                            let preview_session_id = self.session_id;
                            let preview_query_generation = self.query_dispatch_generation;
                            let menu_target = Rc::new(self.target.clone());
                            let preview_motion_anchor = Rc::clone(&self.preview_motion_anchor);
                            let scroll_hover_recovery = Rc::clone(&self.scroll_hover_recovery);
                            let suppressed_summon_modifiers =
                                Rc::clone(&self.suppressed_summon_modifiers);
                            let item_feedback = extension_feedback;
                            let image_resource_cache = Rc::clone(&self.image_resource_cache);
                            let thumbnails = Rc::clone(&self.list_thumbnails);
                            let source_icon_colors = Rc::clone(&self.source_icon_colors);
                            let ocr_available = self.ocr_available;
                            let paste_queue_positions = self.paste_queue.positions.clone();
                            let all_tags = Rc::clone(&self.tags);
                            let item_tags_map = Rc::clone(&self.item_tags);
                            let item_notes_map = Rc::clone(&self.item_notes);
                            let edited_overlay_snapshot = Rc::clone(&self.edited_overlay_items);
                            let use_counts_snapshot = Rc::clone(&self.use_counts);
                            let html_format_ids_snapshot = Rc::clone(&self.html_format_ids);
                            let html_previews_snapshot = Rc::clone(&self.html_previews);
                            let reorder_snapshot = self.reorder_state.clone();
                            let multi_select_state = self.multi_select.clone();
                            let multi_select_active = multi_select_state.is_visible();
                            let theme = self.theme;
                            let entries_for_row = Rc::clone(&entries);
                            let build_row = move |index: usize, app: &mut App| -> gpui_kit::AnyElement {
                                let Some(entry) =
                                    entries_for_row.borrow().get(index).cloned().map(Rc::new)
                                else {
                                    return div().into_any_element();
                                };
                                let text_character_count = summary_counts.get(&entry.id).copied();
                                let search_snippet = search_snippets.get(&entry.id).cloned();
                                if text_character_count.is_some() && !open_targets.contains_key(&entry.id) {
                                    let panel = history_panel.clone();
                                    let item_id = entry.id;
                                    app.defer(move |cx| {
                                        let _ = panel.update(cx, |panel, cx| panel.request_open_targets(item_id, cx));
                                    });
                                }
                                let row_has_edited_overlay =
                                    edited_overlay_snapshot.contains(&entry.id);
                                if html_format_ids_snapshot.contains(&entry.id)
                                    && !row_has_edited_overlay
                                    && !html_previews_snapshot.contains_key(&entry.id)
                                {
                                    let panel = history_panel.clone();
                                    let item_id = entry.id;
                                    app.defer(move |cx| {
                                        let _ = panel.update(cx, |panel, cx| {
                                            panel.request_html_preview_for_item(item_id, cx);
                                        });
                                    });
                                }
                                if !entry.source.process_icon_path.is_empty() && !source_icon_colors.contains_key(&entry.source.process_icon_path) {
                                    let panel = history_panel.clone();
                                    let path = entry.source.process_icon_path.clone();
                                    app.defer(move |cx| { let _ = panel.update(cx, |panel, cx| panel.request_source_icon_colors(vec![path], cx)); });
                                }
                                let source_icon_color = source_icon_colors.get(&entry.source.process_icon_path).copied().flatten();
                                let resolved_targets = text_character_count.map(|_| open_targets.get(&entry.id).cloned().unwrap_or_default());
                                let list_image = if entry.kind == ClipboardKind::Image {
                                    if !thumbnails.contains_key(&entry.image_path) {
                                        let panel = history_panel.clone();
                                        let path = entry.image_path.clone();
                                        app.defer(move |cx| {
                                            let _ = panel.update(cx, |panel, cx| panel.request_visible_thumbnails(vec![path], cx));
                                        });
                                    }
                                    Some(thumbnails.get(&entry.image_path).cloned().flatten().unwrap_or_default())
                                } else { None };
                                for resource_path in [
                                    list_image.as_deref().unwrap_or_else(|| Path::new("")),
                                    Path::new(&entry.source.process_icon_path),
                                ]
                                .into_iter()
                                .filter(|path| !path.as_os_str().is_empty())
                                {
                                    if let Some(evicted) = image_resource_cache
                                        .borrow_mut()
                                        .touch(resource_path)
                                    {
                                        image_release::release_image_file(evicted, app);
                                    }
                                }
                                let feedback = item_feedback.get(&entry.id).cloned();
                                let action_entry = Rc::clone(&entry);
                                let management_entry = Rc::clone(&entry);
                                let menu_entry = Rc::clone(&entry);
                                let menu_categories = Rc::clone(&custom_categories);
                                let menu_category_sources = Rc::clone(&category_sources);
                                let menu_tags = Rc::clone(&all_tags);
                                let menu_item_tags = Rc::clone(&item_tags_map);
                                let menu_context: history::HistoryMenuContextHandler =
                                    Rc::new(move |app| {
                                        history_menu_context(
                                            &menu_entry,
                                            text_character_count,
                                            &menu_categories,
                                            &menu_category_sources,
                                            &menu_tags,
                                            menu_item_tags
                                                .get(&menu_entry.id)
                                                .map(Vec::as_slice)
                                                .unwrap_or_default(),
                                            app,
                                        )
                                    });
                                let panel = history_panel.clone();
                                let on_action = Rc::new(
                                    move |action: ClipboardAction,
                                          _event: &gpui_kit::ClickEvent,
                                          window: &mut Window,
                                          app: &mut App| {
                                        let _ = panel.update(app, |this, cx| {
                                            this.activate_entry(&action_entry, action, window, cx);
                                        });
                                    },
                                );
                                let management_panel = history_panel.clone();
                                let source_target = Rc::clone(&menu_target);
                                let on_management = Rc::new(
                                    move |action: ClipboardItemAction,
                                          _event: &gpui_kit::ClickEvent,
                                          window: &mut Window,
                                          app: &mut App| {
                                        let _ = management_panel.update(app, |this, cx| {
                                            if action == ClipboardItemAction::SmartPaste
                                                && (this.session_id != preview_session_id
                                                    || this.query_dispatch_generation != preview_query_generation
                                                    || this.target != *source_target)
                                            {
                                                this.set_operation_status_error("选择或目标窗口已改变，请重新选择".into(), cx);
                                                return;
                                            }
                                            this.handle_item_action(
                                                &management_entry,
                                                action,
                                                window,
                                                cx,
                                            );
                                        });
                                    },
                                );
                                let open_panel = history_panel.clone();
                                let open_item_id = entry.id;
                                let on_open = Rc::new(
                                    move |target: nxtools_clipboard::ClipboardOpenTarget,
                                          _event: &gpui_kit::ClickEvent,
                                          window: &mut Window,
                                          app: &mut App| {
                                        app.stop_propagation();
                                        let _ = open_panel.update(app, |panel, cx| {
                                            panel.open_full_item_target(open_item_id, target, window, cx);
                                        });
                                    },
                                );
                                let preview_enabled = !is_editing_category;
                                let preview_application = shell_application.clone();
                                let preview_panel = history_panel.clone();
                                let preview_motion_anchor = Rc::clone(&preview_motion_anchor);
                                let on_preview = Rc::new(
                                    move |entered: bool,
                                          item: ClipboardItem,
                                          panel_bounds: Bounds<Pixels>,
                                          pointer_position: Point<Pixels>,
                                          panel_scale_factor: f32,
                                          app: &mut App| {
                                        if !preview_enabled {
                                            return;
                                        }
                                        // Suppress stationary-pointer hit-test noise at the initial/drag/last-seen anchor.
                                        if entered {
                                            if preview_motion_anchor.get() == Some(pointer_position) {
                                                return;
                                            }
                                            preview_motion_anchor.set(Some(pointer_position));
                                        }
                                        let application = preview_application.clone();
                                        let panel = preview_panel.clone();
                                        app.defer(move |cx| {
                                            if entered && components::native_context_menu::any_active(cx) {
                                                return;
                                            }
                                            let current = panel.update(cx, |panel, _| {
                                                if entered {
                                                    panel.hovered_item_id = Some(item.id);
                                                } else if panel.hovered_item_id == Some(item.id) {
                                                    panel.hovered_item_id = None;
                                                }
                                                panel.session_id == preview_session_id
                                                    && panel.query_dispatch_generation == preview_query_generation
                                                    && (!entered || (panel.hover_preview_ready()
                                                        && panel.entries.borrow().get(index).is_some_and(|entry| entry.id == item.id)))
                                            }).unwrap_or(false);
                                            if !current {
                                                return;
                                            }
                                            let _ = application.update(cx, |application, cx| {
                                                application.schedule_preview(
                                                    entered,
                                                    item,
                                                    panel_bounds,
                                                    pointer_position,
                                                    panel_scale_factor,
                                                    cx,
                                                );
                                            });
                                        });
                                    },
                                );
                                let queue_pos = paste_queue_positions.get(&entry.id).copied();
                                let row_item_tags = item_tags_map
                                    .get(&entry.id)
                                    .cloned()
                                    .unwrap_or_default();
                                let row_item_note = item_notes_map.get(&entry.id).cloned();
                                let multi_select_position =
                                    multi_select_state.position_of(entry.id);
                                let row_use_count = use_counts_snapshot.get(&entry.id).copied().unwrap_or(0);
                                let row_html_preview = (!row_has_edited_overlay
                                    && html_format_ids_snapshot.contains(&entry.id))
                                    .then(|| {
                                        html_previews_snapshot
                                            .get(&entry.id)
                                            .and_then(|v| v.clone())
                                    })
                                    .flatten();
                                let row_info_progress = match item_display_config.info_visibility {
                                    nxtools_core::ClipboardItemRegionVisibility::Always => 1.0,
                                    nxtools_core::ClipboardItemRegionVisibility::Hidden => 0.0,
                                    nxtools_core::ClipboardItemRegionVisibility::Hover => {
                                        info_row_progress.get(&entry.id).copied().unwrap_or(0.0)
                                    }
                                };
                                let row_extent = if horizontal_mode { 228.0 } else { 58.0 };
                                let (drag_displacement_px, _) = reorder_snapshot
                                    .displacement_for_index(
                                        index,
                                        row_extent,
                                        animations_enabled,
                                        frame_now,
                                    );
                                let is_drag_source = reorder_snapshot.source_id == Some(entry.id);
                                let is_drop_target = reorder_snapshot.target_id == Some(entry.id);
                                let hover_panel = history_panel.clone();
                                let hover_item_id = entry.id;
                                let on_hover_row: history::RowHoverCallback =
                                    Rc::new(move |hovered, app| {
                                        let panel = hover_panel.clone();
                                        app.defer(move |cx| {
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.handle_row_hover_for_info_row(
                                                    hover_item_id,
                                                    index,
                                                    hovered,
                                                    cx,
                                                );
                                            });
                                        });
                                    });
                                let drag_start_panel = history_panel.clone();
                                let on_drag_start: history::RowDragCallback =
                                    Rc::new(move |drag, app| {
                                    let panel = drag_start_panel.clone();
                                    app.defer(move |cx| {
                                        let _ = panel.update(cx, |panel, cx| {
                                            panel.reorder_state.begin(
                                                drag.item_id,
                                                drag.is_pinned,
                                                drag.source_index,
                                            );
                                            panel.dismiss_preview_for_input("drag_reorder", cx);
                                            cx.notify();
                                        });
                                    });
                                });
                                let drag_hover_panel = history_panel.clone();
                                let drag_row_id = entry.id;
                                let drag_row_pinned = entry.is_pinned;
                                let on_drag_hover: history::RowDragCallback =
                                    Rc::new(move |_drag, app| {
                                    let panel = drag_hover_panel.clone();
                                    app.defer(move |cx| {
                                        let _ = panel.update(cx, |panel, cx| {
                                            let pins: Vec<(i64, bool)> = panel
                                                .entries
                                                .borrow()
                                                .iter()
                                                .map(|item| (item.id, item.is_pinned))
                                                .collect();
                                            if panel.reorder_state.hover_target(
                                                drag_row_id,
                                                drag_row_pinned,
                                                index,
                                                &pins,
                                                Instant::now(),
                                            ) {
                                                cx.notify();
                                            }
                                        });
                                    });
                                });
                                let drag_drop_panel = history_panel.clone();
                                let on_drag_drop: history::RowDropCallback =
                                    Rc::new(move |_drag, window, app| {
                                    let pointer = window.mouse_position();
                                    let panel = drag_drop_panel.clone();
                                    app.defer(move |cx| {
                                        let _ = panel.update(cx, |panel, cx| {
                                            let inside = panel
                                                .list_viewport_bounds
                                                .size
                                                .width
                                                <= px(1.0)
                                                || panel.list_viewport_bounds.contains(&pointer);
                                            if let Some((src, dst)) =
                                                panel.reorder_state.finish(inside)
                                            {
                                                panel.commit_item_reorder(src, dst, cx);
                                            }
                                            cx.notify();
                                        });
                                    });
                                });
                                history_row(
                                    theme,
                                    entry,
                                    index,
                                    selected_entry_index == Some(index),
                                    available_image_width,
                                    modifier_actions,
                                    HistoryRowHandlers {
                                        source_icon_color,
                                        list_image,
                                        text_character_count,
                                        search_snippet,
                                        text_card_max_height,
                                        open_targets: resolved_targets,
                                        action: on_action,
                                        management: on_management,
                                        open: on_open,
                                        preview: on_preview,
                                        menu_context,
                                        extension_feedback: feedback,
                                        ocr_available,
                                        paste_queue_position: queue_pos,
                                        multi_select_active,
                                        multi_select_position,
                                        item_tags: row_item_tags,
                                        item_note: row_item_note,
                                        has_edited_overlay: row_has_edited_overlay,
                                        display: history::HistoryRowDisplay {
                                            config: item_display_config,
                                            info_row_progress: row_info_progress,
                                            use_count: row_use_count,
                                            html_preview: row_html_preview,
                                            horizontal: horizontal_mode,
                                            drag_displacement_px,
                                            is_drag_source,
                                            is_drop_target,
                                            on_hover_row: Some(on_hover_row),
                                            on_drag_start: Some(on_drag_start),
                                            on_drag_hover: Some(on_drag_hover),
                                            on_drag_drop: Some(on_drag_drop),
                                        },
                                        suppressed_summon_modifiers: Rc::clone(
                                            &suppressed_summon_modifiers,
                                        ),
                                        scroll_hover_recovery: Rc::clone(&scroll_hover_recovery),
                                    },
                                )
                                .into_any_element()
                            };

                            if horizontal_mode {
                                let visible_count = entries.borrow().len().min(64);
                                let cards: Vec<_> = (0..visible_count)
                                    .map(|index| build_row(index, cx))
                                    .collect();
                                container.child(
                                    div()
                                        .id("clipboard-horizontal-strip")
                                        .debug_selector(|| "clipboard-horizontal-strip".into())
                                        .size_full()
                                        .overflow_x_scroll()
                                        .track_scroll(&self.horizontal_scroll)
                                        .flex()
                                        .flex_row()
                                        .items_stretch()
                                        .gap_2()
                                        .pb_3()
                                        .children(cards),
                                )
                            } else {
                                container.child(
                                    list(self.list_scroll.clone(), move |index, _window, app| {
                                        build_row(index, app)
                                    })
                                    .w_full()
                                    .h_full(),
                                )
                            }
                        })
                        .when_some(heat_scrollbar_overlay, |viewport, heat| viewport.child(heat))
                        .when_some(floating_toolbar_overlay, |viewport, toolbar| {
                            viewport.child(toolbar)
                        })
                        .when(can_undo_delete, |list| {
                            list.child(
                                div()
                                    .absolute()
                                    .bottom_2()
                                    .left_0()
                                    .right_0()
                                    .flex()
                                    .justify_center()
                                    .child(
                                        Button::new("undo-clipboard-delete")
                                            .small().outline().icon(MaterialIcon::Undo).label("撤销删除")
                                            .on_click(move |_event, _window, app| {
                                                app.stop_propagation();
                                                let _ = undo_panel.update(app, |panel, cx| {
                                                    panel.restore_last_deleted(cx);
                                                });
                                            }),
                                    ),
                            )
                        });

                    if split_layout != nxtools_core::ClipboardListLayout::Single {
                        let split_bounds_panel = cx.entity().downgrade();
                        let side_by_side =
                            split_layout == nxtools_core::ClipboardListLayout::SideBySide;
                        div()
                            .debug_selector(|| "clipboard-split-workspace".into())
                            .mb(px(PANEL_CONTENT_INSET))
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .when(side_by_side, |el| el.flex_row())
                            .when(!side_by_side, |el| el.flex_col())
                            .child(
                                gpui_kit::canvas(
                                    move |bounds, _, app| {
                                        let _ = split_bounds_panel.update(app, |panel, _| {
                                            panel.split_container_bounds = bounds;
                                        });
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .when(side_by_side, |el| {
                                        el.w(gpui_kit::relative(split_ratio)).h_full()
                                    })
                                    .when(!side_by_side, |el| {
                                        el.h(gpui_kit::relative(split_ratio)).w_full()
                                    })
                                    .child(history_viewport),
                            )
                            .when_some(split_divider_el, |el, divider| el.child(divider))
                            .when_some(favorites_split_el, |el, fav_pane| el.child(fav_pane))
                    } else {
                        history_viewport.mb(px(PANEL_CONTENT_INSET))
                    }
                }
            }))
            .when(self.multi_select.is_visible(), |panel| {
                panel.child(inset_panel_section(self.render_multi_select_bar(cx)))
            });
                if wide_sidebar {
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_row()
                        .when_some(segmented_nav.take(), |row, nav| row.child(nav))
                        .child(main_body)
                } else {
                    main_body
                }
            })
            .when_some(new_favorite_overlay, |panel, overlay| panel.child(overlay))
            .when(self.tag_manager_open, |panel| {
                panel.child(self.render_tag_manager_overlay(cx))
            })
            .when(self.note_editor_item_id.is_some(), |panel| {
                panel.child(self.render_note_editor_overlay(cx))
            })
            .when(is_editing, |panel| {
                panel.child(
                    div()
                        .debug_selector(|| "clipboard-text-editor".into())
                        .absolute()
                        .top(px(36.0))
                        .left_2()
                        .right_2()
                        .bottom_2()
                        .p_2()
                        .rounded(px(RADIUS_CONTROL))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_raised)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            Form::vertical().small().flex_1().min_h_0().child(
                                Field::new()
                                    .label("编辑文本")
                                    .gap_0()
                                    .child(self.render_markdown_editor(window, cx))
                                    .description("富文本保存可能规范化 Markdown 格式；原文模式保留文本格式。未修改或取消不会改写记录。"),
                            ),
                        )
                        .child(
                            div()
                                .debug_selector(|| "clipboard-text-editor-footer".into())
                                .flex_none()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .id("clipboard-text-editor-shortcuts")
                                        .w_full()
                                        .flex_none()
                                        .flex().flex_wrap().items_center().gap_2()
                                        .child(crate::ui::components::shortcut::hint("ctrl-enter", "保存"))
                                        .child(crate::ui::components::shortcut::hint("escape", "取消")),
                                )
                                .when_some(
                                    self.editing_item_id
                                        .filter(|id| self.edited_overlay_items.contains(id)),
                                    |footer, restore_id| {
                                        let restore_panel = cx.entity().downgrade();
                                        footer.child(dialog_button(
                                            theme,
                                            "还原原格式",
                                            false,
                                            move |_event, window, app| {
                                                let _ = restore_panel.update(app, |panel, cx| {
                                                    panel.restore_original_text_item(
                                                        restore_id, window, cx,
                                                    );
                                                });
                                            },
                                        ))
                                    },
                                )
                                .child(dialog_button(
                                    theme,
                                    "取消",
                                    false,
                                    move |_event, window, app| {
                                        let _ = cancel_edit_panel.update(app, |panel, cx| {
                                            panel.cancel_edit(window, cx);
                                        });
                                    },
                                ))
                                .child(dialog_button(
                                    theme,
                                    "保存",
                                    true,
                                    move |_event, window, app| {
                                        let _ = save_edit_panel.update(app, |panel, cx| {
                                            panel.save_edit(window, cx);
                                        });
                                    },
                                )),
                        ),
                )
            })
            .when(is_editing_category, |panel| {
                let source_panel = category_source_panel.clone();
                let selected_sources = selected_category_sources.clone();
                panel
                    .child(
                        div()
                            .id("clipboard-category-editor-backdrop")
                            .debug_selector(|| "clipboard-category-editor-backdrop".into())
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(|_event, _window, cx| {
                                cx.stop_propagation();
                            }),
                    )
                    .child({
                        let viewport_height = f32::from(window.viewport_size().height);
                        let editor_height =
                            CATEGORY_EDITOR_HEIGHT.min((viewport_height - 44.0).max(160.0));
                        let editor_top = CATEGORY_EDITOR_TOP
                            .min((viewport_height - editor_height - 8.0).max(36.0));
                        div()
                            .id("clipboard-category-editor")
                            .debug_selector(|| "clipboard-category-editor".into())
                            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(|_event, _window, cx| {
                                cx.stop_propagation();
                            })
                            .absolute()
                            .top(px(editor_top))
                            .left_3()
                            .right_3()
                            .h(px(editor_height))
                            .occlude()
                            .p_2()
                            .rounded(px(RADIUS_CONTROL))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.surface_raised)
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .h(px(LINE_HEIGHT_BODY))
                                    .flex_none()
                                    .text_size(px(TEXT_BODY))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child(category_editor_title),
                            )
                            .child(
                                Form::horizontal()
                                    .small()
                                    .label_width(px(44.0))
                                    .flex_none()
                                    .child(
                                        Field::new().label("名称").items_center().gap_0().child(
                                            div()
                                                .debug_selector(|| {
                                                    "clipboard-category-name-field".into()
                                                })
                                                .w_full()
                                                .child(
                                                    Input::new(&self.category_name_input)
                                                        .aria_label("分类名称"),
                                                ),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(TEXT_BODY))
                                    .line_height(px(LINE_HEIGHT_BODY))
                                    .text_color(theme.text_muted)
                                    .child("选择来源应用后，新捕获的内容会自动进入此分类"),
                            )
                            .child(
                                div()
                                    .h(px(GROUP_HEADER_HEIGHT))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_size(px(TEXT_BODY))
                                            .line_height(px(LINE_HEIGHT_BODY))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .child("自动归类来源应用"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(TEXT_META))
                                            .text_color(theme.text_muted)
                                            .child(format!("已选 {} 个", selected_sources.len())),
                                    ),
                            )
                            .child(
                                div()
                                    .id("clipboard-category-source-list")
                                    .debug_selector(|| "clipboard-category-source-list".into())
                                    .max_h(px(CATEGORY_EDITOR_SOURCE_LIST_HEIGHT))
                                    .min_h_0()
                                    .flex_1()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .when(category_source_choices.is_empty(), |list| {
                                        list.child(
                                            div()
                                                .h(px(28.0))
                                                .flex()
                                                .items_center()
                                                .text_size(px(TEXT_BODY))
                                                .line_height(px(LINE_HEIGHT_BODY))
                                                .text_color(theme.text_muted)
                                                .child("暂无已捕获的来源应用"),
                                        )
                                    })
                                    .children(category_source_choices.into_iter().enumerate().map(
                                        {
                                            let selected_sources = selected_sources.clone();
                                            let source_panel = source_panel.clone();
                                            move |(index, source)| {
                                                let selected = selected_sources
                                                    .contains(&source.to_lowercase());
                                                let process_name = source.clone();
                                                div().debug_selector(move || format!("clipboard-category-source-{index}"))
                                                    .h(px(28.0)).w_full().min_w_0().flex_none().flex().items_center()
                                                    .child(gpui_kit::component::checkbox::Checkbox::new(
                                                        gpui_kit::SharedString::from(format!("clipboard-category-source-{index}")))
                                                        .checked(selected).small().w_full()
                                                        .accessibility_label(source.clone()).tooltip(source.clone())
                                                .on_click({
                                                    let source_panel = source_panel.clone();
                                                    move |_event, _window, app| {
                                                        app.stop_propagation();
                                                        let _ = source_panel.update(
                                                            app,
                                                            |panel, cx| {
                                                                panel
                                                                    .toggle_category_editor_source(
                                                                        &process_name,
                                                                        cx,
                                                                    );
                                                            },
                                                        );
                                                    }
                                                })
                                                        .child(div().min_w_0().truncate().child(source)))
                                            }
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "clipboard-category-editor-footer".into())
                                    .flex_none()
                                    .h(px(GROUP_HEADER_HEIGHT))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().flex_1())
                                    .child(dialog_button(
                                        theme,
                                        "取消",
                                        false,
                                        move |_event, window, app| {
                                            let _ =
                                                cancel_category_panel.update(app, |panel, cx| {
                                                    panel.cancel_category_editor(window, cx);
                                                });
                                        },
                                    ))
                                    .child(dialog_button(
                                        theme,
                                        "保存",
                                        true,
                                        move |_event, window, app| {
                                            let _ = save_category_panel.update(app, |panel, cx| {
                                                panel.save_category_editor(window, cx);
                                            });
                                        },
                                    )),
                            )
                    })
            })
            .child(panel_resize_hitbox(
                div()
                    .cursor_e_resize()
                    .text_size(px(TEXT_META))
                    .text_color(theme.text_muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(MaterialIcon::OpenInFull)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    )
                    .on_mouse_down(gpui_kit::MouseButton::Left, move |_event, window, cx| {
                        cx.stop_propagation();
                        let Some(handle) = native_window_handle(window) else {
                            return;
                        };
                        let _ = resize_application.update(cx, |application, _cx| {
                            application.begin_window_resize(handle);
                        });
                    }),
            ));
        let content = content.when_some(crate::notifications::current(cx), |content, center| {
            content.child(crate::notifications::presentation::render(
                center, false, 92.0, window, cx,
            ))
        });
        let pointer_panel = cx.entity().downgrade();
        div()
            .id("clipboard-panel-root")
            .size_full()
            .on_hover(move |hovered, _, cx| {
                let _ = pointer_panel.update(cx, |panel, cx| {
                    panel.pointer_inside_panel = *hovered;
                    if !*hovered && panel.heat_scrollbar.clear_on_exit() {
                        cx.notify();
                    }
                });
            })
            .capture_key_down(
                cx.listener(|panel, event, window, cx| panel.number_key_down(event, window, cx)),
            )
            .capture_key_up(
                cx.listener(|panel, event, window, cx| panel.number_key_up(event, window, cx)),
            )
            .child(panel_window_frame(
                theme,
                content,
                popup_surface::corners(window, cx),
            ))
            .child(self.render_search_input_fallback(cx))
            .into_any_element()
    }
}

fn panel_window_frame(
    theme: Theme,
    content: impl IntoElement,
    corners: gpui_kit::Corners<gpui_kit::Pixels>,
) -> gpui_kit::AnyElement {
    div()
        .id("clipboard-panel-window")
        .size_full()
        .child(
            div()
                .id("clipboard-panel-shell")
                .size_full()
                .border_1()
                .border_color(theme.border)
                .bg(theme.canvas)
                .map(|shell| popup_surface::round(shell, corners))
                .child(content),
        )
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PopupDismissContext {
    popup_window_handle: i64,
    preview_window_handle: i64,
    current_process_id: u32,
    paste_pending: bool,
    is_open: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PopupPointerPressContext {
    pub(crate) popup_window_handle: i64,
    pub(crate) preview_window_handle: i64,
    pub(crate) pressed_window_handle: i64,
    pub(crate) pressed_root_window_handle: i64,
    pub(crate) pressed_process_id: u32,
    pub(crate) popup_requested_at_unix_ms: i64,
    pub(crate) popup_event_sequence: u64,
    pub(crate) pressed_at_unix_ms: i64,
    pub(crate) pressed_event_sequence: u64,
}

fn should_hide_for_foreground_change(
    dismiss: PopupDismissContext,
    foreground_window_handle: i64,
    _foreground_process_id: u32,
    foreground_process_name: &str,
    within_open_grace: bool,
) -> bool {
    dismiss.is_open
        && !dismiss.paste_pending
        && !within_open_grace
        && dismiss.popup_window_handle != 0
        && foreground_window_handle != 0
        && foreground_window_handle != dismiss.popup_window_handle
        && foreground_window_handle != dismiss.preview_window_handle
        && !is_transient_foreground_host(foreground_process_name)
}

/// True when a foreground change kept the panel open but moved the OS focus to
/// a Windows immersive text-services host (`TextInputHost` / `ctfmon`). Those
/// hosts live in a higher OS Z-order band, so re-asserting topmost keeps the
/// panel above the underlying app without covering them. Third-party desktop
/// IME candidate servers share the regular topmost band and must NOT trigger a
/// topmost re-assertion that would cover their candidate window.
fn foreground_kept_panel_without_focus(
    dismiss: PopupDismissContext,
    foreground_window_handle: i64,
    foreground_process_id: u32,
    foreground_process_name: &str,
) -> bool {
    dismiss.is_open
        && !dismiss.paste_pending
        && foreground_window_handle != 0
        && foreground_process_id != dismiss.current_process_id
        && foreground_window_handle != dismiss.popup_window_handle
        && foreground_window_handle != dismiss.preview_window_handle
        && is_system_text_services_host(foreground_process_name)
}

fn normalized_process_stem(process_name: &str) -> &str {
    let name = process_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(process_name);
    if name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(".exe") {
        &name[..name.len() - 4]
    } else {
        name
    }
}

fn is_system_text_services_host(process_name: &str) -> bool {
    const SYSTEM_HOSTS: [&str; 2] = ["textinputhost", "ctfmon"];
    let name = normalized_process_stem(process_name);
    SYSTEM_HOSTS
        .iter()
        .any(|host| name.eq_ignore_ascii_case(host))
}

fn is_third_party_ime_host(process_name: &str) -> bool {
    const IME_HOSTS: [&str; 2] = ["metasequoiaimeserver", "weaselserver"];
    let name = normalized_process_stem(process_name);
    IME_HOSTS.iter().any(|host| name.eq_ignore_ascii_case(host))
}

/// Windows text-services hosts and third-party IME candidate UI servers
/// transiently take focus while the user types in the search box; treating them
/// as an external foreground switch would dismiss the panel mid-composition.
pub(crate) fn is_transient_foreground_host(process_name: &str) -> bool {
    is_system_text_services_host(process_name) || is_third_party_ime_host(process_name)
}

#[cfg(test)]
fn should_hide_for_pointer_press(
    dismiss: PopupDismissContext,
    pressed_root_window_handle: i64,
    pressed_process_id: u32,
) -> bool {
    should_hide_for_pointer_press_with_session(
        dismiss,
        pressed_root_window_handle,
        pressed_process_id,
        0,
        0,
        0,
        0,
    )
}

fn should_hide_for_pointer_press_with_session(
    dismiss: PopupDismissContext,
    pressed_root_window_handle: i64,
    _pressed_process_id: u32,
    popup_requested_at_unix_ms: i64,
    popup_event_sequence: u64,
    pressed_at_unix_ms: i64,
    pressed_event_sequence: u64,
) -> bool {
    // A pointer sampled before this popup session began must not dismiss the
    // newly opened popup merely because IPC delivered it afterward. Zero is
    // the compatibility value used by older PlatformHost peers.
    let sampled_before_popup = (popup_event_sequence != 0
        && pressed_event_sequence != 0
        && pressed_event_sequence <= popup_event_sequence)
        || (popup_requested_at_unix_ms != 0
            && pressed_at_unix_ms != 0
            && pressed_at_unix_ms < popup_requested_at_unix_ms);
    if sampled_before_popup {
        return false;
    }

    // Presses anywhere outside the panel and its preview dismiss the panel —
    // including presses inside THIS application's other windows.
    dismiss.is_open
        && !dismiss.paste_pending
        && dismiss.popup_window_handle != 0
        && pressed_root_window_handle != 0
        && pressed_root_window_handle != dismiss.popup_window_handle
        && pressed_root_window_handle != dismiss.preview_window_handle
}

fn modifier_from_modifiers(modifiers: gpui_kit::Modifiers) -> Option<ClipboardClickModifier> {
    match (
        modifiers.control,
        modifiers.alt,
        modifiers.shift,
        modifiers.platform || modifiers.function,
    ) {
        (true, false, false, false) => Some(ClipboardClickModifier::Control),
        (false, true, false, false) => Some(ClipboardClickModifier::Alt),
        (false, false, true, false) => Some(ClipboardClickModifier::Shift),
        _ => None,
    }
}

pub(crate) fn modifiers_from_hotkey(hotkey: &nxtools_core::ClipboardHotKey) -> gpui_kit::Modifiers {
    let mut modifiers = gpui_kit::Modifiers::default();
    for modifier in &hotkey.modifiers {
        match modifier {
            nxtools_core::ClipboardHotKeyModifier::Control => modifiers.control = true,
            nxtools_core::ClipboardHotKeyModifier::Alt => modifiers.alt = true,
            nxtools_core::ClipboardHotKeyModifier::Shift => modifiers.shift = true,
            nxtools_core::ClipboardHotKeyModifier::Win => modifiers.platform = true,
        }
    }
    modifiers
}

pub(crate) fn reconcile_suppressed_summon_modifiers(
    suppressed: gpui_kit::Modifiers,
    observed: gpui_kit::Modifiers,
) -> gpui_kit::Modifiers {
    gpui_kit::Modifiers {
        control: suppressed.control && observed.control,
        alt: suppressed.alt && observed.alt,
        shift: suppressed.shift && observed.shift,
        platform: suppressed.platform && observed.platform,
        function: suppressed.function && observed.function,
    }
}

pub(crate) fn effective_click_modifiers(
    observed: gpui_kit::Modifiers,
    suppressed: gpui_kit::Modifiers,
) -> gpui_kit::Modifiers {
    gpui_kit::Modifiers {
        control: observed.control && !suppressed.control,
        alt: observed.alt && !suppressed.alt,
        shift: observed.shift && !suppressed.shift,
        platform: observed.platform && !suppressed.platform,
        function: observed.function && !suppressed.function,
    }
}

fn modifier_feedback_from_modifiers(
    modifiers: gpui_kit::Modifiers,
    actions: ClipboardModifierActions,
) -> Option<(ClipboardClickModifier, ClipboardClickAction)> {
    modifier_from_modifiers(modifiers).map(|modifier| (modifier, actions.action(modifier)))
}

fn action_from_modifiers(
    modifiers: gpui_kit::Modifiers,
    actions: ClipboardModifierActions,
) -> Option<ClipboardAction> {
    let (_, action) = modifier_feedback_from_modifiers(modifiers, actions)?;
    match action {
        ClipboardClickAction::OriginalPaste => Some(ClipboardAction::OriginalPaste),
        ClipboardClickAction::CopyOnly => Some(ClipboardAction::CopyOnly),
        ClipboardClickAction::PlainText => Some(ClipboardAction::PlainText),
        ClipboardClickAction::WithoutLineBreaks => Some(ClipboardAction::WithoutLineBreaks),
        ClipboardClickAction::Disabled => None,
    }
}

fn modifier_action_label(modifier: ClipboardClickModifier, action: ClipboardClickAction) -> String {
    format!(
        "{} · {}",
        modifier_label(modifier),
        click_action_label(action)
    )
}

fn clipboard_header_summary(category: &str, total_entries: usize) -> String {
    format!("{category} · {total_entries} 条")
}

fn header_summary_fits(summary: &str, available_width_px: f32) -> bool {
    if summary.is_empty() || available_width_px <= 0.0 {
        return false;
    }
    let estimated_px: f32 = summary
        .chars()
        .map(|ch| {
            if ch.is_ascii() || ch == '·' {
                6.5
            } else {
                12.0
            }
        })
        .sum();
    estimated_px + 6.0 <= available_width_px
}

fn modifier_label(modifier: ClipboardClickModifier) -> &'static str {
    match modifier {
        ClipboardClickModifier::Control => "Ctrl",
        ClipboardClickModifier::Alt => "Alt",
        ClipboardClickModifier::Shift => "Shift",
    }
}

fn click_action_label(action: ClipboardClickAction) -> &'static str {
    match action {
        ClipboardClickAction::OriginalPaste => "原格式粘贴",
        ClipboardClickAction::CopyOnly => "仅复制",
        ClipboardClickAction::PlainText => "纯文本／路径粘贴",
        ClipboardClickAction::WithoutLineBreaks => "去换行粘贴",
        ClipboardClickAction::Disabled => "不执行",
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CategoryWheelUpdate {
    offset: f32,
    changed: bool,
}

fn resolve_category_wheel_offset(
    current: f32,
    maximum: f32,
    delta_x: f32,
    delta_y: f32,
) -> CategoryWheelUpdate {
    if maximum <= 0.0 {
        return CategoryWheelUpdate {
            offset: 0.0,
            changed: current != 0.0,
        };
    }
    let delta = if delta_x.abs() > delta_y.abs() {
        delta_x
    } else {
        delta_y
    };
    let offset = (current + delta).clamp(-maximum, 0.0);
    CategoryWheelUpdate {
        offset,
        changed: offset != current,
    }
}

fn reordered_category_ids(
    current: &[String],
    source_id: &str,
    target_id: Option<&str>,
) -> Option<Vec<String>> {
    if target_id == Some(source_id) {
        return None;
    }
    let mut ordered = current.to_vec();
    let source_index = ordered.iter().position(|id| id == source_id)?;
    let source = ordered.remove(source_index);
    let target_index = target_id
        .and_then(|target_id| ordered.iter().position(|id| id == target_id))
        .unwrap_or(ordered.len());
    ordered.insert(target_index, source);
    Some(ordered)
}

fn category_tab_width(category: &ClipboardCategory) -> f32 {
    CATEGORY_HORIZONTAL_PADDING
        + CATEGORY_ICON_WIDTH
        + CATEGORY_ICON_TEXT_GAP
        + UnicodeWidthStr::width(category.name.as_str()) as f32 * CATEGORY_TEXT_CELL_WIDTH
}

fn history_menu_context(
    entry: &ClipboardItem,
    text_character_count: Option<usize>,
    custom_categories: &[ClipboardCategory],
    category_sources: &HashMap<String, HashSet<String>>,
    all_tags: &[nxtools_clipboard::ClipboardTag],
    item_tags: &[nxtools_clipboard::ClipboardTag],
    cx: &App,
) -> HistoryMenuContext {
    let process_name = entry.source.process_name.to_lowercase();
    let unavailable_hint = if custom_categories.is_empty() {
        Some("请先新建分类".to_owned())
    } else if process_name.is_empty() {
        Some("来源未知".to_owned())
    } else {
        None
    };
    let options = if unavailable_hint.is_some() {
        Vec::new()
    } else {
        custom_categories
            .iter()
            .map(|category| CategorySourceOption {
                category_id: category.id.clone(),
                name: category.name.clone(),
                included: category_sources
                    .get(&category.id)
                    .is_some_and(|sources| sources.contains(&process_name)),
            })
            .collect()
    };
    let tags = all_tags
        .iter()
        .map(|tag| TagMenuOption {
            tag_id: tag.id.clone(),
            name: tag.name.clone(),
            assigned: item_tags.iter().any(|assigned| assigned.id == tag.id),
        })
        .collect();
    let selection = nxtools_extensions::InputSelection {
        kind: match entry.kind {
            ClipboardKind::Text => nxtools_extensions::InputKind::Text,
            ClipboardKind::Image => nxtools_extensions::InputKind::Image,
            ClipboardKind::Files => nxtools_extensions::InputKind::Files,
        },
        count: if entry.kind == ClipboardKind::Files {
            entry.file_paths.len()
        } else {
            1
        },
        bytes: if entry.kind == ClipboardKind::Text {
            text_character_count.unwrap_or_else(|| entry.text.chars().count())
        } else {
            entry.file_paths.iter().map(String::len).sum()
        },
    };
    HistoryMenuContext {
        category_menu: CategorySourceMenu {
            options,
            unavailable_hint,
        },
        tags,
        extension_actions: crate::extensions::manual_actions::available_for(
            "clipboard",
            Some(selection),
            cx,
        ),
    }
}

fn category_strip_width(categories: &[ClipboardCategory]) -> f32 {
    let tabs = categories.iter().map(category_tab_width).sum::<f32>();
    let gaps = categories.len().saturating_sub(1) as f32 * CATEGORY_GAP;
    tabs + gaps
}

fn category_tab(
    theme: Theme,
    category: ClipboardCategory,
    selected: bool,
    focus: gpui_kit::FocusHandle,
    panel: WeakEntity<ClipboardPanel>,
    cx: &mut App,
) -> gpui_kit::AnyElement {
    let tab_width = category_tab_width(&category);
    let label = category.name.clone();
    let tooltip_label = if category.kind == ClipboardCategoryKind::Custom {
        format!("{} · 拖动排序 · 右键管理", category.name)
    } else {
        format!("{} · 拖动排序", category.name)
    };
    let icon = category_icon(category.kind);
    let category_id = category.id.clone();
    let click_category_id = category.id.clone();
    let drop_target_id = category.id.clone();
    let edit_category = category.clone();
    let delete_category_id = category.id.clone();
    let drag = CategoryDrag {
        category: category.clone(),
        position: point(px(0.0), px(0.0)),
    };
    let is_custom = category.kind == ClipboardCategoryKind::Custom;
    let _ = cx;
    let click_panel = panel.clone();
    let tab_debug_id = category_id.clone();
    let tab = div()
        .id(gpui_kit::SharedString::from(format!(
            "category-{category_id}"
        )))
        .debug_selector(move || format!("clipboard-category-tab-{tab_debug_id}"))
        .tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
        .w(px(tab_width))
        .flex_none()
        .child(
            Tab::new()
                .underline()
                .xsmall()
                .selected(selected)
                .aria_label(label.clone())
                .w_full()
                .px_2()
                .track_focus(&focus)
                .focus_visible(move |style| style.bg(theme.accent_soft))
                .on_click(move |_, window, app| {
                    app.stop_propagation();
                    focus.focus(window, app);
                    let category_id = click_category_id.clone();
                    let _ = click_panel.update(app, |panel, cx| {
                        panel.select_category(category_id, cx);
                    });
                })
                .on_drag(drag, |drag: &CategoryDrag, position, _window, cx| {
                    cx.new(|_| drag.clone().at(position))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(Icon::new(icon).size(px(12.0)))
                        .child(label),
                ),
        )
        .drag_over::<CategoryDrag>(move |style, drag, _, _| {
            if drag.category.id == drop_target_id {
                style
            } else {
                style.border_color(theme.accent).bg(theme.accent_soft)
            }
        })
        .on_drop({
            let panel = panel.clone();
            let target_id = category.id.clone();
            move |drag: &CategoryDrag, _window, app| {
                let _ = panel.update(app, |panel, cx| {
                    panel.reorder_category(&drag.category.id, Some(&target_id), cx);
                });
            }
        });
    let tab = if is_custom {
        tab.context_menu(move |menu, _window, _cx| {
            context_menu_shell(menu)
                .item(
                    context_menu_item(
                        theme,
                        "clipboard-category-menu-rename",
                        "重命名",
                        MaterialIcon::Edit,
                        MenuTone::Normal,
                    )
                    .on_click({
                        let panel = panel.clone();
                        let category = edit_category.clone();
                        move |_event, window, app| {
                            let _ = panel.update(app, |panel, cx| {
                                panel.begin_category_editor(Some(&category), window, cx);
                            });
                        }
                    }),
                )
                .item(
                    context_menu_item(
                        theme,
                        "clipboard-category-menu-delete",
                        "删除分类",
                        MaterialIcon::Delete,
                        MenuTone::Danger,
                    )
                    .on_click({
                        let panel = panel.clone();
                        let category_id = delete_category_id.clone();
                        move |_event, _window, app| {
                            let _ = panel.update(app, |panel, cx| {
                                panel.delete_category(&category_id, cx);
                            });
                        }
                    }),
                )
        })
        .into_any_element()
    } else {
        tab.into_any_element()
    };
    div()
        .w(px(tab_width))
        .h(px(CONTROL_HEIGHT_ACTION))
        .flex_none()
        .child(tab)
        .into_any_element()
}
fn dialog_button(
    _theme: Theme,
    label: &'static str,
    primary: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    Button::new(gpui_kit::SharedString::from(format!(
        "clipboard-dialog-button-{label}"
    )))
    .label(label)
    .small()
    .when(primary, |button| button.primary())
    .when(!primary, |button| button.outline())
    .on_click(move |event, window, cx| {
        cx.stop_propagation();
        on_click(event, window, cx);
    })
}
pub(crate) fn panel_bounds(
    request: &ClipboardPanelRequest,
    panel_size: nxtools_core::ClipboardPanelSize,
    cx: &App,
) -> (Bounds<gpui_kit::Pixels>, Option<gpui_kit::DisplayId>) {
    let desired_size = size(px(panel_size.width as f32), px(panel_size.height as f32));
    let placement = monitor_placement::cursor_monitor_placement(
        request.cursor_monitor,
        request.cursor_display_index,
        request.cursor_monitor_dpi,
        cx,
    );
    let scale = placement.scale;
    let cursor = point(
        px(request.cursor_x as f32 / scale),
        px(request.cursor_y as f32 / scale),
    );
    let screen = placement.work_area;
    let panel_size = size(
        desired_size.width.min(screen.size.width),
        desired_size.height.min(screen.size.height),
    );
    let max_x = screen.right() - panel_size.width;
    let max_y = screen.bottom() - panel_size.height;
    let origin = point(
        clamp_pixels(cursor.x + px(12.0), screen.left(), max_x),
        clamp_pixels(cursor.y + px(12.0), screen.top(), max_y),
    );
    (
        Bounds {
            origin,
            size: panel_size,
        },
        placement.display_id,
    )
}

fn clamp_pixels(
    value: gpui_kit::Pixels,
    minimum: gpui_kit::Pixels,
    maximum: gpui_kit::Pixels,
) -> gpui_kit::Pixels {
    if maximum < minimum || value < minimum {
        minimum
    } else if value > maximum {
        maximum
    } else {
        value
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod notification_tests;

#[cfg(test)]
mod efficiency_tests;

#[cfg(test)]
mod history_identity_tests;

#[cfg(test)]
mod auxiliary_theme_tests;

#[cfg(test)]
pub(crate) mod corner_surface_tests;
