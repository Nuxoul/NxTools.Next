use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::{ScrollableElement, Scrollbar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    Anchor, AnyElement, AnyWindowHandle, App, Context, Entity, FocusHandle, IntoElement,
    KeyDownEvent, MouseButton, ObjectFit, Render, ScrollHandle, ScrollStrategy, Subscription,
    UniformListScrollHandle, Window, div, img, point, prelude::*, px, uniform_list,
};
use nxtools_core::{
    ClipboardClickAction, ClipboardClickModifier, ClipboardHotKey, ClipboardHotKeyModifier,
    ClipboardSettings, CustomCommandSettings, SystemSettings,
};
use nxtools_download::{
    DownloadBatchAction, DownloadEngineTask, DownloadFault, DownloadFaultCode, DownloadProgress,
    DownloadQueuePlacement, DownloadSegment, DownloadSegmentState, DownloadStatus,
    DownloadTaskDetail, DownloadTaskId, DownloadTaskTimelineEntry, DownloadTaskTimelineEvent,
    RequestOrigin,
};
use nxtools_ipc::PlatformBridge;
use nxtools_protocol::{
    BeginWindowMoveCommand, PlatformCommand, SetWindowMinimizedCommand, SetWindowVisibilityCommand,
    ToggleWindowMaximizedCommand,
};
use nxtools_protocol::{IndexPhase, IndexStatus, ShellOpenAction};
use tracing::info;

use crate::clipboard::ClipboardApplication;
use crate::downloads::DownloadApplication;
use crate::icons::MaterialIcon;
use crate::network_settings::NetworkSettingsApplication;
use crate::notifications::NotificationCenter;
use crate::quick_launch::{
    QuickLaunchApplication, QuickLaunchApplicationEvent, QuickLaunchHotkeyLifecycle,
    QuickLaunchPerformanceSnapshot,
};
use crate::shell::{MainModule, ShellState};
use crate::theme::Theme;
use crate::ui::components::action::{
    SegmentedOption, action_button, focused_action, icon_action, labelled_icon_action,
    segmented_control,
};
use crate::ui::components::custom_command_editor::{
    CustomCommandEditorActions, CustomCommandEditorInputs, CustomCommandEditorState,
    custom_command_editor,
};
use crate::ui::components::hotkey::{HotkeyFieldState, hotkey_field};
use crate::ui::components::menu::{MenuTone, context_menu_item, context_menu_shell};
use crate::ui::components::path_list::path_exclusion_setting;
use crate::ui::components::quick_launch_diagnostics::{
    QuickLaunchDiagnosticsActions, QuickLaunchDiagnosticsData, quick_launch_diagnostics,
};
use crate::ui::components::state::{
    empty_state, inline_error_state, interactive_state, progress_state,
};
use crate::ui::components::titlebar::ModuleHeader;
use crate::ui::components::volume_scope::{
    automatic_volume_scope_row, empty_volume_scope_row, volume_scope_row, volume_scope_setting,
};
#[cfg(test)]
use crate::ui::metrics::SPACING_12;
use crate::ui::metrics::{
    BADGE_HEIGHT, CONTROL_HEIGHT_ACTION, RADIUS_CONTROL, SIDEBAR_WIDTH, SPACING_4, SPACING_8,
    TITLEBAR_HEIGHT,
};
use crate::ui::typography::{
    LINE_HEIGHT_LABEL, LINE_HEIGHT_PAGE_TITLE, TEXT_LABEL, TEXT_META, TEXT_PAGE_TITLE,
    UI_MONO_FONT_FAMILY,
};
mod about;
mod archive_page;
#[cfg(test)]
mod archive_page_tests;
mod clipboard_page;
pub(crate) mod download_page;
mod extensions_page;
#[cfg(test)]
mod hotkey_reset_tests;
mod integration_setup;
mod notifications;
mod quick_launch_page;
mod shell;
pub(crate) mod tools_page;
#[cfg(debug_assertions)]
pub(crate) mod visual_preview;

use self::clipboard_page::*;
#[cfg(test)]
pub(crate) use self::download_page::projection_tests;
use self::download_page::*;
pub(crate) use self::download_page::{download_failure_summary, format_duration};
pub(crate) use self::quick_launch_page::QuickLaunchSettingsPage;
#[cfg(test)]
use self::quick_launch_page::*;

#[cfg(test)]
const QUICK_FIND_SCROLL_EASING: f32 = 0.42;
#[cfg(test)]
const QUICK_FIND_SCROLL_TARGET_SNAP_DISTANCE: f32 = 128.0;
const QUICK_LAUNCH_SETTINGS_NAV_WIDTH: f32 = 188.0;
const DOWNLOAD_FILTER_STRIP_HEIGHT: f32 = 38.0;
const DOWNLOAD_FILTER_SEGMENTED_WIDTH: f32 = 576.0;
const DOWNLOAD_TABLE_HEADER_HEIGHT: f32 = 28.0;
const DOWNLOAD_TASK_ROW_HEIGHT: f32 = 48.0;
const DOWNLOAD_BATCH_TOOLBAR_HEIGHT: f32 = 36.0;
const DOWNLOAD_DETAIL_HEIGHT: f32 = 176.0;
const DOWNLOAD_DETAIL_MIN_HEIGHT: f32 = 120.0;
const DOWNLOAD_DETAIL_MAX_RATIO: f32 = 0.6;
const DOWNLOAD_DETAIL_TAB_HEIGHT: f32 = 30.0;
const DOWNLOAD_DETAIL_LABEL_WIDTH: f32 = 52.0;
const DOWNLOAD_SEARCH_DIAGNOSTIC_DELAY: Duration = Duration::from_millis(250);
const DOWNLOAD_TRANSFERRED_COLUMN_WIDTH: f32 = 90.0;
const DOWNLOAD_SPEED_COLUMN_WIDTH: f32 = 54.0;
const DOWNLOAD_REMAINING_COLUMN_WIDTH: f32 = 36.0;
const DOWNLOAD_ERROR_TOOLTIP_WIDTH: f32 = 320.0;
const DOWNLOAD_ERROR_TOOLTIP_MAX_HEIGHT: f32 = 144.0;
const DOWNLOAD_ERROR_TOOLTIP_SURFACE_MAX_WIDTH: f32 = 340.0;
const DOWNLOAD_ERROR_TOOLTIP_SURFACE_MAX_HEIGHT: f32 = 170.0;
const DOWNLOAD_PROGRESS_COLUMN_WIDTH: f32 = DOWNLOAD_TRANSFERRED_COLUMN_WIDTH
    + DOWNLOAD_SPEED_COLUMN_WIDTH
    + DOWNLOAD_REMAINING_COLUMN_WIDTH;
const DOWNLOAD_STATUS_COLUMN_WIDTH: f32 = 68.0;
const DOWNLOAD_CATEGORY_COLUMN_WIDTH: f32 = 64.0;
const DOWNLOAD_CREATED_COLUMN_WIDTH: f32 = 68.0;
const DOWNLOAD_SAVE_PATH_COLUMN_WIDTH: f32 = 148.0;
const DOWNLOAD_COMPLETED_COLUMN_WIDTH: f32 = 68.0;
const DOWNLOAD_DURATION_COLUMN_WIDTH: f32 = 64.0;
pub(crate) struct MainWindow {
    theme: Theme,
    shell: ShellState,
    clipboard: gpui_kit::WeakEntity<ClipboardApplication>,
    quick_launch: gpui_kit::WeakEntity<QuickLaunchApplication>,
    downloads: gpui_kit::WeakEntity<DownloadApplication>,
    extension_application: Option<Entity<crate::extensions::ExtensionApplication>>,
    extension_manager: Option<Entity<extensions_page::ExtensionManagerView>>,
    archive_settings: Option<Entity<archive_page::ArchiveSettingsView>>,
    network_settings: Option<Entity<NetworkSettingsApplication>>,
    platform: Option<Rc<PlatformBridge>>,
    native_window_handle: i64,
    system_settings: Rc<RefCell<SystemSettings>>,
    notifications: Entity<NotificationCenter>,
    download_search_input: gpui_kit::Entity<InputState>,
    download_expected_hash_input: gpui_kit::Entity<InputState>,
    download_hash_input_task: Option<DownloadTaskId>,
    download_file_hash: download_page::DownloadFileHashState,
    custom_command_keyword: gpui_kit::Entity<InputState>,
    custom_command_title: gpui_kit::Entity<InputState>,
    custom_command_program: gpui_kit::Entity<InputState>,
    custom_command_arguments: gpui_kit::Entity<InputState>,
    custom_command_working_directory: gpui_kit::Entity<InputState>,
    quick_launch_settings_page: QuickLaunchSettingsPage,
    quick_launch_settings_page_synced: QuickLaunchSettingsPage,
    quick_launch_settings_state: gpui_kit::Entity<gpui_kit::component::setting::SettingsState>,
    clipboard_settings_state: gpui_kit::Entity<gpui_kit::component::setting::SettingsState>,
    exclusion_focus: FocusHandle,
    selected_index_exclusion: Option<usize>,
    selected_custom_command: Option<usize>,
    custom_command_draft_generation: u64,
    pending_custom_command_program_picker: Option<PendingCustomCommandProgramPicker>,
    selected_download_task: Option<DownloadTaskId>,
    selected_download_tasks: HashSet<DownloadTaskId>,
    download_selection_anchor: Option<DownloadTaskId>,
    download_row_drag_candidate: Option<download_page::DownloadRowDragCandidate>,
    download_row_drag_suppress_click: bool,
    #[cfg(test)]
    download_drag_hwnd_override: Option<i64>,
    download_filter: DownloadTaskFilter,
    download_sort: DownloadSortState,
    download_columns: DownloadListColumnConfig,
    download_list_scroll: UniformListScrollHandle,
    download_icon_rows: Option<Vec<DownloadTaskId>>,
    tools_scroll: ScrollHandle,
    tool_settings_windows: HashMap<&'static str, AnyWindowHandle>,
    download_search_log_generation: u64,
    download_detail_tab: DownloadDetailTab,
    download_detail_scroll: ScrollHandle,
    download_detail_height: f32,
    download_detail_drag_start_y: Rc<std::cell::Cell<gpui_kit::Pixels>>,
    download_detail_resize_gesture: Option<(uuid::Uuid, std::time::Instant)>,
    requested_download_detail: Option<DownloadTaskId>,
    download_detail_scope: Option<crate::downloads::DownloadDetailScope>,
    custom_command_run_as_admin: bool,
    custom_command_run_silently: bool,
    hotkey_focus: FocusHandle,
    module_focus: [FocusHandle; 6],
    tool_focus: FocusHandle,
    currency_tool_focus: FocusHandle,
    floating_tool_focus: FocusHandle,
    desktop_tool_focus: FocusHandle,
    mouse_gestures_tool_focus: FocusHandle,
    blue_light_filter_tool_focus: FocusHandle,
    selection_dot_tool_focus: FocusHandle,
    markdown_reader_tool_focus: FocusHandle,
    recording_hotkey: Option<HotkeyRecordingTarget>,
    clipboard_overview: ClipboardOverview,
    clipboard_overview_generation: u64,
    clipboard_overview_loading: bool,
    clipboard_overview_dirty: bool,
    capacity_editor: clipboard_page::CapacityEditor,
    clipboard_group2: clipboard_page::ClipboardGroup2Editor,
    _subscriptions: Vec<Subscription>,
    integration_setup_offered: bool,
    integration_setup_window: Option<AnyWindowHandle>,
    about_window: Option<AnyWindowHandle>,
    window_visible: bool,
}

pub(crate) struct MainWindowShellContext {
    pub(crate) settings: Option<Entity<NetworkSettingsApplication>>,
    pub(crate) platform: Option<Rc<PlatformBridge>>,
    pub(crate) system_settings: Rc<RefCell<SystemSettings>>,
}

struct MainWindowVisibilityGlobal(gpui_kit::WeakEntity<MainWindow>);

impl gpui_kit::Global for MainWindowVisibilityGlobal {}

pub(crate) fn register_main_window_visibility(
    main_window: gpui_kit::WeakEntity<MainWindow>,
    cx: &mut App,
) {
    cx.set_global(MainWindowVisibilityGlobal(main_window));
}

pub(crate) fn notify_main_window_visibility(visible: bool, cx: &mut App) {
    let Some(main_window) = cx
        .try_global::<MainWindowVisibilityGlobal>()
        .map(|global| global.0.clone())
    else {
        return;
    };
    cx.defer(move |cx| {
        let _ = main_window.update(cx, |main, cx| main.set_window_visible(visible, cx));
    });
}
impl MainWindow {
    pub(crate) fn render_tools(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        tools_page::render_tools(self, window, cx)
    }

    pub(crate) fn set_initial_window_visible(&mut self, visible: bool) {
        self.window_visible = visible;
    }

    #[cfg(test)]
    pub(crate) fn window_visible(&self) -> bool {
        self.window_visible
    }

    pub(crate) fn set_window_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.window_visible == visible {
            return;
        }
        self.window_visible = visible;
        if visible {
            cx.notify();
        }
    }

    /// Owner changes repaint only the page that shows them; every show and module switch renders
    /// from the owners' current state.
    fn presents(&self, module: MainModule) -> bool {
        self.window_visible && self.shell.active_module() == module
    }

    pub(crate) fn new(
        clipboard: gpui_kit::WeakEntity<ClipboardApplication>,
        quick_launch: gpui_kit::WeakEntity<QuickLaunchApplication>,
        downloads: gpui_kit::WeakEntity<DownloadApplication>,
        shell_context: MainWindowShellContext,
        notifications: Entity<NotificationCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let download_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索文件名或地址"));
        let download_expected_hash_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴预期 MD5 或 SHA-256（支持 sha256: / md5: 前缀）")
        });
        let initial_custom_command = quick_launch.upgrade().and_then(|application| {
            application
                .read(cx)
                .settings()
                .custom_commands
                .first()
                .cloned()
        });
        let initial_keyword = initial_custom_command
            .as_ref()
            .map_or_else(String::new, |command| command.keyword.clone());
        let initial_title = initial_custom_command
            .as_ref()
            .map_or_else(String::new, |command| command.title.clone());
        let initial_program = initial_custom_command
            .as_ref()
            .map_or_else(String::new, |command| command.program.clone());
        let initial_arguments = initial_custom_command
            .as_ref()
            .map_or_else(String::new, |command| command.argument_template.clone());
        let initial_working_directory = initial_custom_command
            .as_ref()
            .map_or_else(String::new, |command| command.working_directory.clone());
        let custom_command_keyword = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial_keyword.clone())
                .placeholder("关键词")
        });
        let custom_command_title = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial_title.clone())
                .placeholder("显示名称")
        });
        let custom_command_program = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial_program.clone())
                .placeholder(r"C:\Tools\tool.exe")
        });
        let custom_command_arguments = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial_arguments.clone())
                .placeholder("--query %s 或 --name %s1")
        });
        let custom_command_working_directory = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial_working_directory.clone())
                .placeholder("可选工作目录")
        });
        let download_search_subscription = cx.subscribe_in(
            &download_search_input,
            window,
            |this, input, event: &InputEvent, _window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let query = input.read(cx).value().trim().to_owned();
                let selected_visible = this.downloads.upgrade().is_some_and(|app| {
                    app.read(cx).tasks().iter().any(|task| {
                        Some(task.task.id()) == this.selected_download_task
                            && this.download_filter.matches(task.task.status())
                            && download_task_matches_search(task, &query)
                    })
                });
                if !selected_visible {
                    this.retire_download_detail_scope(cx);
                }
                this.download_list_scroll
                    .scroll_to_item(0, ScrollStrategy::Top);
                this.download_search_log_generation =
                    this.download_search_log_generation.wrapping_add(1).max(1);
                let generation = this.download_search_log_generation;
                cx.notify();
                let background = cx.background_executor().clone();
                cx.spawn(async move |this, cx| {
                    background.timer(DOWNLOAD_SEARCH_DIAGNOSTIC_DELAY).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.download_search_log_generation != generation
                            || this.download_search_input.read(cx).value().trim() != query
                        {
                            return;
                        }
                        let result_count = this.downloads.upgrade().map_or(0, |application| {
                            application
                                .read(cx)
                                .tasks()
                                .iter()
                                .filter(|task| this.download_filter.matches(task.task.status()))
                                .filter(|task| download_task_matches_search(task, &query))
                                .count()
                        });
                        info!(
                            event = "download.list.search_changed",
                            query_length = query.chars().count(),
                            result_count,
                            "download task search changed"
                        );
                    });
                })
                .detach();
            },
        );
        let clipboard_subscription = clipboard.upgrade().map(|application| {
            cx.observe(&application, |this, _, cx| {
                this.clipboard_overview_dirty = true;
                // Tools renders the link-detector and currency switches owned by the clipboard.
                if this.presents(MainModule::Clipboard) || this.presents(MainModule::Tools) {
                    cx.notify();
                }
            })
        });
        let quick_launch_subscription = quick_launch.upgrade().map(|application| {
            cx.observe(&application, |this, _, cx| {
                if this.presents(MainModule::QuickFind) {
                    cx.notify();
                }
            })
        });
        let downloads_subscription = downloads.upgrade().map(|application| {
            cx.observe(&application, |this, _, cx| {
                if this.presents(MainModule::Downloads) {
                    cx.notify();
                }
            })
        });
        let download_batch_selection = downloads.upgrade().map(|application| {
            cx.subscribe(
                &application,
                |this, _, event: &crate::downloads::DownloadApplicationEvent, cx| match event {
                    crate::downloads::DownloadApplicationEvent::SelectBatchFailures {
                        task_ids,
                    } => {
                        let task_ids = task_ids.clone();
                        let owner = cx.entity().downgrade();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.selected_download_tasks = task_ids.iter().copied().collect();
                                this.selected_download_task = task_ids.first().copied();
                                this.download_selection_anchor = this.selected_download_task;
                                this.requested_download_detail = None;
                                cx.notify();
                            });
                        });
                    }
                    crate::downloads::DownloadApplicationEvent::TaskProgressUpdated { .. }
                        if this.presents(MainModule::Downloads) =>
                    {
                        cx.notify();
                    }
                    _ => {}
                },
            )
        });
        let window_activation_subscription =
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && !this.window_visible {
                    this.window_visible = true;
                    cx.notify();
                }
            });
        let quick_launch_event_subscription = quick_launch.upgrade().map(|application| {
            cx.subscribe_in(
                &application,
                window,
                |this, _application, event: &QuickLaunchApplicationEvent, window, cx| {
                    let QuickLaunchApplicationEvent::CustomCommandProgramPicked {
                        correlation_id,
                        index,
                        path,
                    } = event;
                    let matches_current_draft = this
                        .pending_custom_command_program_picker
                        .is_some_and(|pending| {
                            pending.correlation_id == *correlation_id
                                && pending.command_index == *index
                                && pending.draft_generation == this.custom_command_draft_generation
                        })
                        && this.selected_custom_command == Some(*index);
                    if matches_current_draft {
                        let generation = this.custom_command_draft_generation;
                        this.pending_custom_command_program_picker = None;
                        let index = *index;
                        let path = path.clone();
                        let input = this.custom_command_program.clone();
                        let view = cx.entity().downgrade();
                        let source_window = window.window_handle();
                        cx.defer(move |cx| {
                            let still_selected = view
                                .update(cx, |this, _| {
                                    this.selected_custom_command == Some(index)
                                        && this.custom_command_draft_generation == generation
                                })
                                .unwrap_or(false);
                            if !still_selected {
                                return;
                            }
                            cx.defer(move |cx| {
                                let _ = source_window.update(cx, |_, window, cx| {
                                    input.update(cx, |input, cx| {
                                        input.set_value(path, window, cx);
                                    });
                                });
                            });
                        });
                    }
                },
            )
        });
        let download_expected_hash_subscription = cx.subscribe_in(
            &download_expected_hash_input,
            window,
            |_this, _input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let detail_release = cx.on_release(|this, cx| {
            this.cancel_download_file_hash();
            if let Some(scope) = this.download_detail_scope.take() {
                scope.retire();
                let application = this.downloads.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |app, _| app.retire_task_detail_scope(&scope));
                });
            }
        });
        let detail_window = window.window_handle().window_id();
        let detail_view = cx.entity().downgrade();
        let detail_close = cx.on_window_closed(move |cx, closed| {
            if closed == detail_window {
                if let Ok(Some(scope)) =
                    detail_view.read_with(cx, |view, _| view.download_detail_scope.clone())
                {
                    scope.retire();
                }
                let view = detail_view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |view, cx| view.retire_download_detail_scope(cx));
                });
            }
        });
        let notification_subscription = cx.observe(&notifications, |_, _, cx| cx.notify());
        let hotkey_focus = cx.focus_handle();
        let hotkey_focus_subscription =
            cx.on_focus_out(&hotkey_focus, window, |this, _event, _window, cx| {
                if this.recording_hotkey.take().is_some() {
                    this.defer_all_hotkey_recording(false, cx);
                    cx.notify();
                }
            });
        let mut subscriptions = vec![
            download_search_subscription,
            download_expected_hash_subscription,
        ];
        subscriptions.extend(clipboard_subscription);
        subscriptions.extend(quick_launch_subscription);
        subscriptions.extend(downloads_subscription);
        subscriptions.extend(download_batch_selection);
        subscriptions.extend(quick_launch_event_subscription);
        subscriptions.push(notification_subscription);
        subscriptions.push(detail_release);
        subscriptions.push(detail_close);
        subscriptions.push(hotkey_focus_subscription);
        subscriptions.push(window_activation_subscription);
        let initial_download_sort = downloads
            .clone()
            .upgrade()
            .map(|application| {
                let (key, descending) = application.read(cx).task_list_sort();
                let key = key
                    .as_deref()
                    .and_then(DownloadSortKey::from_diagnostic_name)
                    .unwrap_or_default();
                DownloadSortState {
                    key,
                    descending: descending.unwrap_or_else(|| key.default_descending()),
                }
            })
            .unwrap_or_default();
        let initial_download_columns = downloads
            .clone()
            .upgrade()
            .map(|application| {
                DownloadListColumnConfig::from_saved(
                    application.read(cx).task_list_visible_columns(),
                )
            })
            .unwrap_or_default();
        let extension_application = quick_launch.upgrade().map(|quick| {
            let (config, config_path) = quick.read(cx).extension_config_snapshot();
            let platform = shell_context.platform.clone();
            let quick = quick.downgrade();
            let application = cx.new(|_| {
                crate::extensions::ExtensionApplication::new(config, config_path, platform, quick)
            });
            crate::extensions::register_global(&application, cx);
            application.update(cx, |application, cx| {
                application.bind_ui(clipboard.clone(), notifications.clone(), cx)
            });
            subscriptions.push(cx.subscribe_in(
                &application,
                window,
                |main, _, request: &crate::extensions::SettingsRequested, window, cx| {
                    main.defer_extension_settings(request.clone(), window, cx);
                },
            ));
            application
        });
        let archive_settings = quick_launch.upgrade().map(|application| {
            let (config, path) = application.read(cx).extension_config_snapshot();
            cx.new(|cx| archive_page::ArchiveSettingsView::new(config.archive, path, window, cx))
        });
        let clipboard_settings_state =
            cx.new(|cx| gpui_kit::component::setting::SettingsState::new(window, cx));
        let quick_launch_settings_state =
            cx.new(|cx| gpui_kit::component::setting::SettingsState::new(window, cx));
        Self {
            theme: Theme::zed_dark(),
            shell: ShellState::default(),
            clipboard,
            quick_launch,
            extension_application,
            extension_manager: None,
            archive_settings,
            downloads: downloads.clone(),
            network_settings: shell_context.settings,
            platform: shell_context.platform,
            native_window_handle: crate::ui::native_window_handle(window).unwrap_or_default(),
            system_settings: shell_context.system_settings,
            integration_setup_offered: false,
            integration_setup_window: None,
            about_window: None,
            window_visible: true,
            notifications,
            download_search_input,
            download_expected_hash_input,
            download_hash_input_task: None,
            download_file_hash: download_page::DownloadFileHashState::default(),
            custom_command_keyword,
            custom_command_title,
            custom_command_program,
            custom_command_arguments,
            custom_command_working_directory,
            quick_launch_settings_page: QuickLaunchSettingsPage::default(),
            quick_launch_settings_page_synced: QuickLaunchSettingsPage::default(),
            quick_launch_settings_state,
            clipboard_settings_state,
            exclusion_focus: cx.focus_handle(),
            selected_index_exclusion: None,
            selected_custom_command: initial_custom_command.as_ref().map(|_| 0),
            custom_command_draft_generation: 0,
            pending_custom_command_program_picker: None,
            selected_download_task: None,
            selected_download_tasks: HashSet::new(),
            download_selection_anchor: None,
            download_row_drag_candidate: None,
            download_row_drag_suppress_click: false,
            #[cfg(test)]
            download_drag_hwnd_override: None,
            download_filter: DownloadTaskFilter::default(),
            download_sort: initial_download_sort,
            download_columns: initial_download_columns,
            download_list_scroll: UniformListScrollHandle::new(),
            download_icon_rows: None,
            tools_scroll: ScrollHandle::new(),
            tool_settings_windows: HashMap::new(),
            download_search_log_generation: 0,
            download_detail_tab: DownloadDetailTab::default(),
            download_detail_scroll: ScrollHandle::new(),
            download_detail_height: DOWNLOAD_DETAIL_HEIGHT,
            download_detail_drag_start_y: Rc::new(std::cell::Cell::new(px(0.0))),
            download_detail_resize_gesture: None,
            requested_download_detail: None,
            download_detail_scope: None,
            clipboard_overview: ClipboardOverview::default(),
            clipboard_overview_generation: 0,
            clipboard_overview_loading: false,
            clipboard_overview_dirty: true,
            capacity_editor: clipboard_page::CapacityEditor::default(),
            clipboard_group2: clipboard_page::ClipboardGroup2Editor::default(),
            custom_command_run_as_admin: initial_custom_command
                .as_ref()
                .is_some_and(|command| command.run_as_admin),
            custom_command_run_silently: initial_custom_command
                .as_ref()
                .is_some_and(|command| command.run_silently),
            hotkey_focus,
            module_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            tool_focus: cx.focus_handle().tab_stop(true),
            currency_tool_focus: cx.focus_handle().tab_stop(true),
            floating_tool_focus: cx.focus_handle().tab_stop(true),
            desktop_tool_focus: cx.focus_handle().tab_stop(true),
            mouse_gestures_tool_focus: cx.focus_handle().tab_stop(true),
            blue_light_filter_tool_focus: cx.focus_handle().tab_stop(true),
            selection_dot_tool_focus: cx.focus_handle().tab_stop(true),
            markdown_reader_tool_focus: cx.focus_handle().tab_stop(true),
            recording_hotkey: None,
            _subscriptions: subscriptions,
        }
    }
}
impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "profiling-tracy")]
        let _trace_span = tracing::info_span!(
            "gpui.MainWindow.render",
            visible = self.window_visible,
            module = ?self.shell.active_module()
        )
        .entered();
        crate::profiling::frame_mark();
        crate::ui::motion::observe_motion(window, cx);
        crate::theme::observe_theme(window, cx);
        self.theme = Theme::active(cx);
        if self.shell.active_module() != MainModule::Downloads {
            self.retire_download_detail_scope(cx);
        }
        if self.presents(MainModule::Clipboard)
            && self.clipboard_overview_dirty
            && !self.clipboard_overview_loading
        {
            self.request_clipboard_overview(cx);
        }
        let module = self.shell.active_module();
        let content = match module {
            MainModule::Downloads => self.render_downloads(window, cx),
            MainModule::QuickFind => self.render_quick_find(cx),
            MainModule::Clipboard => self.render_clipboard(cx),
            MainModule::Tools => self.render_tools(window, cx),
            MainModule::Extensions => self.render_extensions(window, cx),
            MainModule::Archive => self.render_archive(),
        };
        // Module switches fade the content in once (120 ms); navigation, title and scroll anchors
        // stay put, and the same module re-rendering never replays it.
        let content = crate::ui::motion::animated_surface(
            format!("main-module-{module:?}"),
            crate::ui::motion::ENTER_DURATION,
            content,
            0.0,
            0.0,
        );
        div()
            .id("nxtools-main-window")
            .debug_selector(|| "nxtools-main-window".into())
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&self.hotkey_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.recording_hotkey.is_some() {
                    this.handle_hotkey_recording(event, cx);
                }
            }))
            .bg(self.theme.canvas)
            .text_color(self.theme.text)
            .flex()
            .flex_col()
            .child(self.render_titlebar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_sidebar(window, cx))
                    .child({
                        let area = div().flex_1().min_w_0().h_full();
                        match crate::ui::material::paint::content_layer(window, cx) {
                            // One content layer under the clear title bar and sidebar.
                            Some(layer) => {
                                let dark = cx
                                    .try_global::<crate::theme::UiThemeState>()
                                    .copied()
                                    .unwrap_or_default()
                                    .is_dark();
                                area.bg(layer)
                                    .when(crate::ui::material::rounded_corners(cx), |area| {
                                        area.rounded_tl(gpui_kit::px(
                                            crate::theme::material::WINDOW_RADIUS,
                                        ))
                                    })
                                    .border_t_1()
                                    .border_l_1()
                                    .border_color(crate::theme::material::card_stroke(dark))
                            }
                            None => area,
                        }
                        .child(content)
                    }),
            )
            .child(self.render_notifications(window, cx))
    }
}
#[cfg(test)]
mod currency_tests;
#[cfg(test)]
mod floating_assistant_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod command_naming_tests;
