//! Standalone Selection Dot (`滑动小点`) floating toolbar under Other Tools.

pub(crate) mod application;
pub(crate) mod placement;
pub(crate) mod settings_view;
#[cfg(test)]
mod tests;
pub(crate) mod translate;
pub(crate) mod view;

pub(crate) use application::SelectionDotApplication;
use gpui_kit::{App, Entity, Global};
use nxtools_ipc::PlatformNotification;

struct SelectionDotGlobal(Entity<SelectionDotApplication>);
impl Global for SelectionDotGlobal {}

pub(crate) fn current(cx: &App) -> Option<Entity<SelectionDotApplication>> {
    cx.try_global::<SelectionDotGlobal>()
        .map(|global| global.0.clone())
}

pub(crate) fn register(owner: Entity<SelectionDotApplication>, cx: &mut App) {
    cx.set_global(SelectionDotGlobal(owner));
}

pub(crate) fn handle(notification: PlatformNotification, cx: &mut App) {
    let Some(owner) = current(cx).map(|owner| owner.downgrade()) else {
        return;
    };
    cx.defer(move |cx| {
        let _ = owner.update(cx, |owner, cx| owner.handle(notification, cx));
    });
}
