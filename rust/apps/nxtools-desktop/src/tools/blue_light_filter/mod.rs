//! Standalone f.lux-inspired blue-light filter under Other Tools.

pub(crate) mod application;
pub(crate) mod schedule;
pub(crate) mod settings_view;

pub(crate) use application::BlueLightFilterApplication;
use gpui_kit::{App, Entity, Global};
use nxtools_ipc::PlatformNotification;

struct BlueLightFilterGlobal(Entity<BlueLightFilterApplication>);
impl Global for BlueLightFilterGlobal {}

pub(crate) fn current(cx: &App) -> Option<Entity<BlueLightFilterApplication>> {
    cx.try_global::<BlueLightFilterGlobal>()
        .map(|global| global.0.clone())
}

pub(crate) fn register(owner: Entity<BlueLightFilterApplication>, cx: &mut App) {
    cx.set_global(BlueLightFilterGlobal(owner));
}

pub(crate) fn handle(notification: PlatformNotification, cx: &mut App) {
    let Some(owner) = current(cx).map(|owner| owner.downgrade()) else {
        return;
    };
    cx.defer(move |cx| {
        let _ = owner.update(cx, |owner, cx| owner.handle(notification, cx));
    });
}
