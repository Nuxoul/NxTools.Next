use super::*;
use nxtools_clipboard::ClipboardCapacityPreview;

const LIMITS: [u32; 8] = [0, 256, 512, 1024, 2048, 4096, 8192, 16384];

#[derive(Default)]
pub(in crate::main_window) struct CapacityEditor {
    draft: Option<u32>,
    request: Option<uuid::Uuid>,
    preview: Option<ClipboardCapacityPreview>,
    failed: bool,
}

fn amount(mib: u32) -> String {
    if mib == 0 {
        "不限".into()
    } else if mib.is_multiple_of(1024) {
        format!("{} GiB", mib / 1024)
    } else {
        format!("{mib} MiB")
    }
}

impl MainWindow {
    fn preview_history_capacity(&mut self, mib: u32, cx: &mut Context<Self>) {
        let Some(application) = self.clipboard.upgrade() else {
            return;
        };
        let worker = application.read(cx).clipboard_worker_handle();
        let request = uuid::Uuid::new_v4();
        let started = std::time::Instant::now();
        self.capacity_editor.request = Some(request);
        self.capacity_editor.failed = false;
        self.capacity_editor.preview = None;
        info!(event = "clipboard.capacity.preview_started", %request, mib);
        cx.notify();
        cx.spawn(async move |owner, cx| {
            let result = worker.preview_capacity(mib).await;
            let _ = owner.update(cx, |main, cx| {
                let editor = &mut main.capacity_editor;
                let current = editor.request == Some(request);
                info!(event = "clipboard.capacity.preview_finished", %request, current,
                    success = result.is_ok(), elapsed_ms = started.elapsed().as_millis() as u64);
                if current {
                    editor.request = None;
                    editor.failed = result.is_err();
                    editor.preview = result.ok();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn render_capacity_limit(
        &self,
        saved: u32,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = &self.capacity_editor;
        let value = editor.draft.unwrap_or(saved);
        let previous = LIMITS.iter().copied().rev().find(|&v| v < value);
        let next = LIMITS.iter().copied().find(|&v| v > value);
        let step = |id: &'static str, label: &'static str, target: Option<u32>, icon: Icon| {
            Button::new(id)
                .small()
                .outline()
                .icon(icon)
                .accessibility_label(label)
                .disabled(busy || target.is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.capacity_editor = CapacityEditor {
                        draft: target,
                        ..Default::default()
                    };
                    cx.notify();
                }))
        };
        let mut row = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(step(
                "clipboard-capacity-minus",
                "减少历史容量上限",
                previous,
                Icon::new(gpui_kit::component::IconName::Minus),
            ))
            .child(
                div()
                    .min_w(px(80.))
                    .text_center()
                    .text_sm()
                    .child(amount(value)),
            )
            .child(step(
                "clipboard-capacity-plus",
                "增加历史容量上限",
                next,
                Icon::new(MaterialIcon::Add),
            ))
            .child(
                Button::new("clipboard-capacity-preview")
                    .small()
                    .outline()
                    .label(if editor.request.is_some() {
                        "计算中…"
                    } else {
                        "预览"
                    })
                    .disabled(busy || editor.request.is_some())
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.preview_history_capacity(value, cx)),
                    ),
            );
        if editor.preview.is_some() {
            row = row.child(
                Button::new("clipboard-capacity-apply")
                    .small()
                    .primary()
                    .label("确认应用")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let Some(plan) = this.capacity_editor.preview.take() else {
                            return;
                        };
                        this.capacity_editor = CapacityEditor::default();
                        let clipboard = this.clipboard.clone();
                        cx.defer(move |cx| {
                            let _ = clipboard.update(cx, |app, cx| app.confirm_capacity(plan, cx));
                        });
                        cx.notify();
                    })),
            );
        }
        if editor.draft.is_some() || editor.preview.is_some() || editor.request.is_some() {
            row = row.child(
                Button::new("clipboard-capacity-cancel")
                    .small()
                    .outline()
                    .label("取消")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.capacity_editor = CapacityEditor::default();
                        cx.notify();
                    })),
            );
        }
        let detail = if let Some(plan) = &editor.preview {
            let over = plan.limit_bytes != 0 && plan.remaining_bytes > plan.limit_bytes;
            format!(
                "有效内容 {:.1} MiB；预计移出 {} 条，保留 {:.1} MiB。{}",
                plan.used_bytes as f64 / 1_048_576.0,
                plan.affected,
                plan.remaining_bytes as f64 / 1_048_576.0,
                if over {
                    "收藏和置顶已超出上限，不会移除。"
                } else {
                    ""
                }
            )
        } else if editor.failed {
            "无法读取历史占用，请稍后重试。".to_owned()
        } else {
            format!(
                "当前上限：{}。按最近使用保留普通记录，收藏和置顶不清理。",
                amount(saved)
            )
        };
        Form::vertical().small().child(Field::new().label("历史容量上限").child(
            div().w_full().flex().flex_col().gap_2().child(row)
                .child(div().text_sm().whitespace_normal().child(detail))
                .child(div().text_xs().whitespace_normal().text_color(self.theme.text_secondary)
                    .child("按文本与去重后的受管附件统计，不含外部原图。超限记录先进入回收状态，保留期后才会释放无引用的附件。"))
        )).into_any_element()
    }
}
