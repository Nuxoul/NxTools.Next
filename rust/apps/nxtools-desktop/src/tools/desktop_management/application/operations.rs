use super::*;
use nxtools_protocol::desktop_management::{
    DesktopDeleteItemsCommand, DesktopDeleteItemsReply, DesktopItemActionOutcome,
    DesktopMoveIdentity, DesktopMoveItemOutcome, DesktopMoveOutcome, DesktopMoveReply,
    DesktopRenameItemCommand, DesktopRenameItemReply, valid_desktop_item_name,
};
use nxtools_protocol::{BeginFileDragCommand, OpenShellTargetCommand, ShellOpenAction};
use std::{collections::BTreeMap, path::Path};

pub(super) enum PendingItemAction {
    Rename {
        command: DesktopRenameItemCommand,
        basket: Uuid,
        old_name: String,
        started: Instant,
    },
    Delete {
        command: DesktopDeleteItemsCommand,
        basket: Uuid,
        started: Instant,
    },
}

impl PendingItemAction {
    fn operation_id(&self) -> Uuid {
        match self {
            Self::Rename { command, .. } => command.operation_id,
            Self::Delete { command, .. } => command.operation_id,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct OriginUpdate {
    pub basket: Uuid,
    pub add: Vec<(String, PathBuf)>,
    pub remove: Vec<String>,
}

pub(super) struct RestorePlan {
    pub basket: Uuid,
    pub source_hwnd: i64,
    pub remaining: VecDeque<(PathBuf, Vec<PathBuf>)>,
}

pub(super) struct Drag {
    pub token: Uuid,
    pub source: Uuid,
    pub paths: Vec<PathBuf>,
    pub order: Vec<String>,
    pub finished: bool,
    pub admitted: bool,
}
pub(crate) struct PreparedItemDrag {
    pub token: Uuid,
    pub command: PlatformCommand,
    drag: Drag,
}

impl DesktopManagementApplication {
    pub(crate) fn pick_directory(
        &mut self,
        id: Uuid,
        source_hwnd: i64,
        current: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || source_hwnd == 0 {
            self.directory_selection = Some((id, None));
            self.fail("请等待当前操作完成再选择目录。", cx);
            return;
        }
        self.picker_receipt = Some(id);
        self.directory_selection = None;
        if self
            .platform
            .send_command_with_id(
                PlatformCommand::PickDirectory(nxtools_protocol::PickDirectoryCommand {
                    source_window_handle: source_hwnd,
                    source_process_id: std::process::id(),
                    current_directory: storage::shell_path_string(&current),
                    title: "选择独立收纳根目录".into(),
                }),
                id,
            )
            .is_err()
        {
            self.picker_receipt = None;
            self.directory_selection = Some((id, None));
            self.fail("Windows 平台未连接或繁忙，无法打开目录选择器。", cx);
            self.flush_pending_metadata_edits(cx);
        }
        cx.notify();
    }
    pub(crate) fn collect(
        &mut self,
        basket: Uuid,
        paths: Vec<PathBuf>,
        source_hwnd: i64,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.enabled {
            self.fail("请先启用桌面管理再移入项目。", cx);
            return;
        }
        let Some(target) = self.settings.baskets.iter().find(|item| item.id == basket) else {
            return;
        };
        let destination = target.directory.clone();
        self.begin_move(paths, destination, source_hwnd, None, cx);
    }

    fn begin_move(
        &mut self,
        paths: Vec<PathBuf>,
        destination: PathBuf,
        source_hwnd: i64,
        restore: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        if self.pending_move.is_some() || self.restore_scan.is_some() || self.editing.is_some() {
            self.fail("请等待当前文件操作或配置保存完成。", cx);
            return;
        }
        if source_hwnd == 0 || !self.platform.is_connected() {
            self.fail("Windows 平台未连接，无法开始移动。", cx);
            return;
        }
        let id = Uuid::new_v4();
        self.generation += 1;
        let command = DesktopMoveCommand {
            version: 1,
            operation_id: id,
            session_id: self.session,
            generation: self.generation,
            source_window_handle: source_hwnd,
            source_process_id: std::process::id(),
            paths: paths
                .iter()
                .map(|path| storage::shell_path_string(path))
                .collect(),
            destination_directory: storage::shell_path_string(&destination),
        };
        self.pending_move = Some(command.clone());
        if restore.is_some() {
            self.suppress_desktop_shortcuts(&paths);
        } else if let Some(env) = self.environment.as_ref() {
            let is_desktop_dest =
                storage::same_path(&destination, std::path::Path::new(&env.desktop_directory))
                    || env
                        .public_desktop_directory
                        .as_deref()
                        .is_some_and(|pub_dir| {
                            storage::same_path(&destination, std::path::Path::new(pub_dir))
                        });
            if is_desktop_dest {
                self.suppress_desktop_shortcuts(&paths);
            }
        }
        self.move_dispatched = false;
        self.move_cancelled = false;
        self.move_restore = restore;
        self.move_started = Some(std::time::Instant::now());
        self.error = None;
        self.progress = None;
        self.cancel_drawer_content_exits(cx);
        tracing::info!(event="desktop_management.intent.accepted",correlation_id=%id,item_count=paths.len(),"desktop file move admitted");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let valid = cx.background_executor().spawn(async move { storage::validate_move(&paths, &destination) }).await;
            let _ = this.update(cx, |owner, cx| {
                if owner.pending_move.as_ref().is_none_or(|pending| pending.operation_id != id) { return; }
                if owner.move_cancelled {
                    owner.finish_move_error("移动已取消，未提交文件操作。", cx);
                    return;
                }
                if valid.is_err() {
                    owner.finish_move_error("无法移动：请检查路径是否存在，且不要移入原目录或所选文件夹内部。", cx);
                    return;
                }
                if owner.platform.send_command_with_id_correlated(
                    PlatformCommand::DesktopManagement(DesktopManagementCommand::Move(command)), id, id,
                ).is_err() {
                    owner.finish_move_error("移动未提交，Windows 平台未连接或繁忙。", cx);
                    return;
                }
                owner.move_dispatched = true;
                tracing::info!(event="desktop_management.move.started",correlation_id=%id,"desktop file move dispatched");
            });
        }).detach();
    }

    pub(crate) fn cancel_move(&mut self, cx: &mut Context<Self>) {
        let Some(command) = self.pending_move.as_ref() else {
            return;
        };
        if !self.move_dispatched {
            self.move_cancelled = true;
            return;
        }
        let identity = DesktopMoveIdentity {
            version: command.version,
            operation_id: command.operation_id,
            session_id: command.session_id,
            generation: command.generation,
        };
        if self
            .platform
            .send_command_correlated(
                PlatformCommand::DesktopManagement(DesktopManagementCommand::Cancel(identity)),
                command.operation_id,
            )
            .is_err()
        {
            self.fail("取消请求未送达，文件操作状态仍以实际完成结果为准。", cx);
        }
    }

    pub(crate) fn restore(&mut self, basket: Uuid, source_hwnd: i64, cx: &mut Context<Self>) {
        if self.busy() {
            self.fail("请等待当前操作完成。", cx);
            return;
        }
        let Some(environment) = &self.environment else {
            self.fail("尚未取得实际桌面目录，请等待 Windows 平台连接。", cx);
            return;
        };
        let desktop =
            storage::strip_windows_verbatim_prefix(Path::new(&environment.desktop_directory));
        let Some(item) = self.settings.baskets.iter().find(|item| item.id == basket) else {
            return;
        };
        let directory = item.directory.clone();
        let origins = item.item_origins.clone();
        let token = Uuid::new_v4();
        self.restore_scan = Some(token);
        self.cancel_drawer_content_exits(cx);
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut scan = storage::DirectoryScan::open(&directory)?;
                    let mut entries = Vec::new();
                    loop {
                        let batch = scan.next_batch()?;
                        if batch.is_empty() {
                            break;
                        }
                        entries.extend(batch);
                    }
                    Ok::<_, std::io::Error>(plan_restore_batches(
                        entries, &directory, &origins, &desktop,
                    ))
                })
                .await;
            let _ = this.update(cx, |owner, cx| {
                if owner.restore_scan != Some(token) {
                    return;
                }
                owner.restore_scan = None;
                if !owner.settings.baskets.iter().any(|item| item.id == basket) {
                    owner.flush_pending_metadata_edits(cx);
                    return;
                }
                match result {
                    Ok(batches) if batches.is_empty() => {
                        owner.edit(Edit::RemoveEmpty(basket), token, cx)
                    }
                    Ok(mut batches) => {
                        let (destination, paths) = batches.pop_front().expect("nonempty batches");
                        owner.restore_plan = Some(RestorePlan {
                            basket,
                            source_hwnd,
                            remaining: batches,
                        });
                        owner.begin_move(paths, destination, source_hwnd, Some(basket), cx);
                    }
                    Err(_) => {
                        owner.fail("无法读取收纳目录，收纳筐已保留。", cx);
                        owner.flush_pending_metadata_edits(cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn open(&mut self, path: PathBuf, action: ShellOpenAction, cx: &mut Context<Self>) {
        self.open_target(path, action, None, cx);
    }

    pub(crate) fn open_from_drawer(
        &mut self,
        basket: Uuid,
        path: PathBuf,
        action: ShellOpenAction,
        cx: &mut Context<Self>,
    ) {
        self.open_target(path, action, Some(basket), cx);
    }

    pub(crate) fn rename_item_from_drawer(
        &mut self,
        basket: Uuid,
        path: PathBuf,
        new_name: String,
        source_hwnd: i64,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.busy() {
            self.fail("请等待当前文件操作或配置保存完成。", cx);
            return false;
        }
        let trimmed = new_name.trim().to_owned();
        if !valid_desktop_item_name(&trimmed) {
            self.fail(
                "名称无效：不能包含 \\ / : * ? \" < > | 等非法字符或保留名。",
                cx,
            );
            return false;
        }
        let Some(old_name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
        else {
            self.fail("无法识别要重命名的项目。", cx);
            return false;
        };
        if old_name == trimmed {
            self.error = None;
            cx.notify();
            return true;
        }
        if source_hwnd == 0 || !self.platform.is_connected() {
            self.fail("Windows 平台未连接，无法重命名。", cx);
            return false;
        }
        let operation_id = Uuid::new_v4();
        let command = DesktopRenameItemCommand {
            version: 1,
            operation_id,
            source_window_handle: source_hwnd,
            source_process_id: std::process::id(),
            path: storage::shell_path_string(&path),
            new_name: trimmed,
        };
        if !command.is_valid() {
            self.fail("重命名参数无效。", cx);
            return false;
        }
        if self
            .platform
            .send_command_with_id_correlated(
                PlatformCommand::DesktopManagement(DesktopManagementCommand::RenameItem(
                    command.clone(),
                )),
                operation_id,
                operation_id,
            )
            .is_err()
        {
            self.fail("Windows 平台未连接或繁忙，无法重命名。", cx);
            return false;
        }
        self.item_action_receipt = Some(PendingItemAction::Rename {
            command,
            basket,
            old_name,
            started: Instant::now(),
        });
        self.error = None;
        self.cancel_drawer_content_exits(cx);
        tracing::info!(
            event = "desktop_management.item_rename.started",
            correlation_id = %operation_id,
            basket_id = %basket,
            "desktop basket item rename dispatched"
        );
        cx.notify();
        true
    }

    pub(crate) fn delete_items_from_drawer(
        &mut self,
        basket: Uuid,
        paths: Vec<PathBuf>,
        source_hwnd: i64,
        cx: &mut Context<Self>,
    ) -> bool {
        if paths.is_empty() {
            return false;
        }
        if self.busy() {
            self.fail("请等待当前文件操作或配置保存完成。", cx);
            return false;
        }
        if source_hwnd == 0 || !self.platform.is_connected() {
            self.fail("Windows 平台未连接，无法删除项目。", cx);
            return false;
        }
        let operation_id = Uuid::new_v4();
        let command = DesktopDeleteItemsCommand {
            version: 1,
            operation_id,
            source_window_handle: source_hwnd,
            source_process_id: std::process::id(),
            paths: paths
                .iter()
                .map(|path| storage::shell_path_string(path))
                .collect(),
            recycle: true,
        };
        if !command.is_valid() {
            self.fail("删除参数无效或选中数量过多。", cx);
            return false;
        }
        if self
            .platform
            .send_command_with_id_correlated(
                PlatformCommand::DesktopManagement(DesktopManagementCommand::DeleteItems(
                    command.clone(),
                )),
                operation_id,
                operation_id,
            )
            .is_err()
        {
            self.fail("Windows 平台未连接或繁忙，无法删除项目。", cx);
            return false;
        }
        let count = command.paths.len();
        self.item_action_receipt = Some(PendingItemAction::Delete {
            command,
            basket,
            started: Instant::now(),
        });
        self.error = None;
        self.cancel_drawer_content_exits(cx);
        tracing::info!(
            event = "desktop_management.item_delete.started",
            correlation_id = %operation_id,
            basket_id = %basket,
            item_count = count,
            "desktop basket item delete dispatched"
        );
        cx.notify();
        true
    }

    pub(super) fn item_action_result(
        &mut self,
        id: Uuid,
        result: &nxtools_protocol::PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .item_action_receipt
            .as_ref()
            .is_none_or(|pending| pending.operation_id() != id)
        {
            return false;
        }
        let pending = self
            .item_action_receipt
            .take()
            .expect("matched item action receipt");
        match pending {
            PendingItemAction::Rename {
                command,
                basket,
                old_name,
                started,
            } => {
                let reply = result
                    .success
                    .then(|| {
                        result.data.as_deref().and_then(|data| {
                            serde_json::from_str::<DesktopRenameItemReply>(data).ok()
                        })
                    })
                    .flatten()
                    .filter(|reply| reply.is_for(&command));
                let Some(reply) = reply else {
                    tracing::warn!(
                        event = "desktop_management.item_rename.failed",
                        correlation_id = %id,
                        elapsed_ms = started.elapsed().as_millis(),
                        native_error_code = ?result.native_error_code,
                        "desktop basket item rename transport failed"
                    );
                    self.fail("重命名未能完成，请重试。", cx);
                    self.refresh(basket, cx);
                    self.flush_pending_metadata_edits(cx);
                    self.resume_drawer_retracts(cx);
                    return true;
                };
                tracing::info!(
                    event = "desktop_management.item_rename.completed",
                    correlation_id = %id,
                    outcome = ?reply.outcome,
                    native_error_code = ?reply.native_error_code,
                    elapsed_ms = started.elapsed().as_millis(),
                    "desktop basket item rename returned"
                );
                match reply.outcome {
                    DesktopItemActionOutcome::Completed => {
                        self.error = None;
                        let new_name = command.new_name;
                        self.edit(
                            Edit::ItemRenamed {
                                basket,
                                old_name,
                                new_name,
                            },
                            Uuid::new_v4(),
                            cx,
                        );
                        self.refresh(basket, cx);
                    }
                    DesktopItemActionOutcome::AlreadyExists => {
                        self.fail("重命名失败：已存在同名文件或文件夹。", cx);
                    }
                    DesktopItemActionOutcome::Locked => {
                        self.fail("重命名失败：文件正在被其他程序占用。", cx);
                    }
                    DesktopItemActionOutcome::AccessDenied => {
                        self.fail("重命名失败：没有足够权限修改该项目。", cx);
                    }
                    DesktopItemActionOutcome::NotFound => {
                        self.fail("重命名失败：原项目已不存在。", cx);
                        self.refresh(basket, cx);
                    }
                    DesktopItemActionOutcome::InvalidName => {
                        self.fail("重命名失败：文件名不符合 Windows 命名规则。", cx);
                    }
                    DesktopItemActionOutcome::Cancelled => {}
                    DesktopItemActionOutcome::Partial | DesktopItemActionOutcome::Failed => {
                        self.fail("重命名失败，请检查文件状态后重试。", cx);
                        self.refresh(basket, cx);
                    }
                }
            }
            PendingItemAction::Delete {
                command,
                basket,
                started,
            } => {
                let reply = result
                    .success
                    .then(|| {
                        result.data.as_deref().and_then(|data| {
                            serde_json::from_str::<DesktopDeleteItemsReply>(data).ok()
                        })
                    })
                    .flatten()
                    .filter(|reply| reply.is_for(&command));
                let Some(reply) = reply else {
                    tracing::warn!(
                        event = "desktop_management.item_delete.failed",
                        correlation_id = %id,
                        elapsed_ms = started.elapsed().as_millis(),
                        native_error_code = ?result.native_error_code,
                        "desktop basket item delete transport failed"
                    );
                    self.fail("删除未能完成，请重试。", cx);
                    self.refresh(basket, cx);
                    self.flush_pending_metadata_edits(cx);
                    self.resume_drawer_retracts(cx);
                    return true;
                };
                tracing::info!(
                    event = "desktop_management.item_delete.completed",
                    correlation_id = %id,
                    outcome = ?reply.outcome,
                    deleted_count = reply.deleted_count,
                    failed_count = reply.failed_count,
                    native_error_code = ?reply.native_error_code,
                    elapsed_ms = started.elapsed().as_millis(),
                    "desktop basket item delete returned"
                );
                match reply.outcome {
                    DesktopItemActionOutcome::Completed => {
                        self.error = None;
                    }
                    DesktopItemActionOutcome::Partial => {
                        self.fail(
                            &format!(
                                "已移入回收站 {} 项，仍有 {} 项未能删除。",
                                reply.deleted_count, reply.failed_count
                            ),
                            cx,
                        );
                    }
                    DesktopItemActionOutcome::Locked => {
                        self.fail("删除失败：文件正在被其他程序占用。", cx);
                    }
                    DesktopItemActionOutcome::AccessDenied => {
                        self.fail("删除失败：没有足够权限删除该项目。", cx);
                    }
                    DesktopItemActionOutcome::NotFound => {
                        self.error = None;
                    }
                    DesktopItemActionOutcome::Cancelled => {}
                    DesktopItemActionOutcome::AlreadyExists
                    | DesktopItemActionOutcome::InvalidName
                    | DesktopItemActionOutcome::Failed => {
                        self.fail("删除失败：无法移入回收站，请检查权限或文件占用。", cx);
                    }
                }
                self.refresh(basket, cx);
            }
        }
        self.flush_pending_metadata_edits(cx);
        self.resume_drawer_retracts(cx);
        cx.notify();
        true
    }

    fn open_target(
        &mut self,
        path: PathBuf,
        action: ShellOpenAction,
        collapse_basket: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        if self.shell_receipt.is_some() {
            self.fail("请等待 Windows 打开操作完成。", cx);
            return;
        }
        match self
            .platform
            .send_command(PlatformCommand::OpenShellTarget(OpenShellTargetCommand {
                target: storage::shell_path_string(&path),
                action,
            })) {
            Ok(id) => {
                self.shell_receipt = Some((id, collapse_basket));
                self.error = None;
            }
            Err(_) => self.fail("Windows 平台未连接或繁忙，无法打开项目。", cx),
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn begin_drag(
        &mut self,
        source: Uuid,
        paths: Vec<PathBuf>,
        source_hwnd: i64,
        cx: &mut Context<Self>,
    ) {
        let Some(prepared) = self.prepare_item_drag(source, paths, source_hwnd) else {
            return;
        };
        if self
            .platform
            .send_command_with_id_correlated(
                prepared.command.clone(),
                prepared.token,
                prepared.token,
            )
            .is_ok()
        {
            self.adopt_item_drag(prepared, cx);
        } else {
            self.fail("拖出未启动，Windows 平台未连接或繁忙。", cx);
        }
    }

    pub(crate) fn prepare_item_drag(
        &self,
        source: Uuid,
        paths: Vec<PathBuf>,
        source_hwnd: i64,
    ) -> Option<PreparedItemDrag> {
        if !self.settings.enabled
            || self.busy()
            || self.tab_drag.is_some()
            || paths.is_empty()
            || source_hwnd == 0
            || !self.platform.is_connected()
        {
            return None;
        }
        let basket = self
            .settings
            .baskets
            .iter()
            .find(|basket| basket.id == source)?;
        if paths.iter().any(|path| {
            path.parent()
                .is_none_or(|parent| !storage::same_path(parent, &basket.directory))
        }) {
            return None;
        }
        let token = Uuid::new_v4();
        let strings: Vec<String> = paths
            .iter()
            .map(|path| storage::shell_path_string(path))
            .collect();
        let order = self
            .snapshots
            .get(&source)
            .map(|snapshot| storage::reconcile_order(&basket.order, &snapshot.entries))
            .unwrap_or_else(|| basket.order.clone());
        Some(PreparedItemDrag {
            token,
            command: PlatformCommand::BeginFileDrag(BeginFileDragCommand {
                path: strings[0].clone(),
                source_window_handle: source_hwnd,
                paths: strings,
                prefer_move: true,
            }),
            drag: Drag {
                token,
                source,
                paths,
                order,
                finished: false,
                admitted: false,
            },
        })
    }

    pub(crate) fn adopt_item_drag(&mut self, prepared: PreparedItemDrag, cx: &mut Context<Self>) {
        let source = prepared.drag.source;
        self.suppress_desktop_shortcuts(&prepared.drag.paths);
        self.drag = Some(prepared.drag);
        self.cancel_drawer_content_exits(cx);
        tracing::info!(event="desktop_management.drag.started",correlation_id=%prepared.token,basket_id=%source,"desktop item drag dispatched");
        cx.notify();
    }

    /// Capture only while the offer belongs to the active native gesture. Deferred
    /// drop intents may consume its receipt after the native loop has returned.
    pub(crate) fn drag_token(&self, paths: &[PathBuf]) -> Option<Uuid> {
        self.drag
            .as_ref()
            .filter(|drag| !drag.finished && !drag.admitted && drag.paths == paths)
            .map(|drag| drag.token)
    }

    pub(crate) fn drop_paths(
        &mut self,
        target: Uuid,
        paths: Vec<PathBuf>,
        before: Option<String>,
        token: Option<Uuid>,
        source_hwnd: i64,
        cx: &mut Context<Self>,
    ) {
        let Some(token) = token else {
            self.collect(target, paths, source_hwnd, cx);
            return;
        };
        let Some(drag) = self
            .drag
            .as_mut()
            .filter(|drag| drag.token == token && drag.paths == paths && !drag.admitted)
        else {
            return;
        };
        drag.admitted = true;
        let source = drag.source;
        if source == target {
            if !self
                .settings
                .baskets
                .iter()
                .any(|basket| basket.id == target)
            {
                return;
            }
            let mut order = drag.order.clone();
            let selected: Vec<_> = paths
                .iter()
                .filter_map(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .collect();
            order.retain(|name| !selected.contains(name));
            let index = before
                .and_then(|name| order.iter().position(|item| item == &name))
                .unwrap_or(order.len());
            order.splice(index..index, selected);
            self.edit(
                Edit::Order {
                    basket: target,
                    names: order,
                },
                token,
                cx,
            );
        } else {
            // This is the one application-owned move for the in-app drop. The
            // original OLE terminal only triggers a rescan, never source deletion.
            self.collect(target, paths, source_hwnd, cx);
        }
    }

    pub(super) fn finish_drag(&mut self, id: Uuid, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self
            .drag
            .as_mut()
            .filter(|drag| drag.token == id && !drag.finished)
        else {
            return false;
        };
        drag.finished = true;
        let source = drag.source;
        let dragged_paths = drag.paths.clone();
        self.suppress_desktop_shortcuts(&dragged_paths);
        tracing::info!(event="desktop_management.drag.completed",correlation_id=%id,basket_id=%source,"desktop native drag returned");
        self.refresh(source, cx);
        self.resume_drawer_retracts(cx);
        self.pump_dirty_shortcut_sync(cx);
        cx.notify();
        true
    }

    pub(super) fn move_result(
        &mut self,
        id: Uuid,
        result: &nxtools_protocol::PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(command) = self
            .pending_move
            .as_ref()
            .filter(|command| command.operation_id == id)
        else {
            return false;
        };
        if !result.success {
            self.finish_move_error(
                "Windows 未能开始移动，原项目保留。请检查路径、批次大小或平台状态。",
                cx,
            );
            return true;
        }
        let Some(reply) = result
            .data
            .as_deref()
            .and_then(|data| serde_json::from_str::<DesktopMoveReply>(data).ok())
        else {
            self.fail("移动回执不完整，正在等待可确认的实际完成状态。", cx);
            return true;
        };
        if !reply.is_for(command) {
            return true;
        }
        if reply.items.len() != command.paths.len()
            || command.paths.iter().any(|source| {
                reply
                    .items
                    .iter()
                    .filter(|item| &item.source == source)
                    .count()
                    != 1
            })
        {
            self.fail("移动回执缺少项目，正在等待可确认的实际完成状态。", cx);
            return true;
        }
        let paths: Vec<PathBuf> = command.paths.iter().map(PathBuf::from).collect();
        let destination = PathBuf::from(&command.destination_directory);
        let affected: Vec<_> = self
            .settings
            .baskets
            .iter()
            .filter(|basket| {
                storage::same_path(&basket.directory, &destination)
                    || paths.iter().any(|path| {
                        path.parent()
                            .is_some_and(|parent| storage::same_path(parent, &basket.directory))
                    })
            })
            .map(|basket| basket.id)
            .collect();
        let restore = self.move_restore.take();
        let origin_updates = if restore.is_none()
            && matches!(
                reply.outcome,
                DesktopMoveOutcome::Moved | DesktopMoveOutcome::Partial
            ) {
            collect_origin_updates(&self.settings.baskets, &destination, &reply)
        } else {
            Vec::new()
        };
        self.pending_move = None;
        self.progress = None;
        let (error, toast) = match reply.outcome {
            DesktopMoveOutcome::Moved => (None, None),
            DesktopMoveOutcome::Partial => {
                let message = "部分项目已移动；未完成项目仍在原处，两个目录中的内容均已保留。";
                (
                    Some(message.to_owned()),
                    Some((
                        crate::notifications::NotificationLevel::Error,
                        message.to_owned(),
                    )),
                )
            }
            DesktopMoveOutcome::Skipped => {
                let message = "目标目录已存在同名项目，已跳过并保留原项目。";
                (
                    Some(message.to_owned()),
                    Some((
                        crate::notifications::NotificationLevel::Info,
                        message.to_owned(),
                    )),
                )
            }
            DesktopMoveOutcome::Cancelled => {
                let message = "移动已取消；已经完成的项目保留在目标目录。";
                (
                    Some(message.to_owned()),
                    Some((
                        crate::notifications::NotificationLevel::Info,
                        message.to_owned(),
                    )),
                )
            }
            DesktopMoveOutcome::Failed => {
                let message = move_failure_message(reply.native_error_code);
                (
                    Some(message.clone()),
                    Some((crate::notifications::NotificationLevel::Error, message)),
                )
            }
        };
        self.error = error;
        if let Some((level, message)) = toast {
            self.notify_toast("desktop-management-move", level, message, cx);
        }
        tracing::info!(event="desktop_management.move.completed",correlation_id=%id,outcome=?reply.outcome,native_error_code=?reply.native_error_code,elapsed_ms=self.move_started.take().map(|started| started.elapsed().as_millis()),"desktop file move returned");
        for basket in affected {
            self.refresh(basket, cx);
        }
        if let Some(basket) = restore {
            if reply.outcome == DesktopMoveOutcome::Moved {
                let next_batch = self
                    .restore_plan
                    .as_mut()
                    .filter(|plan| plan.basket == basket)
                    .and_then(|plan| {
                        let source_hwnd = plan.source_hwnd;
                        plan.remaining
                            .pop_front()
                            .map(|(dest, paths)| (dest, paths, source_hwnd))
                    });
                if let Some((next_dest, next_paths, source_hwnd)) = next_batch {
                    self.begin_move(next_paths, next_dest, source_hwnd, Some(basket), cx);
                    cx.notify();
                    return true;
                }
                self.restore_plan = None;
                self.edit(Edit::RemoveEmpty(basket), Uuid::new_v4(), cx);
            } else {
                self.restore_plan = None;
            }
        } else if !origin_updates.is_empty() {
            self.edit(Edit::RecordOrigins(origin_updates), Uuid::new_v4(), cx);
        }
        self.flush_pending_metadata_edits(cx);
        self.resume_drawer_retracts(cx);
        self.pump_dirty_shortcut_sync(cx);
        cx.notify();
        true
    }

    fn finish_move_error(&mut self, message: &str, cx: &mut Context<Self>) {
        if let Some(command) = self.pending_move.take() {
            tracing::warn!(event="desktop_management.move.failed",correlation_id=%command.operation_id,elapsed_ms=self.move_started.take().map(|started| started.elapsed().as_millis()),"desktop file move was not submitted");
        }
        self.move_restore = None;
        self.restore_plan = None;
        self.progress = None;
        self.fail(message, cx);
        self.flush_pending_metadata_edits(cx);
        self.resume_drawer_retracts(cx);
    }
}

fn collect_origin_updates(
    baskets: &[DesktopBasket],
    destination: &Path,
    reply: &DesktopMoveReply,
) -> Vec<OriginUpdate> {
    let dest_basket = baskets
        .iter()
        .find(|basket| storage::same_path(&basket.directory, destination));
    let mut per_basket: Vec<OriginUpdate> = Vec::new();
    let entry_for = |updates: &mut Vec<OriginUpdate>, basket_id: Uuid| -> usize {
        if let Some(pos) = updates.iter().position(|u| u.basket == basket_id) {
            pos
        } else {
            updates.push(OriginUpdate {
                basket: basket_id,
                add: Vec::new(),
                remove: Vec::new(),
            });
            updates.len() - 1
        }
    };

    for item in &reply.items {
        if item.outcome != DesktopMoveItemOutcome::Moved {
            continue;
        }
        let source_path = storage::strip_windows_verbatim_prefix(Path::new(&item.source));
        let Some(source_name) = source_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        let dest_name = item
            .destination
            .as_deref()
            .and_then(|dest| {
                storage::strip_windows_verbatim_prefix(Path::new(dest))
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| source_name.clone());
        let Some(source_parent) = source_path.parent().map(Path::to_path_buf) else {
            continue;
        };
        let src_basket = baskets
            .iter()
            .find(|basket| storage::same_path(&basket.directory, &source_parent));

        match (src_basket, dest_basket) {
            (Some(src), Some(dst)) if src.id != dst.id => {
                // Basket-to-basket transfer: preserve the original external source folder
                // rather than pointing at the intermediate basket's GUID folder.
                let inherited = src
                    .item_origins
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(&source_name))
                    .map(|(_, origin)| origin.clone());
                let src_idx = entry_for(&mut per_basket, src.id);
                per_basket[src_idx].remove.push(source_name);
                if let Some(origin) = inherited
                    && origin.is_absolute()
                    && !storage::same_path(&origin, &dst.directory)
                {
                    let dst_idx = entry_for(&mut per_basket, dst.id);
                    per_basket[dst_idx].add.push((dest_name, origin));
                }
            }
            (None, Some(dst)) => {
                if source_parent.is_absolute()
                    && !storage::same_path(&source_parent, &dst.directory)
                {
                    let dst_idx = entry_for(&mut per_basket, dst.id);
                    per_basket[dst_idx].add.push((dest_name, source_parent));
                }
            }
            (Some(src), None) => {
                let src_idx = entry_for(&mut per_basket, src.id);
                per_basket[src_idx].remove.push(source_name);
            }
            _ => {}
        }
    }
    per_basket.retain(|update| !update.add.is_empty() || !update.remove.is_empty());
    per_basket
}

fn plan_restore_batches(
    mut entries: Vec<storage::Entry>,
    basket_directory: &Path,
    origins: &BTreeMap<String, PathBuf>,
    desktop_fallback: &Path,
) -> VecDeque<(PathBuf, Vec<PathBuf>)> {
    entries.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    let mut non_desktop: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    let mut desktop_items: Vec<PathBuf> = Vec::new();

    for entry in entries {
        let recorded = origins
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(&entry.name))
            .map(|(_, path)| storage::strip_windows_verbatim_prefix(path));
        let clean_entry = storage::strip_windows_verbatim_prefix(&entry.path);
        let destination = recorded
            .filter(|origin| {
                origin.is_absolute()
                    && origin.is_dir()
                    && !storage::same_path(origin, basket_directory)
                    && !is_same_or_descendant(origin, &clean_entry)
            })
            .unwrap_or_else(|| desktop_fallback.to_path_buf());

        if storage::same_path(&destination, desktop_fallback) {
            desktop_items.push(entry.path);
        } else if let Some((_, group)) = non_desktop
            .iter_mut()
            .find(|(dest, _)| storage::same_path(dest, &destination))
        {
            group.push(entry.path);
        } else {
            non_desktop.push((destination, vec![entry.path]));
        }
    }

    let mut batches: VecDeque<(PathBuf, Vec<PathBuf>)> = non_desktop.into();
    if !desktop_items.is_empty() {
        batches.push_back((desktop_fallback.to_path_buf(), desktop_items));
    }
    batches
}

fn is_same_or_descendant(candidate: &Path, ancestor: &Path) -> bool {
    let candidate = storage::strip_windows_verbatim_prefix(candidate);
    let ancestor = storage::strip_windows_verbatim_prefix(ancestor);
    let mut current: Option<&Path> = Some(&candidate);
    while let Some(path) = current {
        if storage::same_path(path, &ancestor) {
            return true;
        }
        current = path.parent();
    }
    false
}

fn move_failure_message(native_error_code: Option<i32>) -> String {
    match native_error_code {
        Some(-2147024891) => {
            "移动未完成：没有足够权限访问原项目或目标目录（例如公共桌面快捷方式可能需要管理员权限）。"
                .into()
        }
        Some(-2147024864) => "移动未完成：文件正在被其他程序占用，请关闭后重试。".into(),
        Some(-2147024784) => "移动未完成：目标磁盘空间不足。".into(),
        _ => "移动未完成，请检查访问权限、占用或磁盘空间后重试。".into(),
    }
}
