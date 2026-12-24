use super::*;
use crate::ui::components::popover::list_box;
use crate::ui::components::tooltip::bounded_text_tooltip;
use crate::ui::metrics::ordinary_rem;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonGroup;
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{
    InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupButton,
};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::{Animation, AnimationExt, EntityInputHandler as _, ease_out_quint};
use nxtools_protocol::SetWindowBoundsCenteredCommand;

mod template;

/// Translates raw engine failure text into guidance the user can act on.
/// The engine strings stay canonical for logs; only the surfaced message is
/// humanized.
fn decode_percent_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hi = (bytes[index + 1] as char).to_digit(16)?;
            let lo = (bytes[index + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn is_safe_fallback_file_name(candidate: &str) -> bool {
    if candidate.is_empty()
        || candidate.len() > 180
        || matches!(candidate, "." | "..")
        || candidate.ends_with(['.', ' '])
    {
        return false;
    }
    if candidate.chars().any(|ch| {
        ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    }) {
        return false;
    }
    let stem = candidate.split('.').next().unwrap_or(candidate);
    let upper = stem.to_ascii_uppercase();
    !matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub(crate) fn infer_fallback_file_name_from_url(source_url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(source_url)
        && let Some(segment) = parsed
            .path_segments()
            .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
    {
        let decoded = decode_percent_utf8(segment).unwrap_or_else(|| segment.to_owned());
        let candidate = decoded.trim();
        if is_safe_fallback_file_name(candidate) {
            return candidate.to_owned();
        }
    }
    "download.bin".to_owned()
}

pub(crate) fn humanize_download_fault(message: &str) -> String {
    if message.contains("status 404") {
        "服务器返回 404:该地址不存在或已过期。链接可能需要登录后从页面重新获取。".into()
    } else if message.contains("status 403") {
        "服务器返回 403:拒绝程序的下载请求。这类地址通常要求登录会话或来自特定地区；请尝试在下载设置的请求 Header 中加入 Cookie，或从浏览器另存。".into()
    } else if message.contains("status 401") {
        "服务器返回 401:需要登录。请在下载设置的请求 Header 中加入 Cookie 后重试。".into()
    } else if message.contains("status 4") || message.contains("status 5") {
        format!("服务器返回错误({message})。地址可能需要登录或已限流，请在浏览器中打开确认。")
    } else if message.to_lowercase().contains("timed out")
        || message.to_lowercase().contains("timeout")
    {
        "连接超时。检查网络与代理设置后重试。".into()
    } else if message.to_lowercase().contains("dns") {
        "域名解析失败。检查链接拼写与网络连接。".into()
    } else {
        message.to_owned()
    }
}
fn apply_new_download_window_resize_with_correlation(
    platform: &PlatformBridge,
    window: &mut Window,
    window_size: gpui_kit::Size<gpui_kit::Pixels>,
    correlation_id: uuid::Uuid,
) -> bool {
    if let Some(handle) = crate::ui::native_window_handle(window) {
        // One native resize owner after HWND creation. GPUI's window.resize
        // also schedules SetWindowPos, creating a competing size request.
        // Real WM_SIZE from PlatformHost refreshes GPUI's viewport instead.
        let width = (window_size.width.as_f32() * window.scale_factor()).round() as i32;
        let height = (window_size.height.as_f32() * window.scale_factor()).round() as i32;
        match platform.send_command_correlated(
            PlatformCommand::SetWindowBoundsCentered(SetWindowBoundsCenteredCommand {
                window_handle: handle,
                width,
                height,
            }),
            correlation_id,
        ) {
            Ok(command_id) => {
                info!(
                    event = "download.window_resize.accepted",
                    %correlation_id,
                    %command_id,
                    window_handle = handle,
                    requested_client_width = width,
                    requested_client_height = height,
                    "download window native resize accepted"
                );
                true
            }
            Err(error) => {
                warn!(
                    event = "download.window_resize.rejected",
                    %correlation_id,
                    window_handle = handle,
                    requested_client_width = width,
                    requested_client_height = height,
                    error = %error,
                    "download window native resize rejected"
                );
                false
            }
        }
    } else {
        window.resize(window_size);
        false
    }
}

impl NewDownloadView {
    pub(crate) fn fixed_confirmation_draft(&self, cx: &App) -> FixedConfirmationDraft {
        FixedConfirmationDraft {
            init: NewDownloadViewInit {
                application: self.application.clone(),
                default_directory: PathBuf::from(self.directory.read(cx).value().as_str()),
                default_connection_limit: self.default_connection_limit,
                default_adaptive_segment_policy: self.default_adaptive_segment_policy,
                categories: self.categories.clone(),
                initial_source: match (&self.external_request, &self.controlled_handoff) {
                    (Some(request), Some(context)) => {
                        Some(NewDownloadInitialSource::ControlledDownload {
                            request: request.clone(),
                            context: context.clone(),
                        })
                    }
                    (Some(request), None) => {
                        Some(NewDownloadInitialSource::Download(request.clone()))
                    }
                    (None, _) => None,
                },
            },
            theme: self.theme,
            url: self.url.read(cx).value().to_string(),
            directory: self.directory.read(cx).value().to_string(),
            file_name: self.file_name.read(cx).value().to_string(),
            save_directory_explicit: self.save_directory_explicit,
            selected_category_id: self.selected_category_id.clone(),
            scheduled_date: self.scheduled_date,
            scheduled_month: self.scheduled_month,
            hour: self.scheduled_hour.read(cx).selected_index(cx),
            minute: self.scheduled_minute.read(cx).selected_index(cx),
            committed_schedule: self.committed_schedule,
            route_override: self.route_override,
            confirmed_request: self.confirmed_request.clone(),
            submission_idempotency_key: self.submission_idempotency_key,
            probe: self.probe.clone(),
            directory_available_bytes: self.directory_available_bytes,
            hls: self.selected_hls_variant,
            video: self.selected_dash_video_track,
            audio: self.selected_dash_audio_track,
            remote_zip_entries: self.selected_remote_zip_entries.clone(),
            generation: self.probe_generation,
        }
    }

    pub(crate) fn resize_window_with_correlation(
        &self,
        window: &mut Window,
        window_size: gpui_kit::Size<gpui_kit::Pixels>,
        correlation_id: uuid::Uuid,
        cx: &Context<Self>,
    ) {
        let platform = self.application.read(cx).platform_bridge();
        let _ = apply_new_download_window_resize_with_correlation(
            &platform,
            window,
            window_size,
            correlation_id,
        );
    }

    fn confirmed_window_pending(&self, window: &Window) -> bool {
        self.handoff_staged
            || confirmed_window_pending(
                self.confirmed_target_height,
                self.confirmed_gate_expired,
                window.viewport_size().height,
            )
    }
}

use crate::ui::metrics::ICON_GLYPH_SMALL;

#[derive(Clone)]
pub(crate) enum NewDownloadInitialSource {
    Url {
        url: String,
        correlation_id: uuid::Uuid,
    },
    Download(DownloadRequest),
    ControlledDownload {
        request: DownloadRequest,
        context: ControlledBrowserDialogContext,
    },
    Blob(BrowserBlobDialogContext),
}

pub(crate) struct NewDownloadViewInit {
    pub(crate) application: Entity<DownloadApplication>,
    pub(crate) default_directory: PathBuf,
    pub(crate) default_connection_limit: u16,
    pub(crate) default_adaptive_segment_policy: nxtools_download::DownloadAdaptiveSegmentPolicy,
    pub(crate) categories: Vec<DownloadCategorySettings>,
    pub(crate) initial_source: Option<NewDownloadInitialSource>,
}

#[derive(Clone)]
pub(crate) struct BrowserBlobDialogContext {
    pub(crate) correlation_id: uuid::Uuid,
    pub(crate) handoff_id: uuid::Uuid,
    pub(crate) blob: BrowserBlob,
    pub(crate) save_directory: PathBuf,
}

#[derive(Clone)]
pub(crate) struct ControlledBrowserDialogContext {
    pub(crate) correlation_id: uuid::Uuid,
    pub(crate) handoff_id: uuid::Uuid,
    lifecycle: Rc<RefCell<ControlledBrowserDialogLifecycle>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlledBrowserDialogPhase {
    Active,
    Held,
    Aborted,
}

struct ControlledBrowserDialogLifecycle {
    phase: ControlledBrowserDialogPhase,
    owner: Option<AnyWindowHandle>,
}

impl ControlledBrowserDialogContext {
    pub(crate) fn new(correlation_id: uuid::Uuid, handoff_id: uuid::Uuid) -> Self {
        Self {
            correlation_id,
            handoff_id,
            lifecycle: Rc::new(RefCell::new(ControlledBrowserDialogLifecycle {
                phase: ControlledBrowserDialogPhase::Active,
                owner: None,
            })),
        }
    }

    fn bind_initial_owner(&self, window: AnyWindowHandle) {
        let mut lifecycle = self.lifecycle.borrow_mut();
        if lifecycle.phase == ControlledBrowserDialogPhase::Active && lifecycle.owner.is_none() {
            lifecycle.owner = Some(window);
        }
    }

    pub(crate) fn transfer_owner(&self, source: AnyWindowHandle, target: AnyWindowHandle) -> bool {
        let mut lifecycle = self.lifecycle.borrow_mut();
        if lifecycle.phase != ControlledBrowserDialogPhase::Active {
            return false;
        }
        if lifecycle.owner == Some(target) {
            return true;
        }
        if lifecycle.owner != Some(source) {
            return false;
        }
        lifecycle.owner = Some(target);
        true
    }

    pub(crate) fn is_active_owner(&self, window: AnyWindowHandle) -> bool {
        let lifecycle = self.lifecycle.borrow();
        lifecycle.phase == ControlledBrowserDialogPhase::Active && lifecycle.owner == Some(window)
    }

    pub(crate) fn claim_abort_for_window(&self, window: AnyWindowHandle) -> bool {
        let mut lifecycle = self.lifecycle.borrow_mut();
        if lifecycle.phase != ControlledBrowserDialogPhase::Active
            || lifecycle.owner != Some(window)
        {
            return false;
        }
        lifecycle.phase = ControlledBrowserDialogPhase::Aborted;
        lifecycle.owner = None;
        true
    }

    pub(crate) fn claim_abort(&self) -> bool {
        let mut lifecycle = self.lifecycle.borrow_mut();
        if lifecycle.phase != ControlledBrowserDialogPhase::Active {
            return false;
        }
        lifecycle.phase = ControlledBrowserDialogPhase::Aborted;
        lifecycle.owner = None;
        true
    }

    pub(crate) fn mark_held(&self, window: AnyWindowHandle) -> bool {
        let mut lifecycle = self.lifecycle.borrow_mut();
        if lifecycle.phase != ControlledBrowserDialogPhase::Active
            || lifecycle.owner != Some(window)
        {
            return false;
        }
        lifecycle.phase = ControlledBrowserDialogPhase::Held;
        lifecycle.owner = None;
        true
    }
}

/// Owned stage data only: input/select entities remain bound to their original window.
pub(crate) struct FixedConfirmationDraft {
    init: NewDownloadViewInit,
    theme: Theme,
    url: String,
    directory: String,
    file_name: String,
    save_directory_explicit: bool,
    selected_category_id: Option<String>,
    scheduled_date: NaiveDate,
    scheduled_month: NaiveDate,
    hour: Option<IndexPath>,
    minute: Option<IndexPath>,
    committed_schedule: Option<DelayedStartSelection>,
    route_override: nxtools_core::NetworkRouteOverride,
    confirmed_request: Option<DownloadRequest>,
    submission_idempotency_key: uuid::Uuid,
    probe: Option<DownloadProbe>,
    directory_available_bytes: Option<u64>,
    hls: Option<usize>,
    video: Option<usize>,
    audio: Option<usize>,
    remote_zip_entries: Option<Vec<String>>,
    generation: u64,
}

impl FixedConfirmationDraft {
    pub(crate) fn hydrate(
        self,
        window: &mut Window,
        cx: &mut Context<NewDownloadView>,
    ) -> NewDownloadView {
        let mut view = NewDownloadView::new(self.init, window, cx);
        view.hydrating_stage = true;
        view.theme = self.theme;
        view.url
            .update(cx, |input, cx| input.set_value(self.url, window, cx));
        view.directory
            .update(cx, |input, cx| input.set_value(self.directory, window, cx));
        view.file_name
            .update(cx, |input, cx| input.set_value(self.file_name, window, cx));
        view.save_directory_explicit = self.save_directory_explicit;
        view.selected_category_id = self.selected_category_id;
        view.scheduled_date = self.scheduled_date;
        view.scheduled_month = self.scheduled_month;
        view.scheduled_hour.update(cx, |select, cx| {
            select.set_selected_index(self.hour, window, cx)
        });
        view.scheduled_minute.update(cx, |select, cx| {
            select.set_selected_index(self.minute, window, cx)
        });
        view.committed_schedule = self.committed_schedule;
        view.route_override = self.route_override;
        view.confirmed_request = self.confirmed_request;
        view.submission_idempotency_key = self.submission_idempotency_key;
        view.probe = self.probe;
        view.directory_available_bytes = self.directory_available_bytes;
        view.selected_hls_variant = self.hls;
        view.selected_dash_video_track = self.video;
        view.selected_dash_audio_track = self.audio;
        view.selected_remote_zip_entries = self.remote_zip_entries;
        view.probe_generation = self.generation;
        cx.defer_in(window, |view, _, cx| {
            view.hydrating_stage = false;
            view.schedule_directory_space_probe(cx);
            cx.notify();
        });
        view
    }
}

pub(crate) fn category_matches_query(category: &DownloadCategorySettings, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    category.name.to_lowercase().contains(query)
        || category.save_directory.to_lowercase().contains(query)
        || category
            .extensions
            .iter()
            .any(|extension| extension.to_lowercase().contains(query))
}

pub(crate) fn category_choice_ids(
    categories: &[DownloadCategorySettings],
    query: &str,
) -> Vec<Option<String>> {
    let mut choices = Vec::with_capacity(categories.len() + usize::from(query.is_empty()));
    if query.is_empty() {
        choices.push(None);
    }
    choices.extend(
        categories
            .iter()
            .filter(|category| category_matches_query(category, query))
            .map(|category| Some(category.id.clone())),
    );
    choices
}

pub(crate) struct NewDownloadView {
    pub(crate) handoff_staged: bool,
    pub(crate) handoff_pending: bool,
    hydrating_stage: bool,
    pub(crate) theme: Theme,
    pub(crate) application: Entity<DownloadApplication>,
    pub(crate) url: Entity<InputState>,
    url_edit_generation: u64,
    _url_subscription: Subscription,
    pub(crate) directory: Entity<InputState>,
    pub(super) directory_picker: DownloadDirectoryDraft,
    pub(crate) save_directory_explicit: bool,
    pub(crate) file_name: Entity<InputState>,
    file_name_edit_generation: u64,
    pub(crate) categories: Vec<DownloadCategorySettings>,
    pub(crate) selected_category_id: Option<String>,
    pub(crate) category_popover_open: bool,
    pub(crate) category_search: Entity<InputState>,
    pub(crate) category_highlighted_index: usize,
    pub(crate) category_scroll: ScrollHandle,
    pub(crate) scheduled_date: NaiveDate,
    pub(crate) scheduled_month: NaiveDate,
    pub(crate) scheduled_hour: Entity<SelectState<Vec<String>>>,
    pub(crate) scheduled_minute: Entity<SelectState<Vec<String>>>,
    pub(crate) schedule_popover_open: bool,
    pub(crate) committed_schedule: Option<DelayedStartSelection>,
    pub(crate) route_override: nxtools_core::NetworkRouteOverride,
    pub(crate) default_connection_limit: u16,
    pub(crate) default_adaptive_segment_policy: nxtools_download::DownloadAdaptiveSegmentPolicy,
    pub(crate) external_request: Option<DownloadRequest>,
    pub(crate) external_blob: Option<BrowserBlobDialogContext>,
    pub(crate) controlled_handoff: Option<ControlledBrowserDialogContext>,
    pub(crate) confirmed_request: Option<DownloadRequest>,
    pub(crate) template_preview: Option<template::TemplatePreview>,
    pub(crate) submission_idempotency_key: uuid::Uuid,
    pub(crate) probe: Option<DownloadProbe>,
    pub(crate) directory_available_bytes: Option<u64>,
    directory_space_generation: u64,
    pub(crate) selected_hls_variant: Option<usize>,
    pub(crate) selected_dash_video_track: Option<usize>,
    pub(crate) selected_dash_audio_track: Option<usize>,
    pub(crate) selected_remote_zip_entries: Option<Vec<String>>,
    pub(crate) remote_zip_preview_window: Option<gpui_kit::AnyWindowHandle>,
    pub(crate) probing: bool,
    pub(crate) submitting: bool,
    pub(crate) probe_generation: u64,
    /// Height the confirmed form needs; `Some` while a native window may still
    /// be catching up (see `confirmed_window_pending`).
    pub(crate) confirmed_target_height: Option<gpui_kit::Pixels>,
    pub(crate) confirmed_gate_expired: bool,
    pub(crate) error: Option<String>,
    pub(crate) last_probe_failure: Option<String>,
    pub(crate) multi_link_clipboard_urls: Option<Vec<String>>,
    cached_engine: Option<DownloadEngine>,
    pub(crate) _directory_subscription: Subscription,
    _file_name_subscription: Subscription,
    pub(crate) _category_search_subscription: Subscription,
    pub(crate) _category_key_subscription: Subscription,
    default_enter_held: bool,
    _enter_activation_subscription: Subscription,
    pub(crate) _bounds_subscription: Subscription,
}

impl NewDownloadView {
    pub(crate) fn new(
        init: NewDownloadViewInit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let NewDownloadViewInit {
            application,
            default_directory,
            default_connection_limit,
            default_adaptive_segment_policy,
            categories,
            initial_source,
        } = init;
        let external_request = match initial_source.as_ref() {
            Some(
                NewDownloadInitialSource::Download(request)
                | NewDownloadInitialSource::ControlledDownload { request, .. },
            ) => Some(request.clone()),
            _ => None,
        };
        let controlled_handoff = match initial_source.as_ref() {
            Some(NewDownloadInitialSource::ControlledDownload { context, .. }) => {
                Some(context.clone())
            }
            _ => None,
        };
        let external_blob = match initial_source.as_ref() {
            Some(NewDownloadInitialSource::Blob(context)) => Some(context.clone()),
            _ => None,
        };
        let initial_url = match initial_source.as_ref() {
            Some(NewDownloadInitialSource::Url { url, .. }) => url.clone(),
            Some(
                NewDownloadInitialSource::Download(request)
                | NewDownloadInitialSource::ControlledDownload { request, .. },
            ) => request.source_url.clone(),
            Some(NewDownloadInitialSource::Blob(context)) => {
                format!("Blob · 已安全接收 · {} 字节", context.blob.size)
            }
            None => String::new(),
        };
        let initial_directory = external_request.as_ref().map_or_else(
            || {
                external_blob.as_ref().map_or_else(
                    || default_directory.to_string_lossy().into_owned(),
                    |context| context.save_directory.to_string_lossy().into_owned(),
                )
            },
            |request| request.save_directory.to_string_lossy().into_owned(),
        );
        let initial_file_name = external_request
            .as_ref()
            .and_then(|request| request.file_name.clone())
            .or_else(|| {
                external_blob
                    .as_ref()
                    .map(|context| context.blob.file_name.clone())
            })
            .unwrap_or_default();
        let selected_category_id = external_request
            .as_ref()
            .and_then(|request| request.category_id.clone());
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial_url)
                .placeholder("https://example.com/file.zip")
        });
        let directory = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial_directory)
                .placeholder("保存目录")
        });
        let file_name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial_file_name)
                .placeholder("可选；留空时使用服务器文件名")
        });
        let category_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索分类名称、目录或扩展名"));
        let url_subscription = cx.subscribe(&url, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && !this.hydrating_stage {
                this.url_edit_generation = this.url_edit_generation.wrapping_add(1);
                let cleared_multi_link = !this.url.read(cx).value().trim().is_empty()
                    && this.multi_link_clipboard_urls.take().is_some();
                let cleared_failure = this.last_probe_failure.take().is_some();
                let cleared_error = this.error.take().is_some();
                if cleared_failure || cleared_error || cleared_multi_link {
                    cx.notify();
                }
            }
        });
        let file_name_subscription = cx.subscribe(&file_name, |this, _, event: &InputEvent, _| {
            if matches!(event, InputEvent::Change) && !this.hydrating_stage {
                this.file_name_edit_generation = this.file_name_edit_generation.wrapping_add(1);
            }
        });
        let directory_subscription = cx.subscribe(&directory, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && !this.hydrating_stage {
                this.save_directory_explicit = true;
                this.directory_picker.edited();
                this.schedule_directory_space_probe(cx);
                let application = this.application.downgrade();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.cleanup_directory_picker(cx)
                    });
                });
                cx.notify();
            }
        });
        let category_search_subscription =
            cx.subscribe(&category_search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.category_highlighted_index = 0;
                    this.category_scroll.scroll_to_item(0);
                    cx.notify();
                }
            });
        let category_key_listener =
            cx.listener(|this, event: &gpui_kit::KeystrokeEvent, window, cx| {
                if !this.category_popover_open || event.keystroke.modifiers.modified() {
                    return;
                }
                let choices = this.category_choice_ids(cx);
                let key = event.keystroke.key.as_str();
                let handled = if key.eq_ignore_ascii_case("down") {
                    if !choices.is_empty() {
                        this.category_highlighted_index = (this.category_highlighted_index + 1)
                            .min(choices.len().saturating_sub(1));
                        this.category_scroll
                            .scroll_to_item(this.category_highlighted_index);
                    }
                    true
                } else if key.eq_ignore_ascii_case("up") {
                    this.category_highlighted_index =
                        this.category_highlighted_index.saturating_sub(1);
                    this.category_scroll
                        .scroll_to_item(this.category_highlighted_index);
                    true
                } else if key.eq_ignore_ascii_case("enter") {
                    // This interceptor restores outer input focus before raw
                    // key dispatch; the same Enter is already owned here.
                    this.default_enter_held = true;
                    if let Some(choice) = choices.get(this.category_highlighted_index).cloned() {
                        this.select_category_choice(choice, cx);
                        this.file_name.focus_handle(cx).focus(window, cx);
                    }
                    true
                } else if key.eq_ignore_ascii_case("escape") {
                    this.category_popover_open = false;
                    this.file_name.focus_handle(cx).focus(window, cx);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            });
        let category_key_subscription = cx.intercept_keystrokes(category_key_listener);
        // A release may be lost while the window is inactive. Never retain an
        // outer default-Enter gesture across activation changes.
        let enter_activation_subscription =
            cx.observe_window_activation(window, |this, _, _| this.default_enter_held = false);
        // A native `WM_SIZE` updates GPUI's viewport without dirtying any view;
        // re-render so a withheld confirmed form appears the moment the
        // window reaches its target height. Only local view state is touched.
        let bounds_subscription = cx.observe_window_bounds(window, |this, _window, cx| {
            if this.confirmed_target_height.is_some() && !this.confirmed_gate_expired {
                cx.notify();
            }
        });
        let default_scheduled_at = Local::now() + ChronoDuration::minutes(10);
        let scheduled_date = default_scheduled_at.date_naive();
        let scheduled_month = calendar_month_start(scheduled_date);
        let scheduled_hour = cx.new(|cx| {
            SelectState::new(
                (0..24).map(|hour| format!("{hour:02}")).collect(),
                Some(IndexPath::default().row(default_scheduled_at.hour() as usize)),
                window,
                cx,
            )
        });
        let scheduled_minute = cx.new(|cx| {
            SelectState::new(
                (0..60).map(|minute| format!("{minute:02}")).collect(),
                Some(IndexPath::default().row(default_scheduled_at.minute() as usize)),
                window,
                cx,
            )
        });
        if let Some(context) = controlled_handoff.as_ref() {
            let closing_window = window.window_handle();
            context.bind_initial_owner(closing_window);
            let closing_context = context.clone();
            let closing_application = application.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                if closing_context.claim_abort_for_window(closing_window) {
                    let context = closing_context.clone();
                    let application = closing_application.clone();
                    cx.defer(move |cx| {
                        let _ = application.update(cx, |application, cx| {
                            application.abort_controlled_browser_handoff(
                                &context,
                                "window_closed",
                                cx,
                            );
                        });
                    });
                }
                true
            });
        }
        let mut view = Self {
            handoff_staged: false,
            template_preview: None,
            handoff_pending: false,
            hydrating_stage: false,
            theme: Theme::zed_dark(),
            application,
            url,
            url_edit_generation: 0,
            _url_subscription: url_subscription,
            directory,
            directory_picker: DownloadDirectoryDraft::default(),
            save_directory_explicit: external_request
                .as_ref()
                .is_some_and(|request| request.save_directory_explicit),
            file_name,
            file_name_edit_generation: 0,
            categories,
            selected_category_id,
            category_popover_open: false,
            category_search,
            category_highlighted_index: 0,
            category_scroll: ScrollHandle::new(),
            scheduled_date,
            scheduled_month,
            scheduled_hour,
            scheduled_minute,
            schedule_popover_open: false,
            committed_schedule: None,
            route_override: external_request
                .as_ref()
                .map_or(nxtools_core::NetworkRouteOverride::FollowGlobal, |req| {
                    req.route_override
                }),
            default_connection_limit,
            default_adaptive_segment_policy,
            external_request,
            controlled_handoff,
            external_blob: external_blob.clone(),
            confirmed_request: None,
            submission_idempotency_key: uuid::Uuid::new_v4(),
            probe: external_blob.as_ref().map(|context| DownloadProbe {
                resolution: None,
                server_observation: None,
                final_url: "browser-blob://staged".into(),
                file_name: Some(context.blob.file_name.clone()),
                total_bytes: Some(context.blob.size),
                supports_ranges: false,
                content_type: context.blob.media_type.clone(),
                validator: nxtools_download::ResourceValidator::default(),
                media: None,
            }),
            directory_available_bytes: None,
            directory_space_generation: 0,
            selected_hls_variant: None,
            selected_dash_video_track: None,
            selected_dash_audio_track: None,
            selected_remote_zip_entries: None,
            remote_zip_preview_window: None,
            probing: false,
            submitting: false,
            probe_generation: 0,
            confirmed_target_height: None,
            confirmed_gate_expired: false,
            error: None,
            last_probe_failure: None,
            multi_link_clipboard_urls: None,
            cached_engine: None,
            _directory_subscription: directory_subscription,
            _file_name_subscription: file_name_subscription,
            _category_search_subscription: category_search_subscription,
            _category_key_subscription: category_key_subscription,
            default_enter_held: false,
            _enter_activation_subscription: enter_activation_subscription,
            _bounds_subscription: bounds_subscription,
        };
        view.schedule_directory_space_probe(cx);
        let weak_view = cx.entity().downgrade();
        let engine_app = view.application.clone();
        cx.defer(move |cx| {
            let engine = engine_app.read(cx).engine.clone();
            let _ = weak_view.update(cx, |view, cx| {
                view.cached_engine = Some(engine);
                cx.notify();
            });
        });
        view
    }

    pub(super) fn clipboard_prefill_eligible(&self, cx: &App) -> bool {
        self.url_edit_generation == 0
            && self.url.read(cx).value().is_empty()
            && self.external_request.is_none()
            && self.external_blob.is_none()
            && self.probe.is_none()
            && self.probe_generation == 0
            && !self.probing
            && !self.submitting
            && !self.handoff_pending
            && !self.handoff_staged
    }

    pub(super) fn prefill_clipboard_url(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.clipboard_prefill_eligible(cx) {
            return false;
        }
        self.multi_link_clipboard_urls = None;
        self.url
            .update(cx, |input, cx| input.set_value(url, window, cx));
        cx.notify();
        true
    }

    pub(crate) fn apply_pasted_clipboard_text(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if trimmed.len() > clipboard_prefill::MAX_DOWNLOAD_INTAKE_BYTES {
            self.notify_validation_failure("链接文本超过 2 MiB，请拆分后再导入。".into(), cx);
            return;
        }
        let mut multi = clipboard_prefill::extract_download_urls(trimmed);
        if multi.len() >= 2 {
            self.offer_multi_link_clipboard(multi, window, cx);
            return;
        }
        let single = multi.pop().unwrap_or_else(|| trimmed.to_owned());
        self.multi_link_clipboard_urls = None;
        self.url
            .update(cx, |input, cx| input.replace_all(single, window, cx));
        cx.notify();
    }

    pub(crate) fn offer_multi_link_clipboard(
        &mut self,
        urls: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if urls.len() < 2 || self.controlled_handoff.is_some() || self.external_blob.is_some() {
            return;
        }
        self.multi_link_clipboard_urls = Some(urls);
        if self.probe.is_none() && self.error.is_none() {
            let target = new_download_error_window_size(false);
            if window.viewport_size().height < target.height {
                self.resize_window_with_correlation(window, target, uuid::Uuid::new_v4(), cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn switch_to_batch_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.controlled_handoff.is_some() || self.external_blob.is_some() || self.submitting {
            return;
        }
        let Some(urls) = self.multi_link_clipboard_urls.clone() else {
            return;
        };
        let application = self.application.clone();
        let source_window = window.window_handle();
        cx.defer(move |cx| {
            if cx.windows().contains(&source_window)
                && application.update(cx, |app, cx| app.open_batch_import_window(urls, cx))
            {
                let _ = source_window.update(cx, |_, window, _| window.remove_window());
            }
        });
    }

    pub(super) fn request_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting || self.handoff_pending || self.handoff_staged {
            return;
        }
        let Some((command_id, revision)) = self.directory_picker.begin() else {
            return;
        };
        let request = DownloadDirectoryPickerRequest {
            command_id,
            revision,
            window: window.window_handle(),
            owner: DownloadDirectoryOwner::NewTask(cx.entity().downgrade()),
            current_directory: self.directory.read(cx).value().to_string(),
        };
        let application = self.application.clone();
        cx.defer(move |cx| {
            application.update(cx, |application, cx| {
                application.request_directory(request, cx)
            })
        });
    }

    pub(crate) fn transfer_controlled_handoff_owner(
        &self,
        source: AnyWindowHandle,
        target: AnyWindowHandle,
    ) -> bool {
        self.controlled_handoff
            .as_ref()
            .is_none_or(|context| context.transfer_owner(source, target))
    }

    fn abort_controlled_handoff(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        let Some(context) = self.controlled_handoff.clone() else {
            return;
        };
        if !context.claim_abort() {
            return;
        }
        let application = self.application.downgrade();
        cx.defer(move |cx| {
            let _ = application.update(cx, |application, cx| {
                application.abort_controlled_browser_handoff(&context, reason, cx);
            });
        });
    }

    fn cancel_download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .controlled_handoff
            .as_ref()
            .is_some_and(|context| context.is_active_owner(window.window_handle()))
        {
            self.abort_controlled_handoff("user_cancelled", cx);
        }
        window.remove_window();
    }

    fn default_enter_key_down(
        &mut self,
        event: &gpui_kit::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.keystroke.key.eq_ignore_ascii_case("enter") {
            return;
        }
        if event.is_held || std::mem::replace(&mut self.default_enter_held, true) {
            return;
        }
        // Focused actions get first refusal in GPUI's action dispatch. This
        // fallback is only for the original outer single-line fields, never
        // a Button, Select, child-layer input or an IME confirmation.
        if event.keystroke.modifiers.modified()
            || event.prefer_character_input
            || self.category_popover_open
            || self.schedule_popover_open
            || self.submitting
            || self.probing
            || self.template_preview.is_some()
            || self.handoff_pending
            || (self.confirmed_window_pending(window) && !self.handoff_staged)
        {
            return;
        }
        let input = [&self.url, &self.directory, &self.file_name]
            .into_iter()
            .find(|input| input.focus_handle(cx).is_focused(window))
            .cloned();
        let Some(input) = input else {
            return;
        };
        if input.update(cx, |input, cx| {
            input.marked_text_range(window, cx).is_some()
        }) {
            return;
        }
        cx.stop_propagation();
        if !self.handoff_staged && self.probe.is_some() && self.confirmed_request.is_some() {
            self.submit(DownloadSubmitMode::StartNow, window, cx);
        } else {
            self.begin_probe(window, cx);
        }
    }

    pub(crate) fn category_choice_ids(&self, cx: &App) -> Vec<Option<String>> {
        let query = self.category_search.read(cx).value().trim().to_lowercase();
        category_choice_ids(&self.categories, &query)
    }

    pub(crate) fn select_category_choice(
        &mut self,
        choice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.selected_category_id = choice;
        self.category_popover_open = false;
        self.error = None;
        self.schedule_directory_space_probe(cx);
    }

    pub(crate) fn effective_space_directory(&self, cx: &App) -> PathBuf {
        if !self.save_directory_explicit
            && let Some(selected_id) = self.selected_category_id.as_deref()
            && let Some(category) = self
                .categories
                .iter()
                .find(|category| category.id.eq_ignore_ascii_case(selected_id))
            && !category.save_directory.trim().is_empty()
        {
            return PathBuf::from(category.save_directory.trim());
        }
        PathBuf::from(self.directory.read(cx).value().trim())
    }

    pub(crate) fn schedule_directory_space_probe(&mut self, cx: &mut Context<Self>) {
        let target = self.effective_space_directory(cx);
        self.directory_space_generation = self.directory_space_generation.wrapping_add(1).max(1);
        let generation = self.directory_space_generation;
        if target.as_os_str().is_empty() {
            self.directory_available_bytes = None;
            return;
        }
        let background = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let available = background
                .spawn(async move { nxtools_download::available_storage_bytes(&target) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.directory_space_generation == generation {
                    this.directory_available_bytes = available;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn request(&self, cx: &App) -> Result<DownloadRequest, String> {
        self.request_for_source(self.url.read(cx).value().trim().to_owned(), cx)
    }

    fn request_for_source(&self, url: String, cx: &App) -> Result<DownloadRequest, String> {
        let directory = self.directory.read(cx).value().trim().to_owned();
        let file_name = self.file_name.read(cx).value().trim().to_owned();
        if url.is_empty() || directory.is_empty() {
            return Err("下载地址和保存目录不能为空".into());
        }
        let url = if clipboard_prefill::is_legacy_download_scheme(&url) {
            clipboard_prefill::decode_legacy_download_scheme(&url)
                .ok_or_else(|| "私有下载链接格式无效或包含不受支持的协议".to_owned())?
        } else {
            url
        };
        let scheduled_at_unix_ms =
            resolve_scheduled_start(self.committed_schedule, Local::now().timestamp_millis())?;
        let mut request = self.external_request.clone().unwrap_or(DownloadRequest {
            source_url: String::new(),
            save_directory: PathBuf::new(),
            save_directory_explicit: false,
            file_name: None,
            headers: Vec::new(),
            cookie: None,
            referrer: None,
            source_page: None,
            certificate_policy: Default::default(),
            route_override: Default::default(),
            connection_limit: Some(self.default_connection_limit),
            speed_limit_bytes_per_second: None,
            expected_total_bytes: None,
            scheduled_at_unix_ms: None,
            adaptive_segment_policy: Some(self.default_adaptive_segment_policy),
            media: None,
            category_id: None,
            category_name: None,
            duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
        });
        request.source_url = url;
        request.save_directory = PathBuf::from(directory);
        request.save_directory_explicit = self.save_directory_explicit;
        request.file_name = (!file_name.is_empty()).then_some(file_name);
        request.category_id = self.selected_category_id.clone();
        request.category_name = None;
        request.connection_limit = Some(self.default_connection_limit);
        request.adaptive_segment_policy = Some(self.default_adaptive_segment_policy);
        request.scheduled_at_unix_ms = scheduled_at_unix_ms;
        request.route_override = self.route_override;
        request.validate().map_err(|error| error.to_string())?;
        Ok(request)
    }

    pub(crate) fn set_route_override(
        &mut self,
        route_override: nxtools_core::NetworkRouteOverride,
        cx: &mut Context<Self>,
    ) {
        if self.route_override == route_override {
            return;
        }
        self.route_override = route_override;
        if let Some(confirmed) = self.confirmed_request.as_mut() {
            confirmed.route_override = route_override;
        }
        if self.probe.is_none() {
            self.handoff_staged = false;
        }
        info!(
            event = "download.new_dialog.route_changed",
            route_override = ?route_override,
            confirmed = self.probe.is_some(),
            "new download route override updated"
        );
        cx.notify();
    }

    pub(crate) fn reset_schedule_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default = Local::now() + ChronoDuration::minutes(10);
        let selection = self.committed_schedule.unwrap_or(DelayedStartSelection {
            date: default.date_naive(),
            hour: default.hour(),
            minute: default.minute(),
        });
        self.scheduled_date = selection.date;
        self.scheduled_month = calendar_month_start(selection.date);
        self.scheduled_hour.update(cx, |hour, cx| {
            hour.set_selected_index(
                Some(IndexPath::default().row(selection.hour as usize)),
                window,
                cx,
            );
        });
        self.scheduled_minute.update(cx, |minute, cx| {
            minute.set_selected_index(
                Some(IndexPath::default().row(selection.minute as usize)),
                window,
                cx,
            );
        });
    }

    /// Focuses the URL input one frame after the dialog opens; focusing in the
    /// constructor races the native window's first show, like every GPUI popup.
    pub(crate) fn focus_url_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.url.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn schedule_fixed_confirmation(
        &mut self,
        window: &Window,
        correlation_id: uuid::Uuid,
        cx: &mut Context<Self>,
    ) {
        self.handoff_pending = true;
        self.error = None;
        let source = window.window_handle();
        let generation = self.probe_generation;
        let view = cx.entity().downgrade();
        let application = self.application.downgrade();
        cx.defer(move |cx| {
            let _ = application.update(cx, |application, cx| {
                application.create_fixed_confirmation(source, view, generation, correlation_id, cx);
            });
        });
        cx.notify();
    }

    pub(crate) fn begin_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(context) = self.controlled_handoff.as_ref()
            && !context.is_active_owner(window.window_handle())
        {
            self.notify_validation_failure("浏览器接管已结束，请从浏览器重新发起此下载".into(), cx);
            return;
        }
        if self.controlled_handoff.is_some() && self.url.read(cx).value().contains(['{', '}']) {
            self.abort_controlled_handoff("unsupported_template", cx);
            self.notify_validation_failure(
                "浏览器接管的单个下载不支持 URL 模板，请使用普通新建下载。".into(),
                cx,
            );
            return;
        }
        if self.try_template_preview(window, cx) {
            return;
        }
        self.begin_probe_with_mode(
            nxtools_download::DownloadResolutionMode::Resolve,
            window,
            cx,
        );
    }
    fn begin_probe_with_mode(
        &mut self,
        resolution_mode: nxtools_download::DownloadResolutionMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.external_blob.is_some() {
            return;
        }
        if self.handoff_staged
            && self.probe.is_some()
            && self.confirmed_request.as_ref().is_some_and(|request| {
                request.source_url == self.url.read(cx).value().trim()
                    && request.route_override == self.route_override
            })
        {
            if !self.handoff_pending {
                self.schedule_fixed_confirmation(window, uuid::Uuid::new_v4(), cx);
            }
            return;
        }
        self.handoff_staged = false;
        self.handoff_pending = false;
        let correlation_id = uuid::Uuid::new_v4();
        // Validation failures also retire any old probe/handoff and layout.
        self.probe_generation = self.probe_generation.wrapping_add(1).max(1);
        self.close_remote_zip_preview_window(cx);
        let owner = self.application.downgrade();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |owner, cx| owner.cleanup_new_download_handoff(cx));
        });
        self.confirmed_target_height = None;
        self.confirmed_gate_expired = false;
        self.probing = false;
        let leave_noncompact_stage = self.probe.is_some() || self.error.is_some();
        let request = match self.request(cx) {
            Ok(request) => request,
            Err(error) => {
                self.abort_controlled_handoff("probe_validation_failed", cx);
                self.notify_validation_failure(humanize_download_fault(&error), cx);
                self.confirmed_request = None;
                self.probe = None;
                self.selected_remote_zip_entries = None;
                return;
            }
        };
        // The generation was retired before validation, including error paths.
        let generation = self.probe_generation;
        let file_name_edit_generation = self.file_name_edit_generation;
        self.probing = true;
        self.error = None;
        self.last_probe_failure = None;
        self.confirmed_request = None;
        self.selected_remote_zip_entries = None;
        self.probe = None;
        self.confirmed_target_height = None;
        self.confirmed_gate_expired = false;
        if leave_noncompact_stage {
            self.resize_window_with_correlation(
                window,
                new_download_window_size(false),
                correlation_id,
                cx,
            );
        }
        let engine = self.application.read(cx).engine.clone();
        let background = cx.background_executor().clone();
        let source_window = window.window_handle();
        let application = self.application.downgrade();
        let platform_for_resize = self.application.read(cx).platform_bridge();
        cx.spawn(async move |this, cx| {
            let request_for_probe = request.clone();
            let outcome = background
                .spawn(async move {
                    engine
                        .handle_command(DownloadCommandEnvelope {
                            protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
                            request_id: correlation_id,
                            origin: RequestOrigin::Ui,
                            command: DownloadCommand::ProbeResolved {
                                request: request_for_probe,
                                resolution: nxtools_download::DownloadResolutionOptions {
                                    operation_id: correlation_id,
                                    mode: resolution_mode,
                                },
                            },
                        })
                        .outcome
                })
                .await;
            let applied = this.update(cx, |this, cx| {
                if this.probe_generation != generation {
                    return None;
                }
                this.probing = false;
                let mut resolved_file_name = None;
                let confirmed = match outcome {
                    DownloadCommandOutcome::Probe(probe) => {
                        let mut confirmed = request;
                        let probe_file_name = resolved_probe_file_name(&probe);
                        let current_name = this.file_name.read(cx).value().trim().to_owned();
                        let current_name = (!current_name.is_empty()).then_some(current_name);
                        if this.file_name_edit_generation != file_name_edit_generation
                            || current_name != confirmed.file_name
                        {
                            // A newer draft must survive an older probe completion.
                            confirmed.file_name = current_name;
                            info!(event="download.filename.selected", %correlation_id, generation, source="current_user_edit");
                        } else if matches!(
                            confirmed.media,
                            Some(nxtools_download::DownloadRequestMedia::PairedTracks(_))
                        ) {
                            if confirmed.file_name.is_none() {
                                confirmed.file_name = probe_file_name.clone();
                                resolved_file_name = probe_file_name;
                            }
                        } else if confirmed.file_name.is_none()
                            || should_replace_media_manifest_name(
                                confirmed.file_name.as_deref(),
                                &probe,
                            )
                            || should_replace_suggested_file_name(&confirmed, &probe)
                        {
                            confirmed.file_name = probe_file_name.clone();
                            resolved_file_name = probe_file_name;
                            info!(event="download.filename.selected", %correlation_id, generation, source="probe_suggestion");
                        }
                        this.selected_hls_variant =
                            probe.media.as_ref().and_then(|media| match media {
                                nxtools_download::DownloadMediaProbe::Hls(hls)
                                    if hls.is_master && !hls.variants.is_empty() =>
                                {
                                    Some(0)
                                }
                                _ => None,
                            });
                        if let Some(nxtools_download::DownloadMediaProbe::Dash(dash)) =
                            probe.media.as_ref()
                        {
                            this.selected_dash_video_track =
                                (!dash.video_tracks.is_empty()).then_some(0);
                            this.selected_dash_audio_track =
                                (!dash.audio_tracks.is_empty()).then_some(0);
                        } else {
                            this.selected_dash_video_track = None;
                            this.selected_dash_audio_track = None;
                        }
                        this.confirmed_request = Some(confirmed);
                        this.probe = Some(probe);
                        this.error = None;
                        true
                    }
                    DownloadCommandOutcome::Rejected { fault } => {
                        this.finish_probe_failure(humanize_download_fault(&fault.message), cx);
                        false
                    }
                    _ => {
                        warn!(
                            event = "download.probe.presentation_failed",
                            %correlation_id,
                            reason = "unexpected_outcome",
                            "download probe returned an unexpected outcome"
                        );
                        this.finish_probe_failure("下载引擎返回了无效的探测结果".into(), cx);
                        false
                    }
                };
                let window_size = this
                    .probe
                    .as_ref()
                    .map(new_download_window_size_for_probe)
                    .unwrap_or_else(|| new_download_window_size(false));
                // Retain successful probe data on the compact owner until a NEW fixed window is ready.
                this.handoff_staged = confirmed;
                this.handoff_pending = confirmed;
                this.confirmed_target_height = None;
                this.confirmed_gate_expired = false;
                Some((
                    this.file_name.clone(),
                    resolved_file_name,
                    confirmed,
                    window_size,
                ))
            });
            if let Ok(Some((file_name, resolved_file_name, confirmed, window_size))) = applied {
                let weak_view = this.clone();
                let _ = source_window.update(cx, move |_, window, cx| {
                    if let Some(resolved_file_name) = resolved_file_name {
                        file_name.update(cx, |input, cx| {
                            input.set_value(resolved_file_name, window, cx);
                        });
                    }
                    if confirmed {
                        cx.defer(move |cx| {
                            let _ = application.update(cx, |application, cx| {
                                application.create_fixed_confirmation(
                                    source_window,
                                    weak_view,
                                    generation,
                                    correlation_id,
                                    cx,
                                );
                            });
                        });
                    } else {
                        apply_new_download_window_resize_with_correlation(
                            &platform_for_resize,
                            window,
                            window_size,
                            correlation_id,
                        );
                    }
                });
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        cx.notify();
    }

    fn notify_validation_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = None;
        let application = self.application.clone();
        let correlation_id = uuid::Uuid::new_v4();
        info!(event="download.validation.failed",%correlation_id,reason="invalid_draft","download input rejected before effect");
        cx.defer(move |cx| {
            let center = application.read(cx).notifications.clone();
            center.update(cx, |center, cx| {
                center.show_error(
                    format!("download-validation-{correlation_id}"),
                    "检查下载信息",
                    message,
                    cx,
                )
            });
        });
        cx.notify();
    }

    pub(super) fn finish_probe_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.abort_controlled_handoff("probe_failed", cx);
        self.probing = false;
        self.error = None;
        self.last_probe_failure = Some(message.clone());
        let application = self.application.clone();
        cx.defer(move |cx| {
            let center = application.read(cx).notifications.clone();
            center.update(cx, |center, cx| {
                center.show_error(
                    format!("download-probe-{}", uuid::Uuid::new_v4()),
                    "链接探测失败",
                    message,
                    cx,
                )
            });
        });
        cx.notify();
    }

    pub(super) fn finish_submission_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.submitting = false;
        self.error = None;
        let application = self.application.clone();
        cx.defer(move |cx| {
            let center = application.read(cx).notifications.clone();
            let notice = crate::notifications::AppNotification::new(
                format!("download-submit-{}", uuid::Uuid::new_v4()),
                crate::notifications::NotificationLevel::Error,
                "未能提交下载",
                message,
            );
            center.update(cx, |center, cx| center.push(notice, cx));
        });
        cx.notify();
    }

    pub(crate) fn submit(
        &mut self,
        mode: DownloadSubmitMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A staged compact owner has not shown the confirmation/footer yet.
        // Native placement failure retains the draft but never enables submission.
        if self.submitting || self.confirmed_window_pending(window) {
            return;
        }
        if let Some(blob) = self.external_blob.clone() {
            let directory = self.directory.read(cx).value().trim().to_owned();
            let file_name = self.file_name.read(cx).value().trim().to_owned();
            if directory.is_empty() || file_name.is_empty() {
                self.notify_validation_failure("保存目录和文件名不能为空".into(), cx);
                return;
            }
            self.submitting = true;
            self.error = None;
            cx.notify();
            let application = self.application.clone();
            let category_id = self.selected_category_id.clone();
            let save_directory_explicit = self.save_directory_explicit;
            let source_window = window.window_handle();
            let source_native_handle = native_window_handle(window).unwrap_or_default();
            let view = cx.entity().downgrade();
            cx.defer(move |cx| {
                match application.update(cx, |application, cx| {
                    application.import_browser_blob(
                        blob,
                        PathBuf::from(directory),
                        file_name,
                        category_id,
                        save_directory_explicit,
                        cx,
                    )
                }) {
                    Ok(task_id) => {
                        application.update(cx, |application, _cx| {
                            application.stash_task_window_anchor(task_id, source_native_handle);
                        });
                        let application = application.clone();
                        cx.defer(move |cx| {
                            application.update(cx, |application, cx| {
                                application.request_task_window(task_id, cx);
                            });
                            let _ = source_window.update(cx, |_, window, _| window.remove_window());
                        });
                    }
                    Err(message) => {
                        let _ = view.update(cx, |view, cx| {
                            view.finish_submission_failure(humanize_download_fault(&message), cx)
                        });
                    }
                }
            });
            return;
        }
        let current = match self.request(cx) {
            Ok(request) => request,
            Err(error) => {
                self.notify_validation_failure(humanize_download_fault(&error), cx);
                return;
            }
        };
        let Some(confirmed) = self.confirmed_request.clone() else {
            self.notify_validation_failure("请先探测链接并确认文件信息".into(), cx);
            return;
        };
        let media = match selected_download_request_media(
            self.probe.as_ref(),
            self.selected_hls_variant,
            self.selected_dash_video_track,
            self.selected_dash_audio_track,
        ) {
            Ok(media) => media,
            Err(error) => {
                self.notify_validation_failure(humanize_download_fault(&error), cx);
                return;
            }
        };
        let Some(mut request) = merge_confirmed_download_request(confirmed, current) else {
            self.confirmed_request = None;
            self.probe = None;
            self.selected_remote_zip_entries = None;
            self.probe_generation = self.probe_generation.wrapping_add(1).max(1);
            self.close_remote_zip_preview_window(cx);
            self.confirmed_target_height = None;
            self.confirmed_gate_expired = false;
            self.abort_controlled_handoff("confirmed_url_changed", cx);
            self.notify_validation_failure("下载地址已变更，请重新探测".into(), cx);
            return;
        };
        request.media = if media.is_some() {
            media
        } else if matches!(
            request.media,
            Some(nxtools_download::DownloadRequestMedia::PairedTracks(_))
        ) {
            request.media
        } else {
            self.selected_remote_zip_entries
                .clone()
                .filter(|entries| !entries.is_empty())
                .map(|entry_paths| {
                    nxtools_download::DownloadRequestMedia::RemoteZip(
                        nxtools_download::RemoteZipDownloadRequest { entry_paths },
                    )
                })
        };
        if let Err(error) = request.validate() {
            self.notify_validation_failure(error.to_string(), cx);
            return;
        }
        if request.save_directory.exists() && !request.save_directory.is_dir() {
            self.notify_validation_failure("保存位置不是文件夹，请重新选择".into(), cx);
            return;
        }
        let resolution = self
            .probe
            .as_ref()
            .and_then(|probe| probe.resolution.as_ref())
            .map(|resolution| nxtools_download::DownloadResolutionOptions {
                operation_id: resolution.provenance.operation_id,
                mode: nxtools_download::DownloadResolutionMode::Receipt(resolution.receipt),
            });
        self.dispatch_validated_submission(request, mode, resolution, false, window, cx);
    }

    pub(crate) fn close_remote_zip_preview_window(&mut self, cx: &mut Context<Self>) {
        if let Some(preview_window) = self.remote_zip_preview_window.take() {
            cx.defer(move |cx| {
                let _ = preview_window.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    pub(crate) fn submit_skipping_probe(
        &mut self,
        mode: DownloadSubmitMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.submitting
            || self.probing
            || self.confirmed_window_pending(window)
            || self.external_blob.is_some()
        {
            return;
        }
        let mut request = match self.request(cx) {
            Ok(request) => request,
            Err(error) => {
                self.notify_validation_failure(humanize_download_fault(&error), cx);
                return;
            }
        };
        if request.file_name.is_none() {
            request.file_name = Some(infer_fallback_file_name_from_url(&request.source_url));
        }
        if let Err(error) = request.validate() {
            self.notify_validation_failure(error.to_string(), cx);
            return;
        }
        if request.save_directory.exists() && !request.save_directory.is_dir() {
            self.notify_validation_failure("保存位置不是文件夹，请重新选择".into(), cx);
            return;
        }
        self.abort_controlled_handoff("skip_probe_direct_submit", cx);
        self.controlled_handoff = None;
        self.close_remote_zip_preview_window(cx);
        let bypass_resolution = Some(nxtools_download::DownloadResolutionOptions {
            operation_id: uuid::Uuid::new_v4(),
            mode: nxtools_download::DownloadResolutionMode::Bypass,
        });
        info!(
            ?mode,
            "submitting download directly after skipping failed probe"
        );
        self.dispatch_validated_submission(request, mode, bypass_resolution, true, window, cx);
    }

    fn dispatch_validated_submission(
        &mut self,
        request: DownloadRequest,
        mode: DownloadSubmitMode,
        resolution: Option<nxtools_download::DownloadResolutionOptions>,
        skip_probe: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submitting = true;
        self.error = None;
        cx.notify();
        let application = self.application.clone();
        let idempotency_key = self.submission_idempotency_key;
        let source_window = window.window_handle();
        let source_native_handle = native_window_handle(window).unwrap_or_default();
        let view = cx.entity().downgrade();
        if let Some(context) = self.controlled_handoff.clone() {
            // The noop resolver has no receipt; admission still resolves through the engine.
            let resolution = resolution.unwrap_or(nxtools_download::DownloadResolutionOptions {
                operation_id: context.handoff_id,
                mode: nxtools_download::DownloadResolutionMode::Resolve,
            });
            if !context.is_active_owner(source_window) {
                self.submitting = false;
                self.finish_submission_failure("浏览器接管已结束，不能再确认此下载".into(), cx);
                return;
            }
            info!(
                ?mode,
                handoff_id = %context.handoff_id,
                "scheduling controlled browser handoff acceptance"
            );
            let delayed = request.scheduled_at_unix_ms.is_some();
            cx.defer(move |cx| {
                if !context.is_active_owner(source_window) {
                    let _ = view.update(cx, |view, cx| {
                        view.finish_submission_failure(
                            "浏览器接管已结束，不能再确认此下载".into(),
                            cx,
                        );
                    });
                    return;
                }
                let result = application.update(cx, |application, cx| {
                    application
                        .accept_controlled_browser_handoff(&context, request, mode, resolution, cx)
                });
                match result {
                    Ok(task_id) if context.mark_held(source_window) => {
                        application.update(cx, |application, cx| {
                            application.accept_controlled_progress_intent(
                                &context,
                                task_id,
                                mode,
                                delayed,
                                (source_window, source_native_handle),
                                cx,
                            );
                        });
                    }
                    Ok(_) => {
                        application.update(cx, |application, cx| {
                            application.abort_controlled_browser_handoff(
                                &context,
                                "desktop_owner_retired_after_accept",
                                cx,
                            );
                        });
                    }
                    Err(message) => {
                        let _ = view.update(cx, |view, cx| {
                            view.abort_controlled_handoff("accept_failed", cx);
                            view.finish_submission_failure(humanize_download_fault(&message), cx)
                        });
                    }
                }
            });
            return;
        }

        info!(?mode, "scheduling download task submission");
        cx.defer(move |cx| {
            let delayed = request.scheduled_at_unix_ms.is_some();
            let result = application.update(cx, |application, cx| {
                if resolution.is_some() || skip_probe {
                    application.submit_with_options(
                        request,
                        mode,
                        Some(idempotency_key),
                        resolution,
                        skip_probe,
                        cx,
                    )
                } else {
                    application.submit_with_idempotency(request, mode, Some(idempotency_key), cx)
                }
            });
            match result {
                Ok(task_id) => {
                    let show_progress_window = application.read(cx).show_progress_window;
                    let plan =
                        submit_presentation_plan(mode, task_id, delayed, show_progress_window);
                    if plan.deferred_task_window.is_some() {
                        // Preserve the dialog's real position for the progress
                        // window before this window is destroyed.
                        application.update(cx, |application, _cx| {
                            application.stash_task_window_anchor(task_id, source_native_handle);
                        });
                    }
                    if let Some(task_id) = plan.deferred_task_window {
                        let application = application.clone();
                        let close_source_window = plan.close_source_window;
                        cx.defer(move |cx| {
                            info!(
                                task_id = %task_id.as_uuid(),
                                "opening deferred download progress window"
                            );
                            application.update(cx, |application, cx| {
                                application.request_task_window(task_id, cx);
                            });
                            if close_source_window {
                                let _ =
                                    source_window.update(cx, |_, window, _| window.remove_window());
                            }
                        });
                    } else if plan.close_source_window {
                        let _ = source_window.update(cx, |_, window, _| window.remove_window());
                    }
                }
                Err(message) => {
                    error!(
                        ?mode,
                        reason = "engine_rejected",
                        "download task submission rejected"
                    );
                    let _ = view.update(cx, |view, cx| view.finish_submission_failure(message, cx));
                }
            }
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewDownloadFooterAction {
    Schedule,
    QueueOnly,
    StartNow,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewDownloadFooterEmphasis {
    Primary,
    Outline,
    Ghost,
}

impl NewDownloadFooterAction {
    pub(crate) fn button_id(self) -> &'static str {
        match self {
            Self::Schedule => "download-new-schedule-trigger",
            Self::QueueOnly => "download-add-to-queue-button",
            Self::StartNow => "download-start-now-button",
            Self::Cancel => "download-new-cancel",
        }
    }

    pub(crate) fn icon(self) -> Option<MaterialIcon> {
        match self {
            Self::Schedule => Some(MaterialIcon::CalendarMonth),
            Self::StartNow => Some(MaterialIcon::Download),
            Self::QueueOnly | Self::Cancel => None,
        }
    }

    pub(crate) fn role_selector(self) -> &'static str {
        match self {
            Self::Schedule => "download-new-footer-secondary-schedule-action",
            Self::QueueOnly => "download-new-footer-secondary-queue-action",
            Self::StartNow => "download-new-footer-primary-action",
            Self::Cancel => "download-new-footer-secondary-cancel-action",
        }
    }

    pub(crate) fn emphasis(self) -> NewDownloadFooterEmphasis {
        match self {
            Self::StartNow => NewDownloadFooterEmphasis::Primary,
            Self::Schedule | Self::QueueOnly => NewDownloadFooterEmphasis::Outline,
            Self::Cancel => NewDownloadFooterEmphasis::Ghost,
        }
    }
}

pub(crate) fn new_download_footer_action(
    action: NewDownloadFooterAction,
    theme: Theme,
    cx: &App,
    label: impl Into<gpui_kit::SharedString>,
    disabled: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let label = label.into();
    let button = if action.emphasis() == NewDownloadFooterEmphasis::Primary {
        crate::ui::components::action::primary_action_button(
            action.button_id(),
            "立即下载",
            label,
            theme,
            disabled,
            cx,
        )
    } else {
        action_button(action.button_id(), label)
    };
    let button = if let Some(icon) = action.icon() {
        button.icon(Icon::new(icon))
    } else {
        button
    };
    let button = button.disabled(disabled).on_click(on_click);
    let button = match action.emphasis() {
        NewDownloadFooterEmphasis::Primary => button,
        NewDownloadFooterEmphasis::Outline => button.outline(),
        NewDownloadFooterEmphasis::Ghost => button.ghost(),
    };
    button.debug_selector(move || action.role_selector().into())
}

impl Render for NewDownloadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::motion::observe_motion(window, cx);
        crate::theme::observe_theme(window, cx);
        self.theme = Theme::active(cx);
        let theme = self.theme;
        // Successful probe state stays on the compact owner, but that owner
        // never paints confirmation. Only the new fixed-size target owns the form.
        // Legacy direct fixtures still guard their explicitly supplied viewport budget.
        let confirmed_pending = self.confirmed_window_pending(window);
        let probe = if confirmed_pending {
            None
        } else {
            self.probe.clone()
        };
        let displayed_error = if confirmed_pending && !self.handoff_staged {
            None
        } else {
            self.error.clone()
        };
        let probing =
            self.probing || self.handoff_pending || (confirmed_pending && !self.handoff_staged);
        let submitting = self.submitting;
        let confirmed = probe.is_some();
        let compact_error = !confirmed
            && displayed_error.is_some()
            && window.viewport_size().height < new_download_error_window_size(false).height;
        // The unconfirmed dialog is a fixed-height window; an inline probe
        // error adds one bounded error row. The window reserves that row via
        // `set_error`/`clear_error` so the footer buttons keep their position
        // instead of being squeezed off the dialog.
        let schedule_label = if let Some(selection) = self.committed_schedule {
            format!(
                "{} {:02}:{:02}",
                selection.date.format("%m-%d"),
                selection.hour,
                selection.minute
            )
        } else {
            "稍后下载".into()
        };
        let schedule_view = cx.entity().downgrade();
        let schedule_date = self.scheduled_date;
        let schedule_month = self.scheduled_month;
        let schedule_today = Local::now().date_naive();
        let schedule_hour = self.scheduled_hour.clone();
        let schedule_minute = self.scheduled_minute.clone();
        let schedule_calendar_view = schedule_view.clone();
        let schedule_clear_view = schedule_view.clone();
        let schedule_confirm_view = schedule_view.clone();
        let schedule_confirm_hour = schedule_hour.clone();
        let schedule_confirm_minute = schedule_minute.clone();
        let schedule_control = div()
            .id("download-new-schedule-control")
            .debug_selector(|| "download-new-schedule-control".into())
            .flex()
            .items_center()
            .child(
                Popover::new("download-new-schedule-popover")
                    .anchor(Anchor::BottomLeft)
                    .open(self.schedule_popover_open)
                    .w(px(304.0)).h(px(200.0)).p_1()
                    .overlay_closable(true)
                    .on_open_change(move |open, window, cx| {
                        let open = *open;
                        let schedule_view = schedule_view.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = schedule_view.update(cx, |view, cx| {
                                view.schedule_popover_open = open;
                                if open {
                                    view.reset_schedule_draft(window, cx);
                                }
                                cx.notify();
                            });
                        });
                    })
                    .trigger(new_download_footer_action(
                        NewDownloadFooterAction::Schedule,
                        theme,
                        cx,
                        schedule_label,
                        submitting,
                        |_, _, _| {},
                    ))
                    .content(move |_, _, cx| {
                        let theme = Theme::active(cx);
                        let schedule_clear_view = schedule_clear_view.clone();
                        let schedule_confirm_view = schedule_confirm_view.clone();
                        let schedule_calendar_view = schedule_calendar_view.clone();
                        let schedule_confirm_hour = schedule_confirm_hour.clone();
                        let schedule_confirm_minute = schedule_confirm_minute.clone();
                        div().debug_selector(|| "download-new-schedule-popover-shell".into())
                            .size_full().child(div()
                                .id("download-new-schedule-popover-content")
                                .debug_selector(|| {
                                    "download-new-schedule-popover-content".into()
                                })
                                .size_full()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().id("download-new-schedule-calendar-scroll").debug_selector(|| "download-new-schedule-calendar-scroll".into()).h(px(124.0)).min_h_0().flex_shrink_1().overflow_y_scroll().child(delayed_start_calendar(
                                    theme,
                                    schedule_month,
                                    schedule_date,
                                    schedule_today,
                                    schedule_calendar_view,
                                )))
                                .child(
                                    div()
                                        .debug_selector(|| "download-new-schedule-time-row".into())
                                        .flex_none()
                                        .pt_1()
                                        .border_t_1()
                                        .border_color(theme.border_subtle)
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .mr_1()
                                                .text_size(ordinary_rem(TEXT_LABEL))
                                                .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                                                .text_color(theme.text_secondary)
                                                .child("时间"),
                                        )
                                        .child(div().debug_selector(|| "download-new-schedule-hour-rail".into()).w(ordinary_rem(66.0)).child(
                                            Select::new(&schedule_hour)
                                                .menu_width(ordinary_rem(66.0))
                                                .small(),
                                        ))
                                        .child(
                                            div()
                                                .text_size(ordinary_rem(TEXT_LABEL))
                                                .text_color(theme.text_muted)
                                                .child(":"),
                                        )
                                        .child(div().debug_selector(|| "download-new-schedule-minute-rail".into()).w(ordinary_rem(66.0)).child(
                                            Select::new(&schedule_minute)
                                                .menu_width(ordinary_rem(66.0))
                                                .small(),
                                        )),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "download-new-schedule-action-row".into())
                                        .w_full()
                                        .flex_none()
                                        .px_2()
                                        .pt_1()
                                        .border_t_1()
                                        .border_color(theme.border_subtle)
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .debug_selector(|| {
                                                    "download-new-schedule-clear-action".into()
                                                })
                                                .child(
                                                    action_button(
                                                        "download-new-schedule-clear",
                                                        "清除",
                                                    )
                                                    .debug_selector(|| {
                                                        "download-new-schedule-clear-button".into()
                                                    })
                                                    .ghost()
                                                    .on_click(move |_, window, cx| {
                                                        let schedule_clear_view =
                                                            schedule_clear_view.clone();
                                                        window.defer(cx, move |_, cx| {
                                                            info!(
                                                                "download delayed-start selection cleared"
                                                            );
                                                            let _ = schedule_clear_view.update(
                                                                cx,
                                                                |view, cx| {
                                                                    view.committed_schedule = None;
                                                                    view.schedule_popover_open =
                                                                        false;
                                                                    view.error = None;
                                                                    cx.notify();
                                                                },
                                                            );
                                                        });
                                                    }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .debug_selector(|| {
                                                    "download-new-schedule-confirm".into()
                                                })
                                                .child(
                                                    crate::ui::components::action::primary_action_button(
                                                        "download-new-schedule-confirm-button",
                                                        "确定下载计划", "确定", theme, false, cx,
                                                    )
                                                    .debug_selector(|| {
                                                        "download-new-schedule-confirm-button".into()
                                                    })
                                                    .on_click(move |_, window, cx| {
                                                        let selection = read_delayed_start_draft(
                                                            schedule_date,
                                                            &schedule_confirm_hour,
                                                            &schedule_confirm_minute,
                                                            cx,
                                                        );
                                                        let schedule_confirm_view =
                                                            schedule_confirm_view.clone();
                                                        window.defer(cx, move |_, cx| {
                                                            let _ = schedule_confirm_view.update(
                                                                cx,
                                                                |view, cx| {
                                                                    let selection = match selection {
                                                                        Ok(selection) => selection,
                                                                        Err(error) => {
                                                                            view.error =
                                                                                Some(error);
                                                                            cx.notify();
                                                                            return;
                                                                        }
                                                                    };
                                                                    info!(
                                                                        "download delayed-start selection committed"
                                                                    );
                                                                    view.committed_schedule =
                                                                        Some(selection);
                                                                    view.schedule_popover_open =
                                                                        false;
                                                                    view.error = None;
                                                                    cx.notify();
                                                                },
                                                            );
                                                        });
                                                    }),
                                                ),
                                        ),
                                )
                                .into_any_element())
                    }),
            );
        let footer_actions = if confirmed {
            div()
                .debug_selector(|| "download-new-refresh-action".into())
                .child(
                    icon_action_button(
                        "download-refresh-probe",
                        MaterialIcon::ManageSearch,
                        "重新探测下载链接",
                    )
                    .outline()
                    .disabled(submitting)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_probe(window, cx);
                    })),
                )
                .into_any_element()
        } else {
            div()
                .debug_selector(|| "download-new-probe-action".into())
                .child(
                    crate::ui::components::action::primary_action_button(
                        "download-probe",
                        if self.handoff_staged {
                            "重试打开下载确认"
                        } else {
                            "探测下载链接"
                        },
                        if probing {
                            "正在准备…"
                        } else if self.handoff_staged {
                            "重试打开确认"
                        } else {
                            "继续"
                        },
                        theme,
                        probing || submitting,
                        cx,
                    )
                    .icon(Icon::new(if probing {
                        MaterialIcon::ProgressActivity
                    } else {
                        MaterialIcon::ManageSearch
                    }))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_probe(window, cx);
                    })),
                )
                .into_any_element()
        };
        let show_probe_recovery = !confirmed
            && !probing
            && !submitting
            && self.external_blob.is_none()
            && (self.last_probe_failure.is_some() || self.error.is_some());
        let footer_actions = div()
            .flex()
            .items_center()
            .gap_2()
            .when(show_probe_recovery, |row| {
                row.child(
                    Button::new("download-extension-bypass")
                        .debug_selector(|| "download-extension-bypass".into())
                        .label("跳过扩展")
                        .small()
                        .outline()
                        .tooltip("明确跳过扩展并重新探测原始地址")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.handoff_staged = false;
                            this.begin_probe_with_mode(
                                nxtools_download::DownloadResolutionMode::Bypass,
                                window,
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("download-skip-probe-submit")
                        .debug_selector(|| "download-skip-probe-submit".into())
                        .label("跳过探测直接下载")
                        .small()
                        .outline()
                        .tooltip("跳过前置探测，直接使用当前链接与保存设置加入下载")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_skipping_probe(DownloadSubmitMode::StartNow, window, cx);
                        })),
                )
            })
            .child(footer_actions)
            .into_any_element();
        let selected_category_label = self
            .selected_category_id
            .as_deref()
            .and_then(|selected| {
                self.categories
                    .iter()
                    .find(|category| category.id.eq_ignore_ascii_case(selected))
            })
            .map_or_else(|| "自动分类".to_owned(), |category| category.name.clone());
        let category_view = cx.entity().downgrade();
        let category_open_view = category_view.clone();
        let category_menu_view = category_view.clone();
        let categories = self.categories.clone();
        let category_search = self.category_search.clone();
        let category_search_focus = self.category_search.focus_handle(cx);
        let category_return_focus = self.file_name.focus_handle(cx);
        let category_close_focus = category_return_focus.clone();
        let category_query = self.category_search.read(cx).value().trim().to_lowercase();
        let category_highlighted_index = self.category_highlighted_index;
        let category_scroll = self.category_scroll.clone();
        let selected_category_id_for_menu = self.selected_category_id.clone();
        let category_control = div()
            .debug_selector(|| "download-new-category-control".into())
            .w_full()
            .child(
                Popover::new("download-new-category-popover")
                    .anchor(Anchor::BottomRight)
                    .trigger_style(gpui_kit::StyleRefinement::default().w_full())
                    .open(self.category_popover_open)
                    .track_focus(&category_search_focus)
                    .w(px(CATEGORY_POPOVER_WIDTH))
                    .h(px(CATEGORY_POPOVER_HEIGHT))
                    .overlay_closable(true)
                    .on_open_change(move |open, window, cx| {
                        let open = *open;
                        let category_open_view = category_open_view.clone();
                        let category_close_focus = category_close_focus.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = category_open_view.update(cx, |view, cx| {
                                view.category_popover_open = open;
                                if open {
                                    let choices = view.category_choice_ids(cx);
                                    view.category_highlighted_index = view
                                        .selected_category_id
                                        .as_deref()
                                        .and_then(|selected| {
                                            choices.iter().position(|choice| {
                                                choice.as_deref().is_some_and(|category| {
                                                    category.eq_ignore_ascii_case(selected)
                                                })
                                            })
                                        })
                                        .unwrap_or(0);
                                    if view.category_highlighted_index >= 3 {
                                        view.category_scroll
                                            .scroll_to_item(view.category_highlighted_index);
                                    } else {
                                        view.category_scroll.scroll_to_item(0);
                                    }
                                }
                                cx.notify();
                            });
                            if !open {
                                category_close_focus.focus(window, cx);
                            }
                        });
                    })
                    .trigger(
                        Button::new("download-new-category-trigger-button")
                            .debug_selector(|| "download-new-category-trigger".into())
                            .label(selected_category_label)
                            .dropdown_caret(true)
                            .small()
                            .outline()
                            .w_full()
                            .with_size(gpui_kit::component::Size::Medium),
                    )
                    .content(move |_, window, cx| {
                        let category_content_width = px(CATEGORY_POPOVER_WIDTH)
                            - ordinary_rem(48.0).to_pixels(window.rem_size());
                        let theme = Theme::active(cx);
                        let mut rows = Vec::with_capacity(categories.len() + 1);
                        if category_query.is_empty() {
                            let automatic_view = category_menu_view.clone();
                            let automatic_return_focus = category_return_focus.clone();
                            rows.push(
                                ListItem::new("download-new-category-automatic")
                                    .selected(category_highlighted_index == 0)
                                    .secondary_selected(selected_category_id_for_menu.is_none())
                                    .accessibility_label("自动匹配分类")
                                    .w_full().h(ordinary_rem(CATEGORY_ROW_HEIGHT)).py_0()
                                    .child(div().w(category_content_width).min_w_0().overflow_hidden().flex().flex_col()
                                    .child(
                                        div()
                                            .w_full().min_w_0().truncate().text_size(ordinary_rem(TEXT_BODY))
                                            .line_height(ordinary_rem(LINE_HEIGHT_BODY))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                            .child("自动匹配"),
                                    )
                                    .child(
                                        div()
                                            .w_full().min_w_0().truncate().text_size(ordinary_rem(TEXT_LABEL))
                                            .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                                            .text_color(theme.text_muted)
                                            .child("按文件名、扩展名和 URL 规则选择"),
                                    ))
                                    .on_click(move |_, window, cx| {
                                        let automatic_view = automatic_view.clone();
                                        let automatic_return_focus =
                                            automatic_return_focus.clone();
                                        window.defer(cx, move |window, cx| {
                                            let _ = automatic_view.update(cx, |view, cx| {
                                                view.select_category_choice(None, cx);
                                                cx.notify();
                                            });
                                            automatic_return_focus.focus(window, cx);
                                        });
                                    })
                                    .into_any_element(),
                            );
                        }
                        let category_offset = rows.len();
                        rows.extend(
                            categories
                                .iter()
                                .enumerate()
                                .filter(|(_, category)| {
                                    category_matches_query(category, &category_query)
                                })
                                .enumerate()
                                .map(|(visible_index, (index, category))| {
                                let category_id = category.id.clone();
                                let selected =
                                    selected_category_id_for_menu.as_deref().is_some_and(
                                        |selected| selected.eq_ignore_ascii_case(&category_id),
                                    );
                                let highlighted = category_highlighted_index
                                    == category_offset + visible_index;
                                let category_name = category.name.clone();
                                let directory_label = if category.save_directory.is_empty() {
                                    "使用默认保存目录".to_owned()
                                } else {
                                    category.save_directory.clone()
                                };
                                let directory_tooltip = format!("{category_name}\n{directory_label}");
                                let view = category_menu_view.clone();
                                let category_return_focus = category_return_focus.clone();
                                ListItem::new(("download-new-category-option", index))
                                        .debug_selector(move || format!("download-new-category-option-{index}"))
                                        .selected(highlighted).secondary_selected(selected)
                                        .accessibility_label(format!("{category_name} · {directory_label}"))
                                        .w_full().h(ordinary_rem(CATEGORY_ROW_HEIGHT)).py_0()
                                        .tooltip(bounded_text_tooltip(
                                            format!("download-new-category-option-tooltip-{index}"),
                                            directory_tooltip,
                                            true,
                                        ))
                                        .cursor_pointer()
                                        .child(div().w(category_content_width).min_w_0().overflow_hidden().flex().flex_col()
                                        .child(
                                            div()
                                                .debug_selector(move || {
                                                    format!(
                                                        "download-new-category-option-title-{index}"
                                                    )
                                                })
                                                .w_full()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(ordinary_rem(TEXT_BODY))
                                                .line_height(ordinary_rem(LINE_HEIGHT_BODY))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text)
                                                .child(category_name),
                                        )
                                        .child(
                                            div()
                                                .debug_selector(move || {
                                                    format!(
                                                        "download-new-category-option-directory-{index}"
                                                    )
                                                })
                                                .w_full()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(ordinary_rem(TEXT_LABEL))
                                                .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                                                .text_color(theme.text_muted)
                                                .child(directory_label),
                                        ))
                                        .on_click(move |_, window, cx| {
                                            let category_id = category_id.clone();
                                            let view = view.clone();
                                            let category_return_focus =
                                                category_return_focus.clone();
                                            window.defer(cx, move |window, cx| {
                                                let _ = view.update(cx, |view, cx| {
                                                    view.select_category_choice(
                                                        Some(category_id),
                                                        cx,
                                                    );
                                                    cx.notify();
                                                });
                                                category_return_focus.focus(window, cx);
                                            });
                                        })
                                        .into_any_element()
                            }),
                        );
                        if rows.is_empty() {
                            rows.push(
                                div()
                                    .w_full()
                                    .h(ordinary_rem(42.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(ordinary_rem(TEXT_LABEL))
                                    .text_color(theme.text_muted)
                                    .child("没有匹配的分类")
                                    .into_any_element(),
                            );
                        }
                        div().debug_selector(|| "download-new-category-popover-content".into())
                            .w_full().h_full().min_w_0().overflow_hidden().child(div()
                                .w_full().h_full().min_w_0()
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex_none()
                                        .w_full()
                                        .pb_1()
                                        .border_b_1()
                                        .border_color(theme.border_subtle)
                                        .child(field_shell(
                                            theme,
                                            "download-new-category-search",
                                            Input::new(&category_search),
                                        )),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_h_0()
                                        .w_full()
                                        .overflow_hidden()
                                        .flex()
                                        .flex_col()
                                        .child(list_box(
                                            "download-new-category-list",
                                            category_scroll.clone(),
                                            rows,
                                        )),
                                )
                                .into_any_element())
                    }),
            )
            .into_any_element();
        let remote_zip_preview_button = probe.as_ref().and_then(|probe| {
            let current_file_name = self.file_name.read(cx).value();
            let eligible = super::remote_zip_dialog::can_preview_remote_zip(
                probe,
                current_file_name.as_str(),
                self.external_blob.is_some(),
            );
            eligible.then(|| {
                let selected_count = self
                    .selected_remote_zip_entries
                    .as_ref()
                    .map_or(0, Vec::len);
                let label = if selected_count > 0 {
                    format!("已选 {selected_count} 项")
                } else {
                    "包内文件…".to_owned()
                };
                Button::new("download-new-preview-zip")
                    .debug_selector(|| "download-new-preview-zip".into())
                    .icon(Icon::new(MaterialIcon::FolderZip).size(px(14.0)))
                    .label(label)
                    .small()
                    .outline()
                    .disabled(submitting || probing)
                    .tooltip("在独立预览窗口中仅读取远端 ZIP 尾部目录并按需勾选解压其中文件")
                    .on_click(cx.listener(|this, _, window, cx| {
                        super::remote_zip_dialog::open_remote_zip_preview_dialog(this, window, cx);
                    }))
            })
        });
        let (footer_leading_actions, footer_probe_actions) = {
            let route_toggle = self.external_blob.is_none().then(|| {
                let current_url = self.url.read(cx).value();
                let effective_mode = match self.route_override {
                    nxtools_core::NetworkRouteOverride::System => {
                        nxtools_core::NetworkProxyMode::System
                    }
                    nxtools_core::NetworkRouteOverride::Direct => {
                        nxtools_core::NetworkProxyMode::Direct
                    }
                    nxtools_core::NetworkRouteOverride::FollowGlobal => self
                        .cached_engine
                        .as_ref()
                        .map_or_else(Default::default, |engine| {
                            engine.effective_network_mode(Some(current_url.as_str()))
                        }),
                };
                let is_system = effective_mode == nxtools_core::NetworkProxyMode::System;
                let is_direct = effective_mode == nxtools_core::NetworkProxyMode::Direct;
                let manual_global = effective_mode.is_manual();
                let system_tooltip = if manual_global {
                    "当前跟随全局手动代理，点击可为本次下载改走系统代理"
                } else {
                    "本次下载使用 Windows 系统代理进行探测与传输"
                };
                let direct_tooltip = if manual_global {
                    "当前跟随全局手动代理，点击可为本次下载改为直连"
                } else {
                    "本次下载绕过代理，直接连接目标服务器"
                };
                div()
                    .debug_selector(|| "download-new-route-control".into())
                    .flex_none()
                    .child(
                        ButtonGroup::new("download-new-route-group")
                            .outline()
                            .small()
                            .child(
                                Button::new("download-new-route-system")
                                    .debug_selector(|| "download-new-route-system".into())
                                    .label("系统代理")
                                    .selected(is_system)
                                    .disabled(probing || submitting)
                                    .tooltip(system_tooltip)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_route_override(
                                            nxtools_core::NetworkRouteOverride::System,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("download-new-route-direct")
                                    .debug_selector(|| "download-new-route-direct".into())
                                    .label("直连")
                                    .selected(is_direct)
                                    .disabled(probing || submitting)
                                    .tooltip(direct_tooltip)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_route_override(
                                            nxtools_core::NetworkRouteOverride::Direct,
                                            cx,
                                        );
                                    })),
                            ),
                    )
            });
            if confirmed {
                (
                    Some(
                        div()
                            .debug_selector(|| "download-new-footer-leading-actions".into())
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(schedule_control)
                            .child(footer_actions)
                            .when_some(route_toggle, |row, toggle| row.child(toggle))
                            .when_some(remote_zip_preview_button, |row, button| row.child(button))
                            .into_any_element(),
                    ),
                    None,
                )
            } else {
                (
                    route_toggle.map(|toggle| {
                        div()
                            .debug_selector(|| "download-new-footer-leading-actions".into())
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(toggle)
                            .into_any_element()
                    }),
                    Some(footer_actions),
                )
            }
        };
        let footer_submission_actions = confirmed.then(|| {
            div()
                .debug_selector(|| "download-new-footer-submission-actions".into())
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .debug_selector(|| "download-add-to-queue".into())
                        .child(new_download_footer_action(
                            NewDownloadFooterAction::QueueOnly,
                            theme,
                            cx,
                            if submitting {
                                "正在添加…"
                            } else {
                                "添加"
                            },
                            submitting,
                            cx.listener(|this, _, window, cx| {
                                this.submit(DownloadSubmitMode::QueueOnly, window, cx);
                            }),
                        )),
                )
                .child(div().debug_selector(|| "download-start-now".into()).child(
                    new_download_footer_action(
                        NewDownloadFooterAction::StartNow,
                        theme,
                        cx,
                        if submitting {
                            "正在添加…"
                        } else {
                            "下载"
                        },
                        submitting,
                        cx.listener(|this, _, window, cx| {
                            this.submit(DownloadSubmitMode::StartNow, window, cx);
                        }),
                    ),
                ))
                .into_any_element()
        });
        let body = if let Some(probe) = probe {
            let is_blob = self.external_blob.is_some();
            let media_options_panel = match probe.media.as_ref() {
                Some(nxtools_download::DownloadMediaProbe::Hls(hls)) if hls.is_master => {
                    Some(hls_quality_options(
                        theme,
                        &hls.variants,
                        self.selected_hls_variant.unwrap_or(0),
                        cx.entity().downgrade(),
                    ))
                }
                Some(nxtools_download::DownloadMediaProbe::Dash(dash)) => Some(dash_track_options(
                    theme,
                    dash,
                    self.selected_dash_video_track,
                    self.selected_dash_audio_track,
                    cx.entity().downgrade(),
                )),
                _ => None,
            };
            let size = if let Some(selected) = self
                .selected_remote_zip_entries
                .as_ref()
                .filter(|items| !items.is_empty())
            {
                format!("局部提取 · {} 项", selected.len())
            } else {
                match probe.media.as_ref() {
                    Some(nxtools_download::DownloadMediaProbe::Hls(hls)) if hls.is_master => {
                        format!("{} 个清晰度", hls.variants.len())
                    }
                    Some(nxtools_download::DownloadMediaProbe::Hls(_)) => "HLS 媒体列表".into(),
                    Some(nxtools_download::DownloadMediaProbe::Dash(dash)) => format!(
                        "{} 视频 · {} 音频",
                        dash.video_tracks.len(),
                        dash.audio_tracks.len()
                    ),
                    None => probe
                        .total_bytes
                        .map(format_download_size)
                        .unwrap_or_else(|| "大小未知".into()),
                }
            };
            div()
                .id(("download-new-confirmed-form", self.probe_generation))
                .debug_selector(|| "download-new-form-grid".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .px_4()
                .py_2()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    Form::horizontal()
                        .small()
                        .flex_none()
                        .label_width(ordinary_rem(72.0).to_pixels(window.rem_size()))
                        .child(new_download_form_field(
                            "download-new-url-field",
                            "下载地址",
                            new_download_url_control_layout(
                                &self.url,
                                cx.entity().downgrade(),
                                false,
                                probe.media.is_none(),
                            ),
                        )),
                )
                .when_some(self.multi_link_clipboard_urls.as_ref(), |body, urls| {
                    body.child(new_download_multi_link_alert(urls.len(), cx))
                })
                .child(
                    div()
                        .debug_selector(|| "download-new-confirmed-form".into())
                        .flex()
                        .flex_none()
                        .items_start()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    Form::horizontal()
                                        .small()
                                        .flex_none()
                                        .label_width(
                                            ordinary_rem(72.0).to_pixels(window.rem_size()),
                                        )
                                        .child(new_download_form_field(
                                            "download-new-directory-field",
                                            "保存目录",
                                            new_download_path_picker_shell(
                                                "download-new-directory-control",
                                                div()
                                                    .debug_selector(|| {
                                                        "download-new-directory-input".into()
                                                    })
                                                    .child(
                                                        Input::new(&self.directory)
                                                            .aria_label("保存目录"),
                                                    )
                                                    .into_any_element(),
                                                div()
                                                    .debug_selector(|| {
                                                        "download-new-directory-picker".into()
                                                    })
                                                    .child(
                                                        Button::new("download-pick-directory")
                                                            .icon(Icon::new(MaterialIcon::Folder))
                                                            .outline()
                                                            .tooltip("选择下载目录…")
                                                            .accessibility_label("选择下载目录…")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.request_directory(
                                                                        window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .into_any_element(),
                                                probe.media.is_none(),
                                            ),
                                        )),
                                )
                                .child(
                                    Form::new()
                                        .small()
                                        .flex_none()
                                        .columns(2)
                                        .child(new_download_form_field(
                                            "download-new-file-name-field",
                                            "文件名",
                                            div()
                                                .debug_selector(|| {
                                                    "download-new-file-name-control".into()
                                                })
                                                .child(
                                                    Input::new(&self.file_name)
                                                        .aria_label("文件名"),
                                                )
                                                .into_any_element(),
                                        ))
                                        .child(new_download_form_field(
                                            "download-new-category-field",
                                            "分类",
                                            category_control,
                                        )),
                                ),
                        )
                        .child(new_download_probe_inspector(
                            theme,
                            &probe,
                            is_blob,
                            size,
                            self.directory_available_bytes,
                            self.probe_generation,
                            crate::ui::motion::motion_allowed(cx),
                        )),
                )
                .when_some(media_options_panel, |body, panel| body.child(panel))
                .when_some(self.error.clone(), |body, error| {
                    body.child(
                        div()
                            .flex_none()
                            .w_full()
                            .child(download_inline_error(theme, error)),
                    )
                })
                .into_any_element()
        } else {
            div()
                .id("download-new-compact-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .px_4()
                .py_1()
                .flex()
                .flex_col()
                .gap_0()
                .child(new_download_compact_url_control(
                    &self.url,
                    cx.entity().downgrade(),
                    self.handoff_pending,
                ))
                .when_some(self.multi_link_clipboard_urls.as_ref(), |body, urls| {
                    body.child(
                        div()
                            .pt_1()
                            .flex_none()
                            .w_full()
                            .child(new_download_multi_link_alert(urls.len(), cx)),
                    )
                })
                .when(probing || compact_error, |body| {
                    body.child(
                        div()
                            .debug_selector(|| "download-new-probe-guidance".into())
                            .when(!compact_error, |line| {
                                line.h(ordinary_rem(LINE_HEIGHT_BODY))
                            })
                            .when(compact_error, |line| {
                                line.min_h(ordinary_rem(LINE_HEIGHT_BODY))
                            })
                            .flex_none()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(if self.probing && crate::ui::motion::motion_allowed(cx) {
                                div()
                                    .debug_selector(|| "download-new-probe-spinner".into())
                                    .flex_none()
                                    .child(Spinner::new().xsmall().color(theme.accent.into()))
                                    .into_any_element()
                            } else {
                                Icon::new(if probing {
                                    MaterialIcon::ProgressActivity
                                } else {
                                    MaterialIcon::Info
                                })
                                .size(ordinary_rem(ICON_GLYPH_SMALL))
                                .text_color(if compact_error {
                                    theme.danger
                                } else if probing {
                                    theme.accent
                                } else {
                                    theme.icon_muted
                                })
                                .into_any_element()
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .when(!compact_error, |text| text.truncate())
                                    .text_size(ordinary_rem(TEXT_BODY))
                                    .line_height(ordinary_rem(LINE_HEIGHT_BODY))
                                    .text_color(if compact_error {
                                        theme.danger
                                    } else {
                                        theme.text_secondary
                                    })
                                    .child(if compact_error {
                                        displayed_error.clone().unwrap_or_default()
                                    } else {
                                        "正在读取远端文件名、大小与续传能力…".into()
                                    }),
                            ),
                    )
                })
                .when_some(
                    displayed_error.clone().filter(|_| !compact_error),
                    |body, error| {
                        body.child(
                            div()
                                .flex_none()
                                .w_full()
                                .child(download_inline_error(theme, error)),
                        )
                    },
                )
                .into_any_element()
        };
        div()
            .id("download-new-root")
            .debug_selector(|| "download-new-root".into())
            .capture_key_down(cx.listener(Self::default_enter_key_down))
            .capture_key_up(cx.listener(|this, event: &gpui_kit::KeyUpEvent, _, _| {
                if event.keystroke.key.eq_ignore_ascii_case("enter") {
                    this.default_enter_held = false;
                }
            }))
            .size_full()
            .bg(theme.canvas)
            .text_color(theme.text)
            .flex()
            .flex_col()
            .child(crate::ui::components::titlebar::client_titlebar(
                theme,
                "download-new-titlebar",
                "download-window-close",
                "新建下载",
                cx.listener(|this, _, window, cx| this.cancel_download(window, cx)),
            ))
            .child(body)
            .child(
                div()
                    .id("download-new-footer")
                    .debug_selector(|| "download-new-footer".into())
                    .h(px(44.0))
                    .px(px(16.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .bg(theme.surface)
                    .flex()
                    .items_center()
                    .when_some(footer_leading_actions, |footer, actions| {
                        footer.child(actions)
                    })
                    .child(div().flex_1())
                    .when_some(footer_probe_actions, |footer, actions| {
                        footer.child(actions).child(div().w_2())
                    })
                    .when_some(footer_submission_actions, |footer, actions| {
                        footer.child(actions).child(div().w_2())
                    })
                    .child(
                        div()
                            .debug_selector(|| "download-new-cancel-action".into())
                            .child(new_download_footer_action(
                                NewDownloadFooterAction::Cancel,
                                theme,
                                cx,
                                "取消",
                                submitting,
                                cx.listener(|this, _, window, cx| this.cancel_download(window, cx)),
                            )),
                    ),
            )
            .into_any_element()
    }
}

// Released Popover has 12px padding + 1px border per edge, and ListItem
// owns 12px horizontal padding. Bound the public child slot, not its internals.
pub(super) const CATEGORY_POPOVER_WIDTH: f32 = 288.0;
pub(super) const CATEGORY_POPOVER_HEIGHT: f32 = 188.0;
const CATEGORY_ROW_HEIGHT: f32 = LINE_HEIGHT_BODY + LINE_HEIGHT_LABEL;

pub(crate) const NEW_DOWNLOAD_PROBE_INSPECTOR_WIDTH: f32 = 120.0;
pub(crate) const NEW_DOWNLOAD_PROBE_INSPECTOR_HEIGHT: f32 = 112.0;

pub(crate) fn directory_space_indicator(
    available_bytes: Option<u64>,
    probe_total_bytes: Option<u64>,
) -> Option<(String, bool)> {
    let available = available_bytes?;
    let formatted = format_download_size(available);
    let insufficient = probe_total_bytes.is_some_and(|total| {
        nxtools_download::DownloadStorageRequirement::for_transfer(total, 0)
            .map(|requirement| requirement.ensure_available(available).is_err())
            .unwrap_or(true)
    });
    let label = if insufficient {
        format!("不足 · {formatted}")
    } else {
        format!("可用 {formatted}")
    };
    Some((label, insufficient))
}

pub(crate) fn new_download_probe_inspector(
    theme: Theme,
    probe: &DownloadProbe,
    is_blob: bool,
    size_label: String,
    directory_available_bytes: Option<u64>,
    generation: u64,
    motion_allowed: bool,
) -> AnyElement {
    let status = if is_blob {
        "Blob 已接收"
    } else if probe.media.is_some() {
        match probe.media.as_ref() {
            Some(nxtools_download::DownloadMediaProbe::Dash(_)) => "DASH 已解析",
            _ => "HLS 已解析",
        }
    } else {
        "链接可用"
    };
    let capability = if is_blob {
        probe
            .content_type
            .clone()
            .unwrap_or_else(|| "类型未知".into())
    } else if let Some(nxtools_download::DownloadMediaProbe::Hls(hls)) = probe.media.as_ref() {
        if hls.is_master {
            "请选择清晰度".into()
        } else {
            "媒体播放列表".into()
        }
    } else if matches!(
        probe.media.as_ref(),
        Some(nxtools_download::DownloadMediaProbe::Dash(_))
    ) {
        "请选择视频与音频轨".into()
    } else if probe.supports_ranges {
        "支持断点续传".into()
    } else {
        "单连接传输".into()
    };

    let measure = ordinary_rem;
    let inspector = div()
        .debug_selector(|| "download-new-probe-inspector".into())
        .w(measure(NEW_DOWNLOAD_PROBE_INSPECTOR_WIDTH))
        .h(measure(NEW_DOWNLOAD_PROBE_INSPECTOR_HEIGHT))
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .px(measure(SPACING_8))
        .py(measure(SPACING_8))
        .rounded(px(RADIUS_FLOATING))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border_subtle)
        .flex()
        .flex_col()
        .justify_between()
        .gap(measure(SPACING_4))
        .child(
            div()
                .debug_selector(|| "download-new-probe-status".into())
                .w_full()
                .h(measure(LINE_HEIGHT_BODY))
                .flex_none()
                .min_w_0()
                .flex()
                .items_center()
                .gap(measure(SPACING_8))
                .child(
                    Icon::new(MaterialIcon::Check)
                        .size(measure(14.0))
                        .text_color(theme.success),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(measure(TEXT_BODY))
                        .line_height(measure(LINE_HEIGHT_BODY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success)
                        .child(status),
                ),
        )
        .child(
            div()
                .debug_selector(|| "download-new-probe-size".into())
                .w_full()
                .h(measure(LINE_HEIGHT_BODY))
                .flex_none()
                .truncate()
                .text_size(measure(TEXT_BODY))
                .line_height(measure(LINE_HEIGHT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(size_label),
        )
        .child(
            div()
                .debug_selector(|| "download-new-probe-capability".into())
                .w_full()
                .h(measure(LINE_HEIGHT_BODY))
                .flex_none()
                .truncate()
                .text_size(measure(TEXT_BODY))
                .line_height(measure(LINE_HEIGHT_BODY))
                .text_color(if is_blob || probe.supports_ranges {
                    theme.success
                } else {
                    theme.text_muted
                })
                .child(capability),
        )
        .when_some(
            directory_space_indicator(directory_available_bytes, probe.total_bytes),
            |inspector, (space_label, insufficient)| {
                inspector.child(
                    div()
                        .debug_selector(|| "download-new-probe-free-space".into())
                        .w_full()
                        .h(measure(LINE_HEIGHT_LABEL))
                        .flex_none()
                        .truncate()
                        .text_size(measure(TEXT_LABEL))
                        .line_height(measure(LINE_HEIGHT_LABEL))
                        .font_weight(if insufficient {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if insufficient {
                            theme.danger
                        } else {
                            theme.text_secondary
                        })
                        .child(space_label),
                )
            },
        );
    let inspector = if let Some(resolution) = probe.resolution.as_ref() {
        let original = resolution.provenance.original_request.source_url.clone();
        let effective = resolution.effective_request.source_url.clone();
        let stages = resolution
            .provenance
            .stages
            .iter()
            .map(|stage| format!("{} / {}", stage.package_id, stage.handler_id))
            .collect::<Vec<_>>()
            .join(" → ");
        inspector.child(
            Popover::new(("download-resolution-details", generation))
                .trigger(
                    Button::new("download-resolution-details-button")
                        .label(if resolution.provenance.bypassed {
                            "已跳过扩展"
                        } else {
                            "解析来源…"
                        })
                        .small()
                        .ghost(),
                )
                .content(move |_, _, _| {
                    div()
                        .id("download-resolution-details-content")
                        .w(px(320.0))
                        .max_h(px(180.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(format!("原始：{original}"))
                        .child(format!("有效：{effective}"))
                        .child(format!("处理器：{stages}"))
                }),
        )
    } else {
        inspector
    };
    if motion_allowed {
        inspector
            .with_animation(
                ("download-new-probe-inspector", generation),
                Animation::new(crate::ui::motion::ENTER_DURATION).with_easing(ease_out_quint()),
                |surface, delta| surface.opacity(0.94 + 0.06 * delta),
            )
            .into_any_element()
    } else {
        inspector.into_any_element()
    }
}

/// Stateless layout only: cap the viewport after resolving ordinary roles at the Window boundary.
#[derive(gpui_kit::IntoElement)]
struct NewDownloadMediaViewport {
    selector: &'static str,
    row_count: usize,
    content: AnyElement,
}

impl gpui_kit::RenderOnce for NewDownloadMediaViewport {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let height = ordinary_rem(
            self.row_count as f32 * SETTINGS_ROW_MIN_HEIGHT
                + self.row_count.saturating_sub(1) as f32 * SPACING_12,
        )
        .to_pixels(window.rem_size())
        .min(px(SETTINGS_ROW_MIN_HEIGHT * 3.0));
        let selector = self.selector;
        div()
            .debug_selector(move || selector.into())
            .w_full()
            .h(height)
            .flex_none()
            .child(
                div()
                    .size_full()
                    .overflow_y_scrollbar()
                    .id(selector)
                    .flex()
                    .flex_col()
                    .child(self.content),
            )
    }
}

pub(crate) fn hls_quality_options(
    theme: Theme,
    variants: &[nxtools_download::HlsVariantProbe],
    selected: usize,
    view: gpui_kit::WeakEntity<NewDownloadView>,
) -> AnyElement {
    let rows = variants.iter().enumerate().map(|(index, variant)| {
        new_download_media_radio(
            format!("download-hls-quality-{index}"),
            hls_variant_primary_label(variant),
            hls_variant_detail_label(variant),
        )
    });
    div()
        .debug_selector(|| "download-hls-quality-options".into())
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_size(ordinary_rem(TEXT_LABEL))
                        .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                        .text_color(theme.text_muted)
                        .child("HLS 清晰度"),
                )
                .child(
                    div()
                        .text_size(ordinary_rem(TEXT_LABEL))
                        .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                        .text_color(theme.text_muted)
                        .child("支持未加密点播分片传输"),
                ),
        )
        .child(NewDownloadMediaViewport {
            selector: "download-hls-quality-scroll",
            row_count: variants.len(),
            content: RadioGroup::new("download-hls-quality-group")
                .w_full()
                .min_w_0()
                .selected_index(Some(selected))
                .children(rows)
                .on_change(move |index, _, cx| {
                    let index = *index;
                    let view = view.clone();
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |view, cx| {
                            view.selected_hls_variant = Some(index);
                            view.error = None;
                            cx.notify();
                        });
                    });
                })
                .into_any_element(),
        })
        .into_any_element()
}

pub(crate) fn hls_variant_detail_label(variant: &nxtools_download::HlsVariantProbe) -> String {
    let bandwidth = variant.average_bandwidth.unwrap_or(variant.bandwidth);
    let codec = if variant.codecs.is_empty() {
        "编码未知"
    } else {
        variant.codecs.as_str()
    };
    let mut detail = format!("{codec} · {:.2} Mbps", bandwidth as f64 / 1_000_000.0);
    if let Some(frame_rate_milli) = variant.frame_rate_milli {
        detail.push_str(&format!(" · {:.2} fps", frame_rate_milli as f64 / 1000.0));
    }
    detail
}

pub(crate) fn hls_variant_primary_label(variant: &nxtools_download::HlsVariantProbe) -> String {
    if let Some((width, height)) = variant.resolution {
        return format!("{width}×{height}");
    }

    let codecs = variant.codecs.to_ascii_lowercase();
    if ["avc1", "avc3", "hev1", "hvc1", "vp09", "av01"]
        .iter()
        .any(|codec| codecs.contains(codec))
    {
        "视频流".into()
    } else if ["mp4a", "ac-3", "ec-3", "opus"]
        .iter()
        .any(|codec| codecs.contains(codec))
    {
        "音频流".into()
    } else {
        "未标注分辨率".into()
    }
}

pub(crate) fn dash_track_options(
    theme: Theme,
    dash: &nxtools_download::DashProbe,
    selected_video: Option<usize>,
    selected_audio: Option<usize>,
    view: gpui_kit::WeakEntity<NewDownloadView>,
) -> AnyElement {
    let video_rows = dash.video_tracks.iter().enumerate().map(|(index, track)| {
        dash_track_option_row(
            theme,
            DashTrackKind::Video,
            index,
            track,
            selected_video == Some(index),
            view.clone(),
        )
    });
    let audio_rows = dash.audio_tracks.iter().enumerate().map(|(index, track)| {
        dash_track_option_row(
            theme,
            DashTrackKind::Audio,
            index,
            track,
            selected_audio == Some(index),
            view.clone(),
        )
    });
    let column = |label: &'static str, rows: Vec<Radio>, selected: Option<usize>| {
        div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(ordinary_rem(TEXT_LABEL))
                    .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                    .text_color(theme.text_muted)
                    .child(label),
            )
            .child(NewDownloadMediaViewport {
                selector: if label == "视频" {
                    "download-dash-video-scroll"
                } else {
                    "download-dash-audio-scroll"
                },
                row_count: rows.len(),
                content: RadioGroup::new(label)
                    .w_full()
                    .min_w_0()
                    .selected_index(selected)
                    .children(rows)
                    .into_any_element(),
            })
    };
    div()
        .debug_selector(|| "download-dash-track-options".into())
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_size(ordinary_rem(TEXT_LABEL))
                        .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                        .text_color(theme.text_muted)
                        .child("DASH 轨道"),
                )
                .child(
                    div()
                        .text_size(ordinary_rem(TEXT_LABEL))
                        .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                        .text_color(theme.text_muted)
                        .child("音频可再次点击取消 · 双轨用 FFmpeg 无损封装"),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .gap_2()
                .child(column("视频", video_rows.collect(), selected_video))
                .child(column("音频", audio_rows.collect(), selected_audio)),
        )
        .into_any_element()
}

#[derive(Clone, Copy)]
pub(crate) enum DashTrackKind {
    Video,
    Audio,
}

impl DashTrackKind {
    pub(crate) fn selector_segment(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Audio => "audio",
        }
    }

    pub(crate) fn primary_label(self, track: &nxtools_download::DashTrackProbe) -> String {
        match self {
            Self::Video => track.resolution.map_or_else(
                || "视频轨".into(),
                |(width, height)| format!("{width}×{height}"),
            ),
            Self::Audio => track.language.clone().unwrap_or_else(|| "默认音轨".into()),
        }
    }

    pub(crate) fn select(self, view: &mut NewDownloadView, index: usize) {
        match self {
            Self::Video => view.selected_dash_video_track = Some(index),
            Self::Audio => {
                view.selected_dash_audio_track =
                    (view.selected_dash_audio_track != Some(index)).then_some(index);
            }
        }
    }
}

pub(crate) fn dash_track_option_row(
    _theme: Theme,
    kind: DashTrackKind,
    index: usize,
    track: &nxtools_download::DashTrackProbe,
    _selected: bool,
    view: gpui_kit::WeakEntity<NewDownloadView>,
) -> Radio {
    let label = kind.primary_label(track);
    let detail = if track.codecs.is_empty() {
        format!("{:.2} Mbps", track.bandwidth as f64 / 1_000_000.0)
    } else {
        format!(
            "{} · {:.2} Mbps",
            track.codecs,
            track.bandwidth as f64 / 1_000_000.0
        )
    };
    let radio = new_download_media_radio(
        format!("download-dash-{}-track-{index}", kind.selector_segment()),
        label,
        detail,
    );
    gpui_kit::StatefulInteractiveElement::on_click(radio, move |_, _, cx| {
        let view = view.clone();
        cx.defer(move |cx| {
            let _ = view.update(cx, |view, cx| {
                kind.select(view, index);
                view.error = None;
                cx.notify();
            });
        });
    })
}

pub(crate) fn delayed_start_calendar(
    theme: Theme,
    month: NaiveDate,
    selected_date: NaiveDate,
    today: NaiveDate,
    view: gpui_kit::WeakEntity<NewDownloadView>,
) -> AnyElement {
    let previous_view = view.clone();
    let next_view = view.clone();
    let weekdays = ["日", "一", "二", "三", "四", "五", "六"];
    let days = delayed_start_calendar_days(month);
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(0.0))
        .child(
            div()
                .h(ordinary_rem(28.0))
                .flex_none()
                .flex()
                .items_center()
                .child(
                    div()
                        .debug_selector(|| "download-new-schedule-previous-month-action".into())
                        .child(
                            icon_action(
                                "download-new-schedule-previous-month",
                                MaterialIcon::ChevronLeft,
                                "上个月",
                            )
                            .ghost()
                            .on_click(move |_, window, cx| {
                                let previous_view = previous_view.clone();
                                window.defer(cx, move |_, cx| {
                                    let _ = previous_view.update(cx, |view, cx| {
                                        view.scheduled_month =
                                            shift_calendar_month(view.scheduled_month, -1);
                                        cx.notify();
                                    });
                                });
                            }),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| "download-new-schedule-month-title".into())
                        .flex_1()
                        .text_center()
                        .text_size(ordinary_rem(TEXT_BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(delayed_start_calendar_title(month)),
                )
                .child(
                    div()
                        .debug_selector(|| "download-new-schedule-next-month-action".into())
                        .child(
                            icon_action(
                                "download-new-schedule-next-month",
                                MaterialIcon::ChevronRight,
                                "下个月",
                            )
                            .ghost()
                            .on_click(move |_, window, cx| {
                                let next_view = next_view.clone();
                                window.defer(cx, move |_, cx| {
                                    let _ = next_view.update(cx, |view, cx| {
                                        view.scheduled_month =
                                            shift_calendar_month(view.scheduled_month, 1);
                                        cx.notify();
                                    });
                                });
                            }),
                        ),
                ),
        )
        .child(
            div()
                .h(ordinary_rem(14.0))
                .flex_none()
                .flex()
                .children(weekdays.into_iter().map(|weekday| {
                    div()
                        .w(ordinary_rem(40.0))
                        .flex_shrink_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(ordinary_rem(TEXT_META))
                        .text_color(theme.text_muted)
                        .child(weekday)
                })),
        )
        .children((0..6).map(|row| {
            div().h(ordinary_rem(19.0)).flex_none().flex().children(
                days[row * 7..row * 7 + 7].iter().copied().map(|date| {
                    let disabled = date < today;
                    let selected = date == selected_date;
                    let current_month = date.month() == month.month();
                    let is_today = date == today;
                    let day_view = view.clone();
                    Button::new(("download-new-schedule-day", date.num_days_from_ce() as u64))
                        .ghost()
                        .small()
                        .compact()
                        .when(date == selected_date + ChronoDuration::days(1), |cell| {
                            cell.debug_selector(|| "download-new-schedule-next-day".into())
                        })
                        .when(date == today - ChronoDuration::days(1), |cell| {
                            cell.debug_selector(|| "download-new-schedule-past-day".into())
                        })
                        .when(date == today, |cell| {
                            cell.debug_selector(|| "download-new-schedule-today".into())
                        })
                        .when(date == days[41], |cell| {
                            cell.debug_selector(|| "download-new-schedule-last-day".into())
                        })
                        .when(disabled, |cell| cell.opacity(0.32))
                        .w(ordinary_rem(40.0))
                        .flex_shrink_1()
                        .min_w_0()
                        .h(ordinary_rem(19.0))
                        .px(px(0.0))
                        .rounded(px(RADIUS_CONTROL))
                        .text_size(ordinary_rem(TEXT_LABEL))
                        .text_color(if selected {
                            theme.accent_text
                        } else if current_month {
                            theme.text_secondary
                        } else {
                            theme.text_muted
                        })
                        .when(is_today && !selected, |cell| {
                            cell.border_1().border_color(theme.border_active)
                        })
                        .when(selected, |cell| cell.bg(theme.accent_soft))
                        .disabled(disabled)
                        .label(date.day().to_string())
                        .on_click(move |_, window, cx| {
                            let day_view = day_view.clone();
                            window.defer(cx, move |_, cx| {
                                let _ = day_view.update(cx, |view, cx| {
                                    view.scheduled_date = date;
                                    view.scheduled_month = calendar_month_start(date);
                                    cx.notify();
                                });
                            });
                        })
                }),
            )
        }))
        .into_any_element()
}

pub(crate) fn download_inline_error(theme: Theme, error: String) -> AnyElement {
    inline_error(theme, "download-inline-error", error)
}

pub(crate) fn format_download_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GIB {
        format!("{:.2} GB", bytes / GIB)
    } else if bytes >= MIB {
        format!("{:.1} MB", bytes / MIB)
    } else if bytes >= KIB {
        format!("{:.1} KB", bytes / KIB)
    } else {
        format!("{bytes:.0} B")
    }
}

pub(crate) fn ffmpeg_install_phase_label(phase: FfmpegInstallPhase) -> &'static str {
    match phase {
        FfmpegInstallPhase::Connecting => "正在连接官方来源",
        FfmpegInstallPhase::Downloading => "正在下载",
        FfmpegInstallPhase::Verifying => "正在校验 SHA-256",
        FfmpegInstallPhase::Extracting => "正在安全解压",
        FfmpegInstallPhase::Validating => "正在验证 FFmpeg",
        FfmpegInstallPhase::Publishing => "正在配置",
    }
}

/// Ordinary confirmation is content-sized: native caption/footer, body insets,
/// URL row, gap, and the measured inspector/form row. Media retains its own
/// previously verified reserve rather than inheriting an arbitrary shrink.
pub(crate) const NEW_DOWNLOAD_CONFIRMED_HEIGHT: f32 = 34.0
    + 44.0
    + SPACING_8 * 2.0
    + CONTROL_HEIGHT_INPUT
    + SPACING_8
    + NEW_DOWNLOAD_PROBE_INSPECTOR_HEIGHT;
const NEW_DOWNLOAD_COMPACT_WIDTH: f32 = 560.0;
const NEW_DOWNLOAD_CONFIRMED_WIDTH: f32 = 640.0;
const NEW_DOWNLOAD_MEDIA_BASE_HEIGHT: f32 = 278.0;

pub(crate) fn new_download_window_size(confirmed: bool) -> gpui_kit::Size<gpui_kit::Pixels> {
    if confirmed {
        size(
            px(NEW_DOWNLOAD_CONFIRMED_WIDTH),
            px(NEW_DOWNLOAD_CONFIRMED_HEIGHT),
        )
    } else {
        size(px(NEW_DOWNLOAD_COMPACT_WIDTH), px(136.0))
    }
}

/// Whether the confirmed form must still be withheld because GPUI's live
/// viewport (which only follows real `WM_SIZE` messages) is shorter than the
/// height the confirmed layout needs. While a user drags the window the Win32
/// move loop rewrites the compact size on every mouse move, so this is derived
/// from the live viewport on each render instead of being a one-way flag.
pub(crate) fn confirmed_window_pending(
    target_height: Option<gpui_kit::Pixels>,
    _gate_expired: bool,
    viewport_height: gpui_kit::Pixels,
) -> bool {
    match target_height {
        Some(target) => viewport_height.as_f32() + 1.5 < target.as_f32(),
        _ => false,
    }
}

/// Height reserved for one bounded inline error row (two Chinese lines plus
/// padding and the form gap) so the footer buttons never get squeezed off the
/// fixed-height dialog when an error appears.
pub(crate) const NEW_DOWNLOAD_ERROR_RESERVE_HEIGHT: gpui_kit::Pixels = px(38.0);

/// Window size while one bounded inline error row is visible. The reserve
/// must stack onto the layout that is actually rendered: the confirmed
/// (probe result) form is one full field row taller than the compact one,
/// so reusing the compact error height for a confirmed dialog pushed the
/// file-name/category row and the footer out of the fixed window.
pub(crate) fn new_download_error_window_size(confirmed: bool) -> gpui_kit::Size<gpui_kit::Pixels> {
    let base = new_download_window_size(confirmed);
    size(base.width, base.height + NEW_DOWNLOAD_ERROR_RESERVE_HEIGHT)
}

pub(crate) fn new_download_window_size_for_probe(
    probe: &DownloadProbe,
) -> gpui_kit::Size<gpui_kit::Pixels> {
    match probe.media.as_ref() {
        Some(nxtools_download::DownloadMediaProbe::Hls(hls)) if hls.is_master => {
            let rows_height = bounded_media_rows_height(
                hls.variants.len(),
                SETTINGS_ROW_MIN_HEIGHT,
                0.0,
                SETTINGS_ROW_MIN_HEIGHT * 3.0,
            );
            size(
                px(NEW_DOWNLOAD_CONFIRMED_WIDTH),
                px(NEW_DOWNLOAD_MEDIA_BASE_HEIGHT + 16.0 + SPACING_4 + rows_height),
            )
        }
        Some(nxtools_download::DownloadMediaProbe::Dash(dash)) => {
            let row_count = dash.video_tracks.len().max(dash.audio_tracks.len());
            let rows_height = bounded_media_rows_height(
                row_count,
                SETTINGS_ROW_MIN_HEIGHT,
                0.0,
                SETTINGS_ROW_MIN_HEIGHT * 3.0,
            );
            size(
                px(NEW_DOWNLOAD_CONFIRMED_WIDTH),
                px(NEW_DOWNLOAD_MEDIA_BASE_HEIGHT + 16.0 + SPACING_4 + 15.0 + rows_height),
            )
        }
        _ => new_download_window_size(true),
    }
}

pub(crate) fn bounded_media_rows_height(
    row_count: usize,
    row_height: f32,
    row_gap: f32,
    maximum_height: f32,
) -> f32 {
    if row_count == 0 {
        return 0.0;
    }
    (row_count as f32 * row_height + row_count.saturating_sub(1) as f32 * row_gap)
        .min(maximum_height)
}

pub(crate) fn selected_download_request_media(
    probe: Option<&DownloadProbe>,
    selected_hls_variant: Option<usize>,
    selected_dash_video_track: Option<usize>,
    selected_dash_audio_track: Option<usize>,
) -> Result<Option<nxtools_download::DownloadRequestMedia>, String> {
    match probe.and_then(|probe| probe.media.as_ref()) {
        Some(nxtools_download::DownloadMediaProbe::Hls(hls)) => {
            let (playlist_url, audio_playlist_url) = if hls.is_master {
                let variant = hls
                    .variants
                    .get(selected_hls_variant.ok_or("请选择 HLS 清晰度")?)
                    .ok_or("所选 HLS 清晰度已失效，请重新探测")?;
                let audio_url = hls
                    .default_audio_track_for_variant(variant)
                    .and_then(|track| track.playlist_url.clone());
                (variant.playlist_url.clone(), audio_url)
            } else {
                (
                    probe
                        .map(|probe| probe.final_url.clone())
                        .ok_or("HLS 探测结果已失效，请重新探测")?,
                    None,
                )
            };
            Ok(Some(nxtools_download::DownloadRequestMedia::Hls(
                nxtools_download::HlsDownloadRequest {
                    playlist_url,
                    audio_playlist_url,
                },
            )))
        }
        Some(nxtools_download::DownloadMediaProbe::Dash(dash)) => {
            let video_representation_id = selected_dash_video_track
                .map(|index| {
                    dash.video_tracks
                        .get(index)
                        .map(|track| track.representation_id.clone())
                        .ok_or("所选 DASH 视频轨已失效，请重新探测")
                })
                .transpose()?;
            let audio_representation_id = selected_dash_audio_track
                .map(|index| {
                    dash.audio_tracks
                        .get(index)
                        .map(|track| track.representation_id.clone())
                        .ok_or("所选 DASH 音频轨已失效，请重新探测")
                })
                .transpose()?;
            if video_representation_id.is_none() && audio_representation_id.is_none() {
                return Err("DASH 至少需要选择一条视频轨或音频轨".into());
            }
            Ok(Some(nxtools_download::DownloadRequestMedia::Dash(
                nxtools_download::DashDownloadRequest {
                    manifest_url: probe
                        .map(|probe| probe.final_url.clone())
                        .ok_or("DASH 探测结果已失效，请重新探测")?,
                    video_representation_id,
                    audio_representation_id,
                },
            )))
        }
        None => Ok(None),
    }
}

/// Existing confirmation only: metadata replaces automatic suggestions, not custom names.
fn should_replace_suggested_file_name(request: &DownloadRequest, probe: &DownloadProbe) -> bool {
    fn real_extension(name: &str) -> bool {
        Path::new(name)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|token| {
                (1..=8).contains(&token.len())
                    && token.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    && token.bytes().any(|byte| byte.is_ascii_alphabetic())
            })
    }
    fn url_name(url: &str) -> Option<String> {
        let url = reqwest::Url::parse(url).ok()?;
        let name = url.path_segments()?.next_back()?;
        let mut bytes = Vec::with_capacity(name.len());
        let mut input = name.bytes();
        while let Some(byte) = input.next() {
            if byte == b'%' {
                let high = char::from(input.next()?).to_digit(16)?;
                let low = char::from(input.next()?).to_digit(16)?;
                bytes.push((high * 16 + low) as u8);
            } else {
                bytes.push(byte);
            }
        }
        String::from_utf8(bytes).ok()
    }
    let Some(requested) = request.file_name.as_deref() else {
        return false;
    };
    let Some(probed) = resolved_probe_file_name(probe) else {
        return false;
    };
    let stem = Path::new(&probed)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    if !real_extension(&probed)
        || [
            "download", "resource", "video", "audio", "media", "file", "x64", "x86",
        ]
        .iter()
        .any(|generic| stem.eq_ignore_ascii_case(generic))
    {
        return false;
    }
    !real_extension(requested)
        || url_name(&request.source_url).is_some_and(|name| requested.eq_ignore_ascii_case(&name))
}

pub(crate) fn resolved_probe_file_name(probe: &DownloadProbe) -> Option<String> {
    let file_name = probe.file_name.as_deref()?;
    if probe.media.is_none() {
        return Some(file_name.to_owned());
    }
    let stem = Path::new(file_name).file_stem()?.to_string_lossy();
    (!stem.is_empty()).then(|| match probe.media.as_ref() {
        Some(nxtools_download::DownloadMediaProbe::Hls(hls)) => {
            if hls
                .audio_tracks
                .iter()
                .any(|track| track.playlist_url.is_some())
            {
                format!("{stem}.mp4")
            } else {
                format!("{stem}.ts")
            }
        }
        Some(nxtools_download::DownloadMediaProbe::Dash(_)) => format!("{stem}.mp4"),
        None => file_name.to_owned(),
    })
}

pub(crate) fn should_replace_media_manifest_name(
    current_file_name: Option<&str>,
    probe: &DownloadProbe,
) -> bool {
    let expected_extension = match probe.media.as_ref() {
        Some(nxtools_download::DownloadMediaProbe::Hls(_)) => "m3u8",
        Some(nxtools_download::DownloadMediaProbe::Dash(_)) => "mpd",
        None => return false,
    };
    probe.media.is_some()
        && current_file_name == probe.file_name.as_deref()
        && current_file_name.is_some_and(|file_name| {
            Path::new(file_name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case(expected_extension))
        })
}

pub(crate) fn initial_new_download_window_size(
    initial_source: Option<&NewDownloadInitialSource>,
) -> gpui_kit::Size<gpui_kit::Pixels> {
    new_download_window_size(matches!(
        initial_source,
        Some(NewDownloadInitialSource::Blob(_))
    ))
}

pub(crate) fn new_download_window_options(window_bounds: WindowBounds) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        display_id: None,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("NxTools.NewDownload".into()),
        window_min_size: Some(new_download_window_size(false)),
        window_decorations: Some(WindowDecorations::Client),
        tabbing_identifier: None,
        ..Default::default()
    }
}

fn new_download_form_field(
    selector: &'static str,
    label: &'static str,
    control: AnyElement,
) -> Field {
    Field::new()
        .min_w_0()
        .gap_0()
        .label_fn(move |_, _| {
            div()
                .debug_selector(move || format!("{selector}-label"))
                .child(label)
        })
        .child(
            div()
                .debug_selector(move || selector.into())
                .min_w_0()
                .child(control),
        )
}

/// Original field/picker composition, with ordinary rails following the official controls.
fn new_download_path_picker_shell(
    selector: &'static str,
    field: AnyElement,
    picker: AnyElement,
    ordinary: bool,
) -> AnyElement {
    if !ordinary {
        return path_picker_shell(selector, field, picker);
    }
    div()
        .debug_selector(move || selector.into())
        .h_8()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().child(field))
        .child(picker)
        .into_any_element()
}

fn new_download_multi_link_alert(count: usize, cx: &mut Context<NewDownloadView>) -> AnyElement {
    div()
        .debug_selector(|| "download-new-multi-link-banner".into())
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .debug_selector(|| "download-new-multi-link-alert".into())
                .child(
                    Alert::info(
                        "download-new-multi-link-alert",
                        format!("检测到剪贴板中有 {count} 个下载链接"),
                    )
                    .small(),
                ),
        )
        .child(
            Button::new("download-switch-batch-import")
                .debug_selector(|| "download-switch-batch-import".into())
                .outline()
                .small()
                .label("批量导入…")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.switch_to_batch_import(window, cx);
                })),
        )
        .into_any_element()
}

fn new_download_url_control_layout(
    input: &Entity<InputState>,
    view: gpui_kit::WeakEntity<NewDownloadView>,
    disabled: bool,
    ordinary: bool,
) -> AnyElement {
    let url = input.clone();
    new_download_path_picker_shell(
        "download-new-url-control",
        div()
            .debug_selector(|| "download-new-url-field-input".into())
            .child(Input::new(input).aria_label("下载地址").disabled(disabled))
            .into_any_element(),
        div()
            .debug_selector(|| "download-new-url-paste".into())
            .child(
                Button::new("download-paste-url")
                    .icon(Icon::new(MaterialIcon::ContentPaste))
                    .outline()
                    .disabled(disabled)
                    .tooltip("粘贴下载地址")
                    .accessibility_label("粘贴下载地址")
                    .on_click(move |_, window, cx| {
                        let text = cx
                            .read_from_clipboard()
                            .and_then(|item| item.text())
                            .unwrap_or_default();
                        let trimmed = text.trim().to_owned();
                        if !trimmed.is_empty()
                            && view
                                .update(cx, |view, cx| {
                                    view.apply_pasted_clipboard_text(text, window, cx)
                                })
                                .is_err()
                        {
                            url.update(cx, |state, cx| state.replace_all(trimmed, window, cx));
                        }
                    }),
            )
            .into_any_element(),
        ordinary,
    )
}

fn new_download_media_radio(selector: String, title: String, detail: String) -> Radio {
    let title_selector = format!("{selector}-title");
    let detail_selector = format!("{selector}-detail");
    Radio::new(gpui_kit::SharedString::from(selector.clone()))
        .small()
        .debug_selector(move || selector.clone())
        .w_full()
        .min_w_0()
        .pr(gpui_kit::rems(1.5))
        .overflow_hidden()
        .min_h(ordinary_rem(SETTINGS_ROW_MIN_HEIGHT))
        .flex_none()
        .accessibility_label(format!("{title} · {detail}"))
        .child(
            div()
                .debug_selector(move || title_selector.clone())
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .child(title),
        )
        .child(
            div()
                .debug_selector(move || detail_selector.clone())
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .text_xs()
                .child(detail),
        )
}

#[cfg(test)]
#[path = "new_download_keyboard_tests.rs"]
mod keyboard_tests;

fn new_download_compact_url_control(
    input: &Entity<InputState>,
    view: gpui_kit::WeakEntity<NewDownloadView>,
    disabled: bool,
) -> AnyElement {
    let url = input.clone();
    div()
        .debug_selector(|| "download-new-url-control".into())
        .w_full()
        .h_8()
        .flex_none()
        .child(
            div()
                .debug_selector(|| "download-new-url-field-input".into())
                .child(
                    InputGroup::new("download-new-url-group")
                        .w_full()
                        .disabled(disabled)
                        .input(Input::new(input).aria_label("下载地址"))
                        .addon(
                            InputGroupAddon::new("download-new-link-icon")
                                .py_0()
                                .pl_2()
                                .child(Icon::new(gpui_kit::assets::IconName::Link).small()),
                        )
                        .addon(
                            InputGroupAddon::new("download-new-paste-addon")
                                .align(InputGroupAddonAlignment::InlineEnd)
                                .py_0()
                                .pr_1()
                                .child(
                                    div()
                                        .debug_selector(|| "download-new-url-paste".into())
                                        .child(
                                            InputGroupButton::new("download-paste-url")
                                                .icon(Icon::new(MaterialIcon::ContentPaste))
                                                .disabled(disabled)
                                                .tooltip("粘贴下载地址")
                                                .accessibility_label("粘贴下载地址")
                                                .on_click(move |_, window, cx| {
                                                    let text = cx
                                                        .read_from_clipboard()
                                                        .and_then(|item| item.text())
                                                        .unwrap_or_default();
                                                    let trimmed = text.trim().to_owned();
                                                    if !trimmed.is_empty()
                                                        && view
                                                            .update(cx, |view, cx| {
                                                                view.apply_pasted_clipboard_text(
                                                                    text, window, cx,
                                                                )
                                                            })
                                                            .is_err()
                                                    {
                                                        url.update(cx, |input, cx| {
                                                            input.replace_all(trimmed, window, cx)
                                                        });
                                                    }
                                                }),
                                        ),
                                ),
                        ),
                ),
        )
        .into_any_element()
}
