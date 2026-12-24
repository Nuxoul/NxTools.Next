use super::*;
use crate::tools::selection_dot::{self, settings_view::SelectionDotSettingsView};

pub(super) const CARD: ToolCard = ToolCard {
    id: "tool-selection-dot",
    title: "滑动小点",
    summary: "划选文本后弹出自适应工具栏，支持免费翻译、离线解码、智能识别与快找",
    description: "识别划词、双击或快捷键选中的文本，在选区右下角显示不抢焦点的小点；悬停四向展开，支持免费多引擎翻译、自定义快捷动作、编码解码、.md 直开 Markdown 阅读器、网盘/链接/算式/汇率识别、搜索与快找。",
    icon: MaterialIcon::ManageSearch,
};

pub(super) fn render_card(
    this: &MainWindow,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> AnyElement {
    let view = cx.entity().downgrade();
    let _ = window.use_keyed_state("selection-dot-card-observer", cx, |_, cx| {
        selection_dot::current(cx).map(|owner| {
            cx.observe(&owner, move |_, _, cx| {
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            })
        })
    });
    let (enabled, paused_minutes) = selection_dot::current(cx)
        .map(|owner| {
            let app = owner.read(cx);
            (app.settings().enabled, app.paused_remaining_minutes())
        })
        .unwrap_or((false, None));
    let theme = this.theme;
    let switch_toggle = cx.listener(|_, requested: &bool, _, cx| {
        let requested = *requested;
        let owner = selection_dot::current(cx).map(|owner| owner.downgrade());
        cx.defer(move |cx| {
            if let Some(owner) = owner.and_then(|owner| owner.upgrade()) {
                owner.update(cx, |owner, cx| {
                    owner.set_enabled(requested, cx);
                });
            }
        });
    });
    let card = if let Some(mins) = paused_minutes {
        ToolCard {
            summary: if mins > 30 {
                "当前已临时暂停（剩余超过 30 分钟），点击配置可立即恢复"
            } else {
                "当前已临时暂停（30 分钟内自动恢复），点击配置可立即恢复"
            },
            ..CARD
        }
    } else {
        CARD
    };
    render_tool_card(
        card,
        "滑动小点工具",
        "配置…",
        enabled && paused_minutes.is_none(),
        &this.selection_dot_tool_focus,
        theme,
        window,
        cx,
        switch_toggle,
    )
}

pub(super) struct SelectionDotSettingsBody {
    owner: Option<Entity<selection_dot::SelectionDotApplication>>,
    view: Option<Entity<SelectionDotSettingsView>>,
    _subscription: Option<Subscription>,
}

impl SelectionDotSettingsBody {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner = selection_dot::current(cx);
        let self_view = cx.entity().downgrade();
        let subscription = owner.as_ref().map(|owner| {
            cx.observe(owner, move |_, _, cx| {
                let self_view = self_view.clone();
                cx.defer(move |cx| {
                    let _ = self_view.update(cx, |_, cx| cx.notify());
                });
            })
        });
        let view = owner
            .as_ref()
            .map(|owner| cx.new(|cx| SelectionDotSettingsView::new(owner.clone(), window, cx)));
        Self {
            owner,
            view,
            _subscription: subscription,
        }
    }
}

impl Render for SelectionDotSettingsBody {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self
            .owner
            .as_ref()
            .is_some_and(|owner| owner.read(cx).settings().enabled);
        let owner = self.owner.as_ref().map(|owner| owner.downgrade());
        let content = if let Some(view) = &self.view {
            view.clone().into_any_element()
        } else {
            gpui_kit::component::alert::Alert::error(
                "selection-dot-owner-missing",
                "滑动小点服务尚未准备好，请稍后重新打开。",
            )
            .into_any_element()
        };
        feature_settings_window(
            Theme::active(cx),
            FeatureSettingsWindowSpec {
                ids: FeatureSettingsWindowIds {
                    root: "selection-dot-settings-window",
                    title: "selection-dot-settings-title",
                    description: "selection-dot-settings-description",
                    status: "selection-dot-settings-status",
                    enabled_toggle: "selection-dot-settings-toggle",
                    close: "selection-dot-settings-close",
                    content: "selection-dot-settings-content",
                },
                title: CARD.title.into(),
                description: CARD.description.into(),
                enabled_label: "启用滑动小点".into(),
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
            |_, window, _| window.remove_window(),
            content,
        )
    }
}
