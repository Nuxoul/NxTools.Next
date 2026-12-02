use super::*;
use crate::tools::blue_light_filter::{self, settings_view::BlueLightFilterSettingsView};

pub(super) const CARD: ToolCard = ToolCard {
    id: "tool-blue-light-filter",
    title: "防蓝光",
    summary: "实时调节屏幕色温，支持定时切换、临时暂停与全屏避让",
    description: "类似 f.lux 的护眼色温调节工具；支持手动滑动色温、按时间段平滑切换、暂停 1 小时与全屏应用自动还原，停用或退出时自动恢复屏幕原色。",
    icon: MaterialIcon::Star,
};

pub(super) fn render_card(
    this: &MainWindow,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> AnyElement {
    let view = cx.entity().downgrade();
    let _ = window.use_keyed_state("blue-light-filter-card-observer", cx, |_, cx| {
        blue_light_filter::current(cx).map(|owner| {
            cx.observe(&owner, move |_, _, cx| {
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            })
        })
    });
    let enabled =
        blue_light_filter::current(cx).is_some_and(|owner| owner.read(cx).settings().enabled);
    let theme = this.theme;
    let toggle = cx.listener(|_, _, _, cx| {
        let owner = blue_light_filter::current(cx).map(|owner| owner.downgrade());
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
        let owner = blue_light_filter::current(cx).map(|owner| owner.downgrade());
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
        "防蓝光工具",
        "配置…",
        enabled,
        &this.blue_light_filter_tool_focus,
        theme,
        window,
        cx,
        toggle,
        switch_toggle,
    )
}

pub(super) struct BlueLightFilterSettingsBody {
    owner: Option<Entity<blue_light_filter::BlueLightFilterApplication>>,
    view: Option<Entity<BlueLightFilterSettingsView>>,
    _subscription: Option<Subscription>,
}

impl BlueLightFilterSettingsBody {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner = blue_light_filter::current(cx);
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
            .map(|owner| cx.new(|cx| BlueLightFilterSettingsView::new(owner.clone(), window, cx)));
        Self {
            owner,
            view,
            _subscription: subscription,
        }
    }
}

impl Render for BlueLightFilterSettingsBody {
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
                "blue-light-filter-owner-missing",
                "防蓝光服务尚未准备好，请稍后重新打开。",
            )
            .into_any_element()
        };
        feature_settings_window(
            Theme::active(cx),
            FeatureSettingsWindowSpec {
                ids: FeatureSettingsWindowIds {
                    root: "blue-light-settings-window",
                    title: "blue-light-settings-title",
                    description: "blue-light-settings-description",
                    status: "blue-light-settings-status",
                    enabled_toggle: "blue-light-settings-toggle",
                    close: "blue-light-settings-close",
                    content: "blue-light-settings-content",
                },
                title: CARD.title.into(),
                description: CARD.description.into(),
                enabled_label: "启用防蓝光".into(),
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
