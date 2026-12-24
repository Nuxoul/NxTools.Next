//! In-window zoom keeps the existing reader's activation and dialog focus owner.
use super::*;
use gpui_kit::component::{
    WindowExt as _,
    dialog::{DialogClose, DialogFooter},
};

struct Zoom {
    picture: Loaded,
    zoom: f32,
}

pub(super) fn open(picture: Loaded, title: String, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| Zoom { picture, zoom: 1.0 });
    window.open_dialog(cx, move |dialog, window, cx| {
        let dialog = dialog.bg(crate::theme::overlay_background(cx));
        dialog
            .title(title.clone())
            .width((window.viewport_size().width - px(56.)).min(px(1200.)))
            .keyboard(true)
            .child(view.clone())
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("关闭").outline())),
            )
    });
}

impl Render for Zoom {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = window.viewport_size();
        let width = (f32::from(bounds.width) - 120.).clamp(100., 1136.);
        let height = (f32::from(bounds.height) - 244.).clamp(100., 900.);
        let w = self.picture.width.max(1) as f32;
        let h = self.picture.height.max(1) as f32;
        let ratio = (width / w).min(height / h) * self.zoom;
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(
                        Button::new("markdown-zoom-out")
                            .outline()
                            .label("缩小")
                            .disabled(self.zoom <= 0.25)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = (this.zoom / 1.25).max(0.25);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("markdown-zoom-reset")
                            .outline()
                            .label("适应窗口")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = 1.;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("markdown-zoom-in")
                            .debug_selector(|| "markdown-zoom-in".into())
                            .outline()
                            .label("放大")
                            .disabled(self.zoom >= 8.)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = (this.zoom * 1.25).min(8.);
                                cx.notify();
                            })),
                    )
                    .child(div().text_sm().child(format!("{:.0}%", self.zoom * 100.))),
            )
            .child(
                div()
                    .id("markdown-zoom-pane")
                    .w_full()
                    .h(px(height))
                    .overflow_scroll()
                    .child(
                        div()
                            .w(px(width.max(w * ratio)))
                            .h(px(height.max(h * ratio)))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .debug_selector(|| "markdown-zoom-image".into())
                                    .w(px(w * ratio))
                                    .h(px(h * ratio))
                                    .flex_none()
                                    .child(
                                        img(self.picture.image.clone())
                                            .size_full()
                                            .object_fit(ObjectFit::Contain),
                                    ),
                            ),
                    ),
            )
    }
}
