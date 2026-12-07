use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

use gpui_kit::base::Root;
use gpui_kit::component::{
    Sizable, Size, TitleBar,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    description_list::DescriptionList,
};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, ClipboardItem, Context, Entity, FontWeight, Hsla,
    IntoElement, Render, Task, Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*,
    px, relative, size,
};
use tracing::{info, warn};
use uuid::Uuid;

use super::MainWindow;
use crate::ui::components::titlebar::{caption_action, caption_window_options};
use crate::ui::{motion::motion_allowed, typography::UI_MONO_FONT_FAMILY};

mod emblem;
mod update_download;
use update_download::{
    Release, ReleaseCheck, checked_release, parse_verification, resolve_release_sequence,
    verification_asset_url,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const TARGET: &str = env!("NXTOOLS_BUILD_TARGET");
const COMPILER: &str = match option_env!("NXTOOLS_RUSTC") {
    Some(version) => version,
    None => "未记录",
};
const COMMIT: Option<&str> = option_env!("NXTOOLS_BUILD_COMMIT");
const RELEASE_SEQUENCE: Option<&str> = option_env!("NXTOOLS_RELEASE_SEQUENCE");
const RENDERER: &str = "GPUI GPU-Accelerated";
const GITHUB: &str = "https://github.com/Nuxoul/NxTools.Next";
const LATEST_RELEASE: &str = "https://api.github.com/repos/Nuxoul/NxTools.Next/releases/latest";

fn compile_time_release_sequence() -> Option<u64> {
    RELEASE_SEQUENCE
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|&value| value > 0)
}

fn local_release_sequence() -> Option<u64> {
    static SEQUENCE: OnceLock<Option<u64>> = OnceLock::new();
    *SEQUENCE.get_or_init(|| {
        resolve_release_sequence(
            compile_time_release_sequence(),
            std::env::current_exe().ok().as_deref(),
        )
    })
}

fn format_version_badge(version: &str, sequence: Option<u64>, commit: Option<&str>) -> String {
    match (sequence, commit.and_then(|value| value.get(..7))) {
        (Some(sequence), Some(commit)) => format!("v{version} #{sequence} ({commit})"),
        (Some(sequence), None) => format!("v{version} #{sequence}"),
        (None, Some(commit)) => format!("v{version} ({commit})"),
        (None, None) => format!("v{version}"),
    }
}

fn about_window_options(cx: &gpui_kit::App) -> WindowOptions {
    let dimensions = size(px(420.), px(480.));
    let mut titlebar = TitleBar::title_bar_options();
    titlebar.title = Some("关于 NxTools".into());
    WindowOptions {
        titlebar: Some(titlebar),
        window_bounds: Some(WindowBounds::centered(None, dimensions, cx)),
        window_min_size: Some(dimensions),
        kind: WindowKind::Normal,
        is_resizable: false,
        is_minimizable: false,
        ..caption_window_options()
    }
}

fn about_material_window_options(prepare_material: bool, cx: &gpui_kit::App) -> WindowOptions {
    let options = about_window_options(cx);
    WindowOptions {
        show: !prepare_material,
        focus: !prepare_material,
        ..options
    }
}

impl MainWindow {
    pub(super) fn open_about(&mut self, cx: &mut Context<Self>) {
        let id = Uuid::new_v4();
        let start = Instant::now();
        info!(event = "desktop.about.open.start", correlation_id = %id);
        if let Some(handle) = self.about_window
            && cx.windows().contains(&handle)
        {
            self.prepare_about(handle, id, start, false, cx);
            return;
        }

        let downloads = self.downloads.clone();
        let network_policy = self
            .network_settings
            .as_ref()
            .map(|settings| settings.read(cx).network_policy());
        let options = about_material_window_options(self.platform.is_some(), cx);
        let result = cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| {
                let mut view = About::new(id, cx);
                view.downloads = Some(downloads);
                view.network_policy = network_policy;
                view
            });
            About::observe_close(&view, window, cx);
            cx.new(|cx| Root::new(view, window, cx))
        });
        match result {
            Ok(window) => {
                let handle = window.into();
                self.about_window = Some(handle);
                self.prepare_about(handle, id, start, true, cx);
            }
            Err(error) => {
                self.about_window = None;
                let native_code = error
                    .chain()
                    .find_map(|cause| cause.downcast_ref::<std::io::Error>()?.raw_os_error());
                warn!(event = "desktop.about.open.failed", correlation_id = %id, elapsed_ms = start.elapsed().as_millis() as u64, ?native_code);
            }
        }
    }

    fn prepare_about(
        &self,
        handle: gpui_kit::AnyWindowHandle,
        id: Uuid,
        started: Instant,
        first_show: bool,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.entity().downgrade();
        let platform = self.platform.clone();
        cx.defer(move |cx| {
            if !first_show && crate::ui::material::runtime::is_waiting(handle, cx) {
                return;
            }
            let completion = move |result: Result<(), &'static str>, cx: &mut gpui_kit::App| {
                let Some(owner) = owner.upgrade() else { return; };
                if owner.read(cx).about_window != Some(handle) || !cx.windows().contains(&handle) {
                    return;
                }
                match result {
                    Ok(()) => {
                        let _ = handle.update(cx, |_, window, _| window.activate_window());
                        info!(event = "desktop.about.open.ready", correlation_id = %id, elapsed_ms = started.elapsed().as_millis() as u64);
                    }
                    Err(reason) => {
                        if first_show {
                            owner.update(cx, |owner, _| owner.about_window = None);
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                        }
                        warn!(event = "desktop.about.open.failed", correlation_id = %id, reason, elapsed_ms = started.elapsed().as_millis() as u64);
                    }
                }
            };
            if let Some(platform) = platform {
                crate::ui::material::runtime::when_ready(
                    handle, platform,
                    nxtools_protocol::window_material::MaterialSurface::Backdrop,
                    Duration::from_secs(8), completion, cx,
                );
            } else {
                completion(Ok(()), cx);
            }
        });
    }
}

struct About {
    id: Uuid,
    opened: Instant,
    copied: bool,
    copy_timer: Option<Task<()>>,
    licenses: bool,
    animate_page: bool,
    update: UpdateStatus,
    update_task: Option<Task<()>>,
    update_request: Option<Uuid>,
    downloads: Option<gpui_kit::WeakEntity<crate::downloads::DownloadApplication>>,
    network_policy: Option<nxtools_network::NetworkPolicy>,
    closed: bool,
    emblem: Entity<emblem::Emblem>,
}

impl About {
    fn close_window(&mut self, window: &mut Window) {
        info!(event = "desktop.about.close.requested", correlation_id = %self.id,
            source = "caption", window_handle = crate::ui::native_window_handle(window).unwrap_or_default());
        self.retire_update();
        window.remove_window();
    }
}

impl About {
    fn new(id: Uuid, cx: &mut Context<Self>) -> Self {
        Self {
            id,
            opened: Instant::now(),
            copied: false,
            copy_timer: None,
            licenses: false,
            animate_page: false,
            update: UpdateStatus::Idle,
            update_task: None,
            update_request: None,
            downloads: None,
            network_policy: None,
            closed: false,
            emblem: cx.new(|_| emblem::Emblem::default()),
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let id = Uuid::new_v4();
        let start = Instant::now();
        info!(event = "desktop.about.copy.start", correlation_id = %id);
        let sequence = local_release_sequence()
            .map(|value| value.to_string())
            .unwrap_or_else(|| "未记录".into());
        cx.write_to_clipboard(ClipboardItem::new_string(format!(
            "NxTools v{VERSION}\n发布序号: {sequence}\nCommit: {}\n构建架构: {TARGET}\n渲染管线: {RENDERER}\n编译工具链: {COMPILER}",
            COMMIT.unwrap_or("未记录")
        )));
        info!(event = "desktop.about.copy.dispatched", correlation_id = %id, elapsed_ms = start.elapsed().as_millis() as u64);
        self.copied = true;
        let timer = cx.background_executor().timer(Duration::from_secs(2));
        self.copy_timer = Some(cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |view, cx| {
                view.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        if self.closed || self.update_request.is_some() {
            return;
        }
        let id = Uuid::new_v4();
        let started = Instant::now();
        let local_sequence = local_release_sequence();
        let network_snapshot = self
            .network_policy
            .as_ref()
            .and_then(|policy| policy.snapshot().ok())
            .or_else(|| {
                nxtools_network::NetworkPolicy::new(nxtools_core::NetworkSettings::default())
                    .ok()
                    .and_then(|policy| policy.snapshot().ok())
            });
        let proxy_mode = network_snapshot
            .as_ref()
            .map(|snapshot| nxtools_network::proxy_mode_name(snapshot.mode()))
            .unwrap_or("default");
        self.update_request = Some(id);
        self.update = UpdateStatus::Checking;
        info!(
            event = "desktop.about.update.start",
            correlation_id = %id,
            local_version = VERSION,
            local_sequence = ?local_sequence,
            proxy_mode
        );
        let (mut tx, rx) = tokio::sync::oneshot::channel();
        let spawn = std::thread::Builder::new().name("nxtools-update-check".into()).spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime.block_on(async {
                    tokio::select! {
                        _ = tx.closed() => None,
                        status = latest_release(local_sequence, network_snapshot) => Some(status),
                    }
                }),
                Err(error) => Some(ReleaseCheck::status(UpdateStatus::Failed(UpdateFailure::Worker(error.raw_os_error())))),
            };
            if let Some(result) = result {
                info!(
                    event = "desktop.about.update.finished",
                    correlation_id = %id,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    outcome = result.status.outcome(),
                    code = ?result.status.code(),
                    local_sequence = ?local_sequence,
                    remote_sequence = ?result.remote_sequence
                );
                let _ = tx.send(result);
            } else {
                info!(event = "desktop.about.update.cancelled", correlation_id = %id, elapsed_ms = started.elapsed().as_millis() as u64);
            }
        });
        if let Err(error) = spawn {
            let native_code = error.raw_os_error();
            warn!(event = "desktop.about.update.spawn_failed", correlation_id = %id, elapsed_ms = started.elapsed().as_millis() as u64, ?native_code);
            self.update = UpdateStatus::Failed(UpdateFailure::Worker(native_code));
            self.update_request = None;
            cx.notify();
            return;
        }
        self.update = UpdateStatus::Checking;
        let minimum = cx.background_executor().timer(Duration::from_millis(1200));
        self.update_task = Some(cx.spawn(async move |view, cx| {
            minimum.await;
            let result = rx.await.unwrap_or_else(|_| {
                ReleaseCheck::status(UpdateStatus::Failed(UpdateFailure::Worker(None)))
            });
            let _ = view.update(cx, |view, cx| view.receive_update(id, started, result, cx));
        }));
        cx.notify();
    }

    fn show_licenses(&mut self, show: bool, cx: &mut Context<Self>) {
        self.licenses = show;
        self.animate_page = true;
        info!(event = "desktop.about.page.changed", correlation_id = %self.id, licenses = show);
        cx.notify();
    }

    fn overview(&self, palette: Palette, compact: bool, cx: &Context<Self>) -> AnyElement {
        let gap = px(if compact { 10. } else { 16. });
        let version = format_version_badge(VERSION, local_release_sequence(), COMMIT);
        let hint = if self.copied {
            "已复制 ✓"
        } else {
            "复制"
        };
        let pill_border = if self.copied {
            palette.success.opacity(0.40)
        } else {
            palette.border
        };
        let copy = Button::new("about-copy")
            .accessibility_label(format!("{version}：{hint}版本诊断信息"))
            .with_size(Size::Medium)
            .rounded(px(999.))
            .px(px(12.))
            .h(px(30.))
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(palette.card)
                    .foreground(palette.text)
                    .hover(palette.card_hover)
                    .active(palette.card_hover),
            )
            .border_1()
            .border_color(pill_border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(div().font_family(UI_MONO_FONT_FAMILY).child(version))
                    .child(
                        div()
                            .text_color(if self.copied {
                                palette.success
                            } else {
                                palette.muted
                            })
                            .child(hint),
                    ),
            )
            .on_click(cx.listener(|view, _, _, cx| view.copy(cx)));
        let brand = div()
            .flex()
            .flex_col()
            .items_center()
            .flex_none()
            .gap(px(if compact { 4. } else { 10. }))
            .child(self.emblem.clone())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(22.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("NxTools"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(palette.secondary)
                            .child("下载、剪贴板与快速查找，一站即达"),
                    ),
            )
            .child(div().debug_selector(|| "about-version".into()).child(copy));

        let mut metadata = DescriptionList::horizontal()
            .bordered(false)
            .columns(1)
            .label_width(px(84.))
            .small();
        let compiler = COMPILER
            .split_once(" (")
            .map_or(COMPILER, |(version, _)| version);
        for (index, (key, value)) in [
            ("构建架构", TARGET),
            ("渲染管线", RENDERER),
            ("编译工具链", compiler),
        ]
        .into_iter()
        .enumerate()
        {
            let row = |color: Hsla| {
                div()
                    .text_color(color)
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .py(px(4.))
                    .when(index != 2, |this| {
                        this.border_b_1().border_color(palette.border)
                    })
            };
            metadata = metadata.item(
                row(palette.secondary).child(key).into_any_element(),
                row(palette.text)
                    .font_family(UI_MONO_FONT_FAMILY)
                    .font_weight(FontWeight::MEDIUM)
                    .text_right()
                    .child(value)
                    .into_any_element(),
                1,
            );
        }
        let specifications = div()
            .debug_selector(|| "about-specifications".into())
            .w_full()
            .flex_none()
            .p(px(if compact { 12. } else { 16. }))
            .rounded(px(12.))
            .border_1()
            .border_color(palette.border)
            .bg(palette.card)
            .child(metadata);

        let actions = div().debug_selector(|| "about-actions".into()).w_full().flex().gap(px(10.))
            .child(action("about-updates", self.update.button_label(), palette, true, cx)
                .loading(matches!(self.update, UpdateStatus::Checking | UpdateStatus::Submitting))
                .on_click(cx.listener(|view, _, _, cx| view.check_updates(cx))))
            .child(action("about-licenses", "开源许可", palette, false, cx)
                .on_click(cx.listener(|view, _, _, cx| view.show_licenses(true, cx))))
            .child(action("about-github", "GitHub", palette, false, cx)
                .on_click(|_, _, cx| {
                    let id = Uuid::new_v4();
                    let start = Instant::now();
                    info!(event = "desktop.about.github.start", correlation_id = %id);
                    cx.open_url(GITHUB);
                    info!(event = "desktop.about.github.dispatched", correlation_id = %id, elapsed_ms = start.elapsed().as_millis() as u64);
                }));
        let footer = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .child(actions)
            .child(
                div()
                    .debug_selector(|| "about-update-status".into())
                    .w_full()
                    .h(px(18.))
                    .text_center()
                    .text_size(px(11.))
                    .line_height(px(18.))
                    .text_color(if matches!(self.update, UpdateStatus::Current) {
                        palette.success
                    } else {
                        palette.secondary
                    })
                    .children(self.update.message()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(palette.secondary)
                    .child(
                        div()
                            .debug_selector(|| "about-author".into())
                            .font_weight(FontWeight::MEDIUM)
                            .child("作者 @Nuxoul"),
                    )
                    .child("·")
                    .child(
                        div()
                            .debug_selector(|| "about-copyright".into())
                            .child("© 2026 NxTools contributors"),
                    ),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(gap)
            .child(
                div()
                    .id("about-overview-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .min_h(relative(1.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_between()
                            .gap(gap)
                            .child(brand)
                            .child(specifications),
                    ),
            )
            .child(footer)
            .into_any_element()
    }

    fn license_view(&self, palette: Palette, cx: &Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(22.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("开源许可"),
                    )
                    .child(
                        action("about-back", "返回", palette, false, cx)
                            .flex_none()
                            .on_click(cx.listener(|view, _, _, cx| view.show_licenses(false, cx))),
                    ),
            )
            .child(
                div()
                    .id("about-license-list")
                    .debug_selector(|| "about-license-list".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(16.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.card)
                    .children(
                        [
                            ("NxTools", "MIT 或 Apache-2.0"),
                            ("GPUI / GPUI Kit", "Apache-2.0"),
                            ("Google Material Symbols", "Apache-2.0"),
                            ("Sarasa UI SC", "SIL OFL-1.1"),
                            ("Tokio / Serde", "MIT / MIT 或 Apache-2.0"),
                            ("reqwest / image", "MIT 或 Apache-2.0"),
                        ]
                        .map(|(name, license)| {
                            div()
                                .flex()
                                .justify_between()
                                .gap(px(8.))
                                .py(px(8.))
                                .border_b_1()
                                .border_color(palette.border)
                                .text_size(px(12.))
                                .child(name)
                                .child(div().text_color(palette.secondary).child(license))
                        }),
                    )
                    .child(
                        div()
                            .mt(px(12.))
                            .text_size(px(11.))
                            .line_height(px(17.))
                            .text_color(palette.secondary)
                            .child("感谢这些开源项目。以下为 NxTools 随附的许可文本。"),
                    )
                    .children(
                        [
                            include_str!("../../../../../LICENSE-MIT"),
                            include_str!("../../../../../LICENSE-APACHE"),
                            crate::assets::SARASA_FONT_LICENSE,
                        ]
                        .map(|license| {
                            div()
                                .mt(px(12.))
                                .text_size(px(11.))
                                .line_height(px(17.))
                                .text_color(palette.secondary)
                                .child(license)
                        }),
                    ),
            )
            .into_any_element()
    }
}

impl Drop for About {
    fn drop(&mut self) {
        info!(event = "desktop.about.closed", correlation_id = %self.id, elapsed_ms = self.opened.elapsed().as_millis() as u64);
    }
}

impl Render for About {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::new(cx);
        let compact = window.viewport_size().height < px(464.);
        let page = if self.licenses {
            self.license_view(palette, cx)
        } else {
            self.overview(palette, compact, cx)
        };
        let page = if self.animate_page && motion_allowed(cx) {
            let animation_id = if self.licenses {
                "about-licenses-in"
            } else {
                "about-overview-in"
            };
            div()
                .size_full()
                .child(page)
                .with_animation(
                    animation_id,
                    Animation::new(Duration::from_millis(200)),
                    |view, progress| view.opacity(progress),
                )
                .into_any_element()
        } else {
            page
        };
        div()
            .relative()
            .size_full()
            .bg(palette.canvas)
            .text_color(palette.text)
            .child(
                div()
                    .size_full()
                    .px(px(32.))
                    .pt(px(36.))
                    .pb(px(if compact { 20. } else { 32. }))
                    .child(page),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(crate::ui::metrics::TITLEBAR_HEIGHT))
                    .flex()
                    .child(
                        div()
                            .id("about-caption-drag")
                            .h_full()
                            .flex_1()
                            .window_control_area(gpui_kit::WindowControlArea::Drag),
                    )
                    .child(caption_action(
                        "about-close",
                        gpui_kit::component::IconName::WindowClose,
                        "关闭",
                        true,
                        cx.listener(|view, _, window, _| view.close_window(window)),
                    )),
            )
    }
}

fn action(
    id: &'static str,
    label: &'static str,
    palette: Palette,
    primary: bool,
    cx: &Context<About>,
) -> Button {
    let fill = if primary {
        palette.accent_fill
    } else {
        palette.button
    };
    let text = if primary {
        palette.accent_text
    } else {
        palette.button_text
    };
    Button::new(id)
        .label(label)
        .with_size(Size::Medium)
        .flex_1()
        .min_w_0()
        .h(px(32.))
        .px(px(6.))
        .rounded(px(8.))
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(12.))
        .custom(
            ButtonCustomVariant::new(cx)
                .color(fill)
                .foreground(text)
                .hover(if primary {
                    palette.accent_hover
                } else {
                    palette.card_hover
                })
                .active(palette.card_hover),
        )
        .border_1()
        .border_color(if primary {
            palette.accent_border
        } else {
            palette.border
        })
}

#[derive(Clone, Copy)]
struct Palette {
    canvas: Hsla,
    card: Hsla,
    card_hover: Hsla,
    border: Hsla,
    text: Hsla,
    secondary: Hsla,
    muted: Hsla,
    success: Hsla,
    button: Hsla,
    button_text: Hsla,
    accent_fill: Hsla,
    accent_text: Hsla,
    accent_border: Hsla,
    accent_hover: Hsla,
}

impl Palette {
    fn new(cx: &gpui_kit::App) -> Self {
        let colors = &gpui_kit::component::Theme::global(cx).colors;
        Self {
            canvas: colors.background,
            card: colors.group_box,
            card_hover: colors.list_hover,
            border: colors.border,
            text: colors.foreground,
            secondary: colors.tab_foreground,
            muted: colors.muted_foreground,
            success: colors.green,
            button: colors.button,
            button_text: colors.button_foreground,
            accent_fill: colors.accent,
            accent_text: colors.accent_foreground,
            accent_border: colors.primary.opacity(0.25),
            accent_hover: colors.primary.opacity(0.18),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum UpdateFailure {
    Worker(Option<i32>),
    Network,
    Http(u16),
    InvalidRelease,
    InstallerUnavailable,
    Download,
}

#[derive(Clone, Copy)]
enum UpdateStatus {
    Idle,
    Checking,
    Current,
    Newer,
    Submitting,
    Queued,
    Unavailable,
    Failed(UpdateFailure),
}

impl UpdateStatus {
    fn button_label(self) -> &'static str {
        if matches!(self, Self::Checking | Self::Submitting) {
            "检查中"
        } else {
            "检查更新"
        }
    }

    fn message(self) -> Option<&'static str> {
        match self {
            Self::Idle | Self::Checking | Self::Submitting => None,
            Self::Current => Some("已是最新版本"),
            Self::Newer => Some("发现新版本"),
            Self::Queued => Some("安装包已加入下载器"),
            Self::Failed(UpdateFailure::InstallerUnavailable) => Some("新版本暂无适用的安装包"),
            Self::Failed(UpdateFailure::Download) => Some("无法加入下载器，请稍后重试"),
            Self::Unavailable => Some("暂无可查询的公开版本"),
            Self::Failed(_) => Some("无法确认最新版本，请稍后重试"),
        }
    }

    fn outcome(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking => "checking",
            Self::Current => "current",
            Self::Newer => "newer",
            Self::Submitting => "submitting",
            Self::Queued => "queued",
            Self::Unavailable => "unavailable",
            Self::Failed(UpdateFailure::Worker(_)) => "worker",
            Self::Failed(UpdateFailure::Network) => "network",
            Self::Failed(UpdateFailure::Http(_)) => "http",
            Self::Failed(UpdateFailure::InvalidRelease) => "invalid_release",
            Self::Failed(UpdateFailure::InstallerUnavailable) => "installer_unavailable",
            Self::Failed(UpdateFailure::Download) => "download_rejected",
        }
    }

    fn code(self) -> Option<i32> {
        match self {
            Self::Failed(UpdateFailure::Worker(code)) => code,
            Self::Failed(UpdateFailure::Http(code)) => Some(i32::from(code)),
            _ => None,
        }
    }
}

async fn read_bounded_body(
    response: &mut reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, UpdateFailure> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UpdateFailure::Network)? {
        if body.len() + chunk.len() > limit {
            return Err(UpdateFailure::InvalidRelease);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn build_update_client(
    snapshot: Option<&nxtools_network::NetworkOperationSnapshot>,
) -> Result<reqwest::Client, UpdateFailure> {
    let builder = reqwest::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(6))
        .user_agent("NxTools");
    match snapshot {
        Some(snapshot) => snapshot
            .build_client_for_url(builder, LATEST_RELEASE)
            .map_err(|_| UpdateFailure::Network),
        None => builder.build().map_err(|_| UpdateFailure::Network),
    }
}

async fn latest_release(
    local_sequence: Option<u64>,
    network_snapshot: Option<nxtools_network::NetworkOperationSnapshot>,
) -> ReleaseCheck {
    async fn request(
        local_sequence: Option<u64>,
        network_snapshot: Option<nxtools_network::NetworkOperationSnapshot>,
    ) -> Result<ReleaseCheck, UpdateFailure> {
        let client = build_update_client(network_snapshot.as_ref())?;
        let mut response = client
            .get(LATEST_RELEASE)
            .send()
            .await
            .map_err(|_| UpdateFailure::Network)?;
        match response.status() {
            reqwest::StatusCode::NOT_FOUND => {
                return Ok(ReleaseCheck::status(UpdateStatus::Unavailable));
            }
            status if !status.is_success() => return Err(UpdateFailure::Http(status.as_u16())),
            _ => {}
        }
        let body = read_bounded_body(&mut response, 256 * 1024).await?;
        let release: Release =
            serde_json::from_slice(&body).map_err(|_| UpdateFailure::InvalidRelease)?;
        let verification =
            if let Some(url) = verification_asset_url(VERSION, local_sequence, &release)? {
                let mut verification_response = client
                    .get(url)
                    .send()
                    .await
                    .map_err(|_| UpdateFailure::Network)?;
                let status = verification_response.status();
                if !status.is_success() {
                    return Err(UpdateFailure::Http(status.as_u16()));
                }
                let verification_body =
                    read_bounded_body(&mut verification_response, 64 * 1024).await?;
                Some(parse_verification(&verification_body)?)
            } else {
                None
            };
        checked_release(VERSION, local_sequence, TARGET, release, verification)
    }
    request(local_sequence, network_snapshot)
        .await
        .unwrap_or_else(|failure| ReleaseCheck::status(UpdateStatus::Failed(failure)))
}

fn parse_version(tag: &str) -> Option<[u32; 3]> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let parsed = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(parsed)
}

#[cfg(test)]
fn compare_release(current: &str, latest: &str) -> Option<UpdateStatus> {
    Some(match parse_version(current)?.cmp(&parse_version(latest)?) {
        std::cmp::Ordering::Less => UpdateStatus::Newer,
        _ => UpdateStatus::Current,
    })
}

#[cfg(test)]
mod tests;
