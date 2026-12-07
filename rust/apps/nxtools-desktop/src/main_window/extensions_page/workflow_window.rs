use super::workflow_editor::{EditorEvent, EditorRunRequest, WorkflowEditor};
use crate::extensions::{
    ExtensionApplication,
    workflow_trials::{TrialEvent, TrialHandle},
};
use crate::ui::components::titlebar::{
    CaptionCapabilities, caption_window_options, controlled_titlebar,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, Global, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Subscription, WeakEntity, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use nxtools_extensions::{DeclarativeAction, InstalledPackage};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Default)]
struct ActiveWindows(HashMap<(String, String), (AnyWindowHandle, Uuid)>);
impl Global for ActiveWindows {}

fn current(package_id: &str, handler_id: &str, cx: &App) -> Option<(AnyWindowHandle, Uuid)> {
    cx.try_global::<ActiveWindows>()
        .and_then(|active| {
            active
                .0
                .get(&(package_id.to_owned(), handler_id.to_owned()))
                .copied()
        })
        .filter(|(handle, _)| cx.windows().contains(handle))
}

pub(super) fn options(prepare_material: bool, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(800.)), cx)),
        window_min_size: Some(size(px(1040.), px(640.))),
        is_resizable: true,
        is_minimizable: true,
        show: !prepare_material,
        focus: !prepare_material,
        ..caption_window_options()
    }
}

pub(super) fn open_from_template(
    application: Entity<ExtensionApplication>,
    template: nxtools_extensions::Handler,
    name: String,
    description: String,
    cx: &mut App,
) -> anyhow::Result<AnyWindowHandle> {
    open_target(
        application,
        None,
        None,
        Some(super::workflow_editor::StarterSeed {
            handler: template,
            name,
            description,
        }),
        cx,
    )
}

pub(in crate::main_window) fn open(
    application: Entity<ExtensionApplication>,
    package: Option<InstalledPackage>,
    cx: &mut App,
) -> anyhow::Result<AnyWindowHandle> {
    let handler_id = if let Some(package) = &package {
        let handlers = package
            .manifest
            .handlers
            .iter()
            .filter(|handler| matches!(handler.action, DeclarativeAction::Workflow { .. }))
            .collect::<Vec<_>>();
        let [handler] = handlers.as_slice() else {
            anyhow::bail!("workflow editor requires an explicit handler target");
        };
        Some(handler.id.clone())
    } else {
        None
    };
    open_target(application, package, handler_id, None, cx)
}

pub(in crate::main_window) fn open_for_handler(
    application: Entity<ExtensionApplication>,
    package: InstalledPackage,
    handler_id: String,
    cx: &mut App,
) -> anyhow::Result<AnyWindowHandle> {
    anyhow::ensure!(
        package.manifest.runtime.is_none()
            && package
                .manifest
                .handlers
                .iter()
                .any(|handler| handler.id == handler_id
                    && matches!(handler.action, DeclarativeAction::Workflow { .. })),
        "workflow editor target is unavailable"
    );
    open_target(application, Some(package), Some(handler_id), None, cx)
}

fn open_target(
    application: Entity<ExtensionApplication>,
    package: Option<InstalledPackage>,
    handler_id: Option<String>,
    starter: Option<super::workflow_editor::StarterSeed>,
    cx: &mut App,
) -> anyhow::Result<AnyWindowHandle> {
    let target = package
        .as_ref()
        .zip(handler_id.as_ref())
        .map(|(package, handler)| (package.manifest.id.clone(), handler.clone()));
    if let Some((handle, correlation)) = target
        .as_ref()
        .and_then(|(package, handler)| current(package, handler, cx))
    {
        tracing::info!(event = "extensions.workflow.window.reused", correlation_id = %correlation);
        if !crate::ui::material::runtime::is_waiting(handle, cx) {
            handle.update(cx, |_, window, _| window.activate_window())?;
        }
        return Ok(handle);
    }
    let correlation = Uuid::new_v4();
    let started = Instant::now();
    tracing::info!(event = "extensions.workflow.window.started", correlation_id = %correlation);
    let platform = application.read(cx).window_platform();
    let handle = cx.open_window(options(platform.is_some(), cx), move |window, cx| {
        window.set_window_title("功能编辑器 — NxTools");
        let surface = cx.new(|cx| {
            Surface::new(
                application,
                package,
                handler_id,
                starter,
                correlation,
                window,
                cx,
            )
        });
        let editor = surface.read(cx).editor.downgrade();
        window.on_window_should_close(cx, move |window, cx| native_close_requested(editor.clone(), window, cx));
        cx.new(|cx| gpui_kit::base::Root::new(surface, window, cx))
    }).inspect_err(|error| {
        let native_code = error.chain().find_map(|cause| cause.downcast_ref::<std::io::Error>()?.raw_os_error());
        tracing::warn!(event = "extensions.workflow.window.failed", correlation_id = %correlation, reason = "create", ?native_code, elapsed_ms = started.elapsed().as_millis() as u64);
    })?;
    let handle = AnyWindowHandle::from(handle);
    let view = editor(handle, cx)?;
    let target = (
        view.read(cx).package_id().to_owned(),
        view.read(cx).handler_id().to_owned(),
    );
    let mut active = cx
        .try_global::<ActiveWindows>()
        .map(|active| active.0.clone())
        .unwrap_or_default();
    active.retain(|_, (handle, _)| cx.windows().contains(handle));
    active.insert(target, (handle, correlation));
    cx.set_global(ActiveWindows(active));
    cx.defer(move |cx| {
        let finish = move |result: Result<(), &'static str>, cx: &mut App| {
            if !cx.windows().contains(&handle) { return; }
            match result {
                Ok(()) => {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                    tracing::info!(event = "extensions.workflow.window.ready", correlation_id = %correlation, elapsed_ms = started.elapsed().as_millis() as u64);
                }
                Err(reason) => {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                    tracing::warn!(event = "extensions.workflow.window.failed", correlation_id = %correlation, reason, elapsed_ms = started.elapsed().as_millis() as u64);
                }
            }
        };
        if let Some(platform) = platform {
            crate::ui::material::runtime::when_ready(handle, platform, nxtools_protocol::window_material::MaterialSurface::Backdrop, Duration::from_secs(8), finish, cx);
        } else {
            finish(Ok(()), cx);
        }
    });
    Ok(handle)
}

pub(super) fn native_close_requested(
    editor: WeakEntity<WorkflowEditor>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    request_close(editor, window, cx);
    false
}

fn request_close(editor: WeakEntity<WorkflowEditor>, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let _ = editor.update(cx, |editor, cx| editor.request_close(window, cx));
    });
}

pub(in crate::main_window) fn editor(
    handle: AnyWindowHandle,
    cx: &mut App,
) -> anyhow::Result<Entity<WorkflowEditor>> {
    handle.update(cx, |root, _, cx| {
        let root = root
            .downcast::<gpui_kit::base::Root>()
            .map_err(|_| anyhow::anyhow!("workflow window root unavailable"))?;
        let surface = root
            .read(cx)
            .view()
            .clone()
            .downcast::<Surface>()
            .map_err(|_| anyhow::anyhow!("workflow window surface unavailable"))?;
        Ok(surface.read(cx).editor.clone())
    })?
}

struct Surface {
    editor: Entity<WorkflowEditor>,
    correlation: Uuid,
    _events: Subscription,
}
impl Surface {
    fn new(
        application: Entity<ExtensionApplication>,
        package: Option<InstalledPackage>,
        handler_id: Option<String>,
        starter: Option<super::workflow_editor::StarterSeed>,
        correlation: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            WorkflowEditor::new_with_seed(
                application.clone(),
                package,
                handler_id,
                starter,
                window,
                cx,
            )
        });
        let events = cx.subscribe_in(
            &editor,
            window,
            move |_, editor, event: &EditorEvent, window, cx| match event {
                EditorEvent::Close => {
                    window.defer(cx, |window, _| window.remove_window());
                }
                EditorEvent::Run(request) => {
                    let application = application.clone();
                    let editor = editor.downgrade();
                    let request = request.clone();
                    cx.defer(move |cx| start_trial(application, editor, request, cx));
                }
                EditorEvent::ActivateCandidate { item, revision } => {
                    let application = application.clone();
                    let editor = editor.downgrade();
                    let item = item.clone();
                    let revision = *revision;
                    cx.defer(move |cx| activate_candidate(application, editor, item, revision, cx));
                }
            },
        );
        Self {
            editor,
            correlation,
            _events: events,
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        tracing::info!(event = "extensions.workflow.window.closed", correlation_id = %self.correlation);
    }
}
impl Render for Surface {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = self.editor.downgrade();
        div()
            .id("workflow-window")
            .debug_selector(|| "workflow-window".into())
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(controlled_titlebar(
                "workflow-window-caption",
                "workflow-window-close",
                "功能编辑器 — NxTools",
                CaptionCapabilities::RESIZABLE,
                move |_, window, cx| request_close(owner.clone(), window, cx),
            ))
            .child(div().flex_1().min_h_0().child(self.editor.clone()))
    }
}

fn start_trial(
    application: Entity<ExtensionApplication>,
    editor: WeakEntity<WorkflowEditor>,
    request: EditorRunRequest,
    cx: &mut App,
) {
    let Some(current_editor) = editor.upgrade() else {
        return;
    };
    let package_id = current_editor.read(cx).package_id().to_owned();
    let expected_hash = current_editor.read(cx).expected_hash().map(str::to_owned);
    let base = expected_hash.as_ref().and_then(|expected| {
        application
            .read(cx)
            .packages
            .packages
            .iter()
            .find(|package| package.manifest.id == package_id && package.content_hash == *expected)
            .cloned()
    });
    let result = if expected_hash.is_some() && base.is_none() {
        Err("流程已变更，请重新打开编辑器")
    } else {
        application.update(cx, |app, cx| {
            app.start_workflow_trial_typed(
                request.definition,
                request.input,
                request.revision,
                base,
                cx,
            )
        })
    };
    match result {
        Ok(TrialHandle { cancel, events }) => {
            let _ = editor.update(cx, |editor, cx| editor.begin_run(cancel, cx));
            cx.spawn(async move |cx| {
                let mut finished = false;
                while let Ok(event) = events.recv().await {
                    let terminal = matches!(&event, TrialEvent::Finished(_));
                    let updated = editor.update(cx, |editor, cx| match event {
                        TrialEvent::Step(progress) => editor.update_step(progress, cx),
                        TrialEvent::Finished(result) => editor.finish_run(*result, cx),
                    });
                    finished |= terminal;
                    if terminal || updated.is_err() {
                        break;
                    }
                }
                if !finished {
                    let _ = editor.update(cx, |editor, cx| {
                        editor.reject_run("试运行通道已关闭，请重新测试".into(), cx)
                    });
                }
            })
            .detach();
        }
        Err(reason) => {
            let _ = editor.update(cx, |editor, cx| editor.reject_run(reason.into(), cx));
        }
    }
}

pub(super) fn candidate_action(
    effect: nxtools_extensions::ExtensionEffect,
) -> Option<nxtools_extensions::workflow::WorkflowAction> {
    use nxtools_extensions::{
        ExtensionEffect as E,
        workflow::{TextBinding, WorkflowAction as A},
    };
    let text = |value| TextBinding::Literal { value };
    Some(match effect {
        E::Open { target } => A::Open {
            target: text(target),
        },
        E::Copy { text: value } => A::Copy { text: text(value) },
        E::Program {
            executable,
            arguments,
            working_directory,
        } => A::Program {
            executable: text(executable),
            arguments,
            working_directory,
        },
        E::Query { .. } | E::Invoke { .. } => return None,
    })
}

pub(super) fn activate_candidate(
    application: Entity<ExtensionApplication>,
    editor: WeakEntity<WorkflowEditor>,
    item: nxtools_extensions::ProviderItem,
    revision: u64,
    cx: &mut App,
) {
    let Some(current) = editor.upgrade() else {
        return;
    };
    if !current.read(cx).accepts_candidate(&item, revision) {
        return;
    }
    if let Some(expected) = current.read(cx).expected_hash() {
        let package_id = current.read(cx).package_id();
        if !application
            .read(cx)
            .packages
            .packages
            .iter()
            .any(|package| package.manifest.id == package_id && package.content_hash == expected)
        {
            return;
        }
    }
    if let nxtools_extensions::ExtensionEffect::Query { text } = &item.action {
        let (cancel, cancellation) = tokio::sync::watch::channel(false);
        if !current.update(cx, |view, cx| {
            view.begin_candidate_query(&item, revision, cancel, cx)
        }) {
            return;
        }
        let (reply, response) = async_channel::bounded(1);
        application.update(cx, |app, cx| {
            app.set_workflow_trial_query(text.clone(), cancellation, reply, cx)
        });
        cx.spawn(async move |cx| {
            let success = response.recv().await.is_ok_and(|reply| reply.success);
            let _ = editor.update(cx, |view, cx| {
                view.finish_candidate_query(revision, success, cx)
            });
        })
        .detach();
    } else if let Some(action) = candidate_action(item.action.clone()) {
        current.update(cx, |view, cx| {
            view.request_candidate_action(item, revision, action, cx)
        });
    }
}
