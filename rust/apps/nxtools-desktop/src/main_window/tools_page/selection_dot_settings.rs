use super::*;
use crate::tools::selection_dot::{self, settings_view::SelectionDotSettingsView};

pub(super) const CARD: ToolCard = ToolCard {
    id: "tool-selection-dot",
    title: "滑动小点",
    summary: "划选文本后在插入符右下角出现小点，悬停四向展开智能工具栏",
    description: "识别划词或双击选中的文本，在选区右下角显示不抢焦点的小点；悬停后按屏幕空间自动横向/竖向展开，提供网盘/链接/本地路径/算式/汇率等智能识别、浏览器搜索、复制、下载与快找。",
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
    let enabled = selection_dot::current(cx).is_some_and(|owner| owner.read(cx).settings().enabled);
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
    render_tool_card(
        CARD,
        "滑动小点工具",
        "配置…",
        enabled,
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
