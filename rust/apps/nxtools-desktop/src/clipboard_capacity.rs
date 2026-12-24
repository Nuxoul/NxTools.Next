use super::*;
use nxtools_clipboard::ClipboardCapacityPreview;

impl ClipboardApplication {
    pub(crate) fn confirm_capacity(
        &mut self,
        plan: ClipboardCapacityPreview,
        cx: &mut Context<Self>,
    ) {
        const ID: &str = "clipboard-capacity";
        const TITLE: &str = "历史容量上限";
        if self.clipboard_management_busy() {
            self.notify_info(ID, TITLE, "剪贴板数据操作进行中，请稍后重新预览。", cx);
            return;
        }
        self.management_operation_active = true;
        let worker = self.history_worker.clone();
        let config_path = self.config_path.clone();
        let limit = (plan.limit_bytes >> 20) as u32;
        let count = plan.affected;
        let correlation_id = uuid::Uuid::new_v4();
        let started = std::time::Instant::now();
        tracing::info!(event = "clipboard.capacity.save_started", %correlation_id, limit, count);
        cx.notify();
        cx.spawn(async move |owner, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { worker.save_capacity(config_path, plan) })
                .await;
            let _ = owner.update(cx, |app, cx| {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                tracing::info!(event = "clipboard.capacity.save_finished", %correlation_id,
                    saved = result.is_ok(), applied = matches!(&result, Ok(true)), elapsed_ms);
                match result {
                    Ok(applied) => {
                        app.config.clipboard.capacity_mib = limit;
                        if !applied {
                            app.notify_error(
                                ID,
                                TITLE,
                                "上限已保存，本次清理失败。下次维护时将重试。",
                                cx,
                            );
                        } else if limit == 0 {
                            app.notify_success(
                                ID,
                                TITLE,
                                "已关闭容量限制，仍按条数和天数保留。",
                                cx,
                            );
                        } else {
                            app.notify_success(
                                ID,
                                TITLE,
                                format!(
                                    "上限已设为 {limit} MiB，已将 {count} 条记录移入回收状态。"
                                ),
                                cx,
                            );
                        }
                    }
                    Err(message) => app.notify_error(ID, TITLE, message, cx),
                }
                app.finish_clipboard_management_operation(cx);
            });
        })
        .detach();
    }
}
