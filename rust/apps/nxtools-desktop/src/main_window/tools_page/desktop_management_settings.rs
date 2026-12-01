use super::*;
use crate::tools::desktop_management::{
    self, application::Edit, management::DesktopManagementManager,
};

pub(super) const CARD: ToolCard = ToolCard {
    id: "tool-desktop-management",
    title: "桌面管理",
    summary: "将桌面文件、快捷方式与文件夹收纳至屏幕边缘抽屉",
    description: "将文件、快捷方式与文件夹移入屏幕边缘的收纳筐。停用后保留全部内容。",
    icon: MaterialIcon::Folder,
};

pub(super) fn render_card(
    this: &MainWindow,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> AnyElement {
    let view = cx.entity().downgrade();
    let _ = window.use_keyed_state("desktop-management-card-observer", cx, |_, cx| {
        desktop_management::current(cx).map(|owner| {
            cx.observe(&owner, move |_, _, cx| {
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            })
        })
    });
    let enabled =
        desktop_management::current(cx).is_some_and(|owner| owner.read(cx).settings().enabled);
    let theme = this.theme;
    let toggle = cx.listener(|_, _, _, cx| {
        let owner = desktop_management::current(cx).map(|owner| owner.downgrade());
        cx.defer(move |cx| {
            if let Some(owner) = owner.and_then(|owner| owner.upgrade()) {
                owner.update(cx, |owner, cx| {
                    let mut settings = owner.settings().clone();
                    settings.enabled = !settings.enabled;
                    owner.edit(Edit::Settings(settings), uuid::Uuid::new_v4(), cx);
                });
            }
        });
    });
    let switch_toggle = cx.listener(|_, requested: &bool, _, cx| {
        let requested = *requested;
        let owner = desktop_management::current(cx).map(|owner| owner.downgrade());
        cx.defer(move |cx| {
            if let Some(owner) = owner.and_then(|owner| owner.upgrade()) {
                owner.update(cx, |owner, cx| {
                    let mut settings = owner.settings().clone();
                    settings.enabled = requested;
                    owner.edit(Edit::Settings(settings), uuid::Uuid::new_v4(), cx);
                });
            }
        });
    });
    render_tool_card(
        CARD,
        "桌面管理工具",
        "管理…",
        enabled,
        &this.desktop_tool_focus,
        theme,
        window,
        cx,
        toggle,
        switch_toggle,
    )
}

pub(super) struct DesktopManagementSettingsBody {
    owner: Option<Entity<desktop_management::DesktopManagementApplication>>,
    manager: Option<Entity<DesktopManagementManager>>,
    _subscription: Option<Subscription>,
}
impl DesktopManagementSettingsBody {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let owner = desktop_management::current(cx);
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
            .map(|owner| cx.new(|cx| DesktopManagementManager::new(owner.clone(), cx)));
        if let Some(owner) = owner.as_ref().map(|owner| owner.downgrade()) {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| owner.query_environment(cx));
            });
        }
        Self {
            owner,
            manager,
            _subscription: subscription,
        }
    }
}
impl Render for DesktopManagementSettingsBody {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self
            .owner
            .as_ref()
            .is_some_and(|owner| owner.read(cx).settings().enabled);
        let owner = self.owner.as_ref().map(|owner| owner.downgrade());
        let content = if let Some(manager) = &self.manager {
            manager.clone().into_any_element()
        } else {
            gpui_kit::component::alert::Alert::error(
                "desktop-management-owner-missing",
                "桌面管理尚未准备好，请稍后重新打开。",
            )
            .into_any_element()
        };
        feature_settings_window(
            Theme::active(cx),
            FeatureSettingsWindowSpec {
                ids: FeatureSettingsWindowIds {
                    root: "desktop-management-settings-window",
                    title: "desktop-management-settings-title",
                    description: "desktop-management-settings-description",
                    status: "desktop-management-settings-status",
                    enabled_toggle: "desktop-management-settings-toggle",
                    close: "desktop-management-settings-close",
                    content: "desktop-management-settings-content",
                },
                title: CARD.title.into(),
                description: CARD.description.into(),
                enabled_label: "启用桌面管理".into(),
                enabled,
            },
            move |requested, _, cx| {
                let requested = *requested;
                let owner = owner.clone();
                cx.defer(move |cx| {
                    if let Some(owner) = owner.and_then(|owner| owner.upgrade()) {
                        owner.update(cx, |owner, cx| {
                            let mut settings = owner.settings().clone();
                            settings.enabled = requested;
                            owner.edit(Edit::Settings(settings), uuid::Uuid::new_v4(), cx);
                        });
                    }
                });
            },
            |_, window, _| window.remove_window(),
            content,
        )
    }
}

#[cfg(test)]
mod tests;
