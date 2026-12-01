//! Standalone right-button mouse gestures under Other Tools.
pub(crate) mod application;
pub(crate) mod hud;
pub(crate) mod management;
pub(crate) mod preview;
pub(crate) mod recognizer;

pub(crate) use application::MouseGesturesApplication;
use gpui_kit::{App, Entity, Global};
use nxtools_ipc::PlatformNotification;

struct MouseGesturesGlobal(Entity<MouseGesturesApplication>);
impl Global for MouseGesturesGlobal {}

pub(crate) fn current(cx: &App) -> Option<Entity<MouseGesturesApplication>> {
    cx.try_global::<MouseGesturesGlobal>()
        .map(|global| global.0.clone())
}

pub(crate) fn register(owner: Entity<MouseGesturesApplication>, cx: &mut App) {
    cx.set_global(MouseGesturesGlobal(owner));
}

pub(crate) fn handle(notification: PlatformNotification, cx: &mut App) {
    let Some(owner) = current(cx).map(|owner| owner.downgrade()) else {
        return;
    };
    cx.defer(move |cx| {
        let _ = owner.update(cx, |owner, cx| owner.handle(notification, cx));
    });
}
