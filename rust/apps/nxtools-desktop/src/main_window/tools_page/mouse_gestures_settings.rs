use super::*;
use crate::tools::mouse_gestures::{self, management::MouseGesturesManager};

pub(super) const CARD: ToolCard = ToolCard {
    id: "tool-mouse-gestures",
    title: "鼠标手势",
    summary: "按住鼠标划动触发快捷键与窗口操作，支持分应用覆盖",
    description: "按住鼠标键划动显示实时轨迹并执行快捷键、窗口操作或内置入口；支持按软件独立覆盖或禁用、全屏避让与短按保菜单。",
    icon: MaterialIcon::OpenInFull,
};

pub(super) fn render_card(
    this: &MainWindow,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> AnyElement {
    let view = cx.entity().downgrade();
    let _ = window.use_keyed_state("mouse-gestures-card-observer", cx, |_, cx| {
        mouse_gestures::current(cx).map(|owner| {
            cx.observe(&owner, move |_, _, cx| {
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            })
        })
    });
    let enabled =
        mouse_gestures::current(cx).is_some_and(|owner| owner.read(cx).settings().enabled);
    let theme = this.theme;
    let toggle = cx.listener(|_, _, _, cx| {
        let owner = mouse_gestures::current(cx).map(|owner| owner.downgrade());
        cx.defer(move |cx| {
            if let Some(owner) = owner.and_then(|owner| owner.upgrade()) {
                owner.update(cx, |owner, cx| {
                    let next = !owner.settings().enabled;
                    owner.set_enabled(next, cx);
                });
            }
        });
    });
    let switch_toggle = cx.listener(|_, requested: &bool, _, cx| {
        let requested = *requested;
        let owner = mouse_gestures::current(cx).map(|owner| owner.downgrade());
        cx.defer(move |cx| {
            if let Some(owner) = owner.and_then(|owner| owner.upgrade()) {
                owner.update(cx, |owner, cx| {
                    owner.set_enabled(requested, cx);
                });
            }
        });
    });
    render_tool_card(
        CARD,
        "鼠标手势工具",
        "配置…",
        enabled,
        &this.mouse_gestures_tool_focus,
        theme,
        window,
        cx,
        toggle,
        switch_toggle,
    )
}

pub(super) struct MouseGesturesSettingsBody {
    owner: Option<Entity<mouse_gestures::MouseGesturesApplication>>,
    manager: Option<Entity<MouseGesturesManager>>,
    _subscription: Option<Subscription>,
}

impl MouseGesturesSettingsBody {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let owner = mouse_gestures::current(cx);
        let view = cx.entity().downgrade();
        let subscription = owner.as_ref().map(|owner| {
            cx.observe(owner, move |_, _, cx| {
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            })
        });
        let manager = owner
            .as_ref()
            .map(|owner| cx.new(|cx| MouseGesturesManager::new(owner.clone(), cx)));
        Self {
            owner,
            manager,
            _subscription: subscription,
        }
    }
}

impl Render for MouseGesturesSettingsBody {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self
            .owner
            .as_ref()
            .is_some_and(|owner| owner.read(cx).settings().enabled);
        let owner = self.owner.as_ref().map(|owner| owner.downgrade());
        let close_owner = owner.clone();
        let content = if let Some(manager) = &self.manager {
            manager.clone().into_any_element()
        } else {
            gpui_kit::component::alert::Alert::error(
                "mouse-gestures-owner-missing",
                "鼠标手势尚未准备好，请稍后重新打开。",
            )
            .into_any_element()
        };
        feature_settings_window(
            Theme::active(cx),
            FeatureSettingsWindowSpec {
                ids: FeatureSettingsWindowIds {
                    root: "mouse-gestures-settings-window",
                    title: "mouse-gestures-settings-title",
                    description: "mouse-gestures-settings-description",
                    status: "mouse-gestures-settings-status",
                    enabled_toggle: "mouse-gestures-settings-toggle",
                    close: "mouse-gestures-settings-close",
                    content: "mouse-gestures-settings-content",
                },
                title: CARD.title.into(),
                description: CARD.description.into(),
                enabled_label: "启用鼠标手势".into(),
                enabled,
            },
            move |requested, _, cx| {
                let requested = *requested;
                let owner = owner.clone();
                cx.defer(move |cx| {
                    if let Some(owner) = owner.and_then(|owner| owner.upgrade()) {
                        owner.update(cx, |owner, cx| owner.set_enabled(requested, cx));
                    }
                });
            },
            move |_, window, cx| {
                if let Some(owner) = close_owner.as_ref().and_then(|o| o.upgrade()) {
                    cx.defer(move |cx| {
                        owner.update(cx, |app, cx| {
                            app.set_recording(false, cx);
                            app.cancel_exclusion_window_pick("closed", cx);
                        });
                    });
                }
                window.remove_window();
            },
            content,
        )
    }
}
