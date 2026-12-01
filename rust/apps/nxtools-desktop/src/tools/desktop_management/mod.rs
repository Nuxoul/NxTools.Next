//! Real user-owned basket directories and their desktop interaction owner.
pub(crate) mod application;
pub(crate) mod management;
mod placement;
mod storage;
mod view;

pub(crate) use application::DesktopManagementApplication;
use gpui_kit::{App, Entity, Global};
use nxtools_ipc::PlatformNotification;

struct DesktopManagementGlobal(Entity<DesktopManagementApplication>);
impl Global for DesktopManagementGlobal {}
pub(crate) fn current(cx: &App) -> Option<Entity<DesktopManagementApplication>> {
    cx.try_global::<DesktopManagementGlobal>()
        .map(|global| global.0.clone())
}
pub(crate) fn register(owner: Entity<DesktopManagementApplication>, cx: &mut App) {
    cx.set_global(DesktopManagementGlobal(owner));
}
pub(crate) fn handle(notification: PlatformNotification, cx: &mut App) {
    let Some(owner) = current(cx).map(|owner| owner.downgrade()) else {
        return;
    };
    cx.defer(move |cx| {
        let _ = owner.update(cx, |owner, cx| owner.handle(notification, cx));
    });
}
