use super::storage;
use gpui_kit::Context;
use nxtools_core::{
    AppConfig, DesktopBasket, DesktopBasketLayout, DesktopEdge, DesktopManagementSettings,
};
use nxtools_ipc::{PlatformBridge, PlatformNotification};
use nxtools_protocol::desktop_management::{
    DesktopEnvironment, DesktopManagementCommand, DesktopMoveCommand, DesktopMoveProgress,
};
use nxtools_protocol::{PlatformCommand, PlatformEvent};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    rc::Rc,
    time::Instant,
};
use uuid::Uuid;

mod icons;
mod presentation;
mod shortcut_sync;
pub(super) use presentation::{DRAWER_ENTER_DURATION_MS, DRAWER_EXIT_DURATION_MS};

pub(super) mod operations;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PreferencePatch {
    pub layout: Option<DesktopBasketLayout>,
    pub edge: Option<DesktopEdge>,
    pub panel_size: Option<(f32, f32)>,
    pub panel_opacity: Option<u8>,
    pub auto_collapse_on_outside_click: Option<bool>,
    pub auto_collapse_on_open: Option<bool>,
}

impl PreferencePatch {
    fn affects_placement(&self) -> bool {
        self.edge.is_some() || self.panel_size.is_some()
    }

    fn merge(&mut self, next: Self) {
        if next.layout.is_some() {
            self.layout = next.layout;
        }
        if next.edge.is_some() {
            self.edge = next.edge;
        }
        if next.panel_size.is_some() {
            self.panel_size = next.panel_size;
        }
        if next.panel_opacity.is_some() {
            self.panel_opacity = next.panel_opacity;
        }
        if next.auto_collapse_on_outside_click.is_some() {
            self.auto_collapse_on_outside_click = next.auto_collapse_on_outside_click;
        }
        if next.auto_collapse_on_open.is_some() {
            self.auto_collapse_on_open = next.auto_collapse_on_open;
        }
    }
}

pub(super) enum PendingMetadataEdit {
    RecordOrigins(Vec<operations::OriginUpdate>),
    ItemRenamed {
        basket: Uuid,
        old_name: String,
        new_name: String,
    },
}

pub(crate) enum Edit {
    Settings(DesktopManagementSettings),
    Create {
        name: String,
        root: PathBuf,
        display_device_name: String,
    },
    Rename {
        basket: Uuid,
        name: String,
    },
    Unregister(Uuid),
    RemoveEmpty(Uuid),
    Order {
        basket: Uuid,
        names: Vec<String>,
    },
    Placement {
        basket: Uuid,
        placement: super::placement::SavedPlacement,
    },
    Resize {
        basket: Uuid,
        panel_width: f32,
        panel_height: f32,
        anchor: Option<f64>,
    },
    Preferences {
        basket: Uuid,
        patch: PreferencePatch,
    },
    SetAutoSyncShortcuts(bool),
    RecordOrigins(Vec<operations::OriginUpdate>),
    ItemRenamed {
        basket: Uuid,
        old_name: String,
        new_name: String,
    },
}
#[derive(Default)]
pub(crate) struct Snapshot {
    pub entries: Vec<storage::Entry>,
    pub(super) staging: Vec<storage::Entry>,
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub generation: u64,
}
pub(crate) struct DesktopManagementApplication {
    pub(super) platform: Rc<PlatformBridge>,
    pub(super) settings: DesktopManagementSettings,
    config_path: PathBuf,
    excluded: Vec<PathBuf>,
    pub(super) environment: Option<DesktopEnvironment>,
    pub(super) snapshots: HashMap<Uuid, Snapshot>,
    pub(super) error: Option<String>,
    pub(super) last_edit: Option<(Uuid, bool)>,
    pub(super) pending_move: Option<DesktopMoveCommand>,
    editing: Option<Uuid>,
    editing_preferences: Option<DesktopManagementSettings>,
    queued_preferences: Vec<(Uuid, PreferencePatch)>,
    pending_metadata_edits: VecDeque<PendingMetadataEdit>,
    listing_active: Option<(Uuid, u64)>,
    listing_queue: VecDeque<Uuid>,
    environment_receipt: Option<Uuid>,
    shell_receipt: Option<(Uuid, Option<Uuid>)>,
    picker_receipt: Option<Uuid>,
    item_action_receipt: Option<operations::PendingItemAction>,
    environment_dirty: bool,
    pub(super) directory_selection: Option<(Uuid, Option<PathBuf>)>,
    session: Uuid,
    generation: u64,
    move_restore: Option<Uuid>,
    restore_plan: Option<operations::RestorePlan>,
    move_started: Option<Instant>,
    restore_scan: Option<Uuid>,
    move_dispatched: bool,
    move_cancelled: bool,
    drag: Option<operations::Drag>,
    pub(super) progress: Option<DesktopMoveProgress>,
    icons: icons::DrawerIcons,
    surfaces: HashMap<Uuid, presentation::DrawerSurface>,
    drawer_openings: HashMap<Uuid, Uuid>,
    drawer_bounds_active: Option<Uuid>,
    drawer_bounds_queue: VecDeque<(Uuid, Uuid)>,
    tab_drag: Option<presentation::TabDrag>,
    shortcut_sync: shortcut_sync::ShortcutSyncState,
}
impl DesktopManagementApplication {
    pub(crate) fn new(
        platform: Rc<PlatformBridge>,
        config: AppConfig,
        config_path: PathBuf,
        excluded: Vec<PathBuf>,
    ) -> Self {
        Self {
            platform,
            settings: config.desktop_management,
            config_path,
            excluded,
            environment: None,
            snapshots: HashMap::new(),
            error: None,
            last_edit: None,
            pending_move: None,
            editing: None,
            editing_preferences: None,
            queued_preferences: Vec::new(),
            pending_metadata_edits: VecDeque::new(),
            listing_active: None,
            listing_queue: VecDeque::new(),
            environment_receipt: None,
            shell_receipt: None,
            picker_receipt: None,
            item_action_receipt: None,
            environment_dirty: false,
            directory_selection: None,
            session: Uuid::new_v4(),
            generation: 1,
            move_restore: None,
            restore_plan: None,
            move_started: None,
            move_dispatched: false,
            move_cancelled: false,
            restore_scan: None,
            drag: None,
            progress: None,
            icons: icons::DrawerIcons::default(),
            surfaces: HashMap::new(),
            drawer_openings: HashMap::new(),
            drawer_bounds_active: None,
            drawer_bounds_queue: VecDeque::new(),
            tab_drag: None,
            shortcut_sync: shortcut_sync::ShortcutSyncState::default(),
        }
    }
    pub(crate) fn settings(&self) -> &DesktopManagementSettings {
        &self.settings
    }
    pub(crate) fn environment(&self) -> Option<&DesktopEnvironment> {
        self.environment.as_ref()
    }
    pub(crate) fn snapshots(&self) -> &HashMap<Uuid, Snapshot> {
        &self.snapshots
    }
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub(crate) fn last_edit(&self) -> Option<(Uuid, bool)> {
        self.last_edit
    }
    pub(crate) fn file_operation_busy(&self) -> bool {
        self.pending_move.is_some()
            || self.restore_scan.is_some()
            || self.restore_plan.is_some()
            || self.tab_drag.is_some()
            || self.picker_receipt.is_some()
            || self.item_action_receipt.is_some()
            || self.drag.as_ref().is_some_and(|drag| !drag.finished)
    }
    pub(crate) fn busy(&self) -> bool {
        self.editing.is_some() || self.file_operation_busy()
    }
    pub(crate) fn start(&mut self, cx: &mut Context<Self>) {
        self.query_environment(cx);
        let ids: Vec<_> = self
            .settings
            .baskets
            .iter()
            .map(|basket| basket.id)
            .collect();
        for id in ids {
            self.refresh(id, cx);
        }
    }
    pub(crate) fn query_environment(&mut self, cx: &mut Context<Self>) {
        if self.environment_receipt.is_some() {
            self.environment_dirty = true;
            return;
        }
        if !self.platform.is_connected() {
            return;
        }
        match self
            .platform
            .send_command(PlatformCommand::DesktopManagement(
                DesktopManagementCommand::QueryEnvironment,
            )) {
            Ok(id) => self.environment_receipt = Some(id),
            Err(_) => self.fail("暂时无法读取 Windows 桌面与屏幕信息。", cx),
        }
    }
    pub(crate) fn edit(&mut self, edit: Edit, correlation: Uuid, cx: &mut Context<Self>) {
        match edit {
            Edit::Preferences { basket, patch } => {
                self.edit_preferences(basket, patch, correlation, cx);
                return;
            }
            Edit::RecordOrigins(updates) => {
                self.queue_metadata_edit(
                    PendingMetadataEdit::RecordOrigins(updates),
                    correlation,
                    cx,
                );
                return;
            }
            Edit::ItemRenamed {
                basket,
                old_name,
                new_name,
            } => {
                self.queue_metadata_edit(
                    PendingMetadataEdit::ItemRenamed {
                        basket,
                        old_name,
                        new_name,
                    },
                    correlation,
                    cx,
                );
                return;
            }
            _ => {}
        }
        let gesture_order = matches!(&edit, Edit::Order { basket, .. } if self.drag.as_ref().is_some_and(|drag| drag.token == correlation && drag.source == *basket && drag.admitted));
        if self.editing.is_some()
            || self.pending_move.is_some()
            || self.restore_scan.is_some()
            || self.restore_plan.is_some()
            || self.picker_receipt.is_some()
            || self.item_action_receipt.is_some()
            || self.tab_drag.is_some()
            || self
                .drag
                .as_ref()
                .is_some_and(|drag| !drag.finished && !gesture_order)
        {
            self.last_edit = Some((correlation, false));
            self.fail("请等待当前文件操作或配置保存完成。", cx);
            return;
        }
        let baseline = self.settings.clone();
        let config_path = self.config_path.clone();
        let excluded = self.excluded.clone();
        let placement_basket = match &edit {
            Edit::Placement { basket, .. } => Some(*basket),
            _ => None,
        };
        let initial = match &edit {
            Edit::Create { name, .. } => self.environment.as_ref().and_then(|environment| {
                super::placement::initial_placement(name, &self.settings.baskets, environment)
            }),
            _ => None,
        };
        self.editing = Some(correlation);
        self.editing_preferences = None;
        self.cancel_drawer_content_exits(cx);
        self.error = None;
        self.last_edit = None;
        let started = Instant::now();
        tracing::info!(event="desktop_management.intent.accepted",correlation_id=%correlation,kind="settings","desktop settings update admitted");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { commit_edit(edit, &config_path, &baseline, &excluded, initial) }).await;
            let _ = this.update(cx, |owner, cx| {
                if owner.editing != Some(correlation) { return; }
                owner.editing = None;
                let success = result.is_ok();
                match result {
                    Ok(settings) => {
                        owner.settings = settings;
                        owner.snapshots.retain(|id, _| owner.settings.baskets.iter().any(|basket| basket.id == *id));
                        owner.listing_queue.retain(|id| owner.settings.baskets.iter().any(|basket| basket.id == *id));
                        let ids: Vec<_> = owner.settings.baskets.iter().map(|basket| basket.id).collect();
                        for id in ids { owner.refresh(id, cx); }
                        owner.error = None;
                        if placement_basket.is_none() { owner.sync_drawers(cx); }
                    }
                    Err(message) => {
                        owner.error = Some(message.into());
                        owner.notify_toast(
                            "desktop-management-error",
                            crate::notifications::NotificationLevel::Error,
                            message,
                            cx,
                        );
                    }
                }
                if let Some(basket) = placement_basket { owner.restore_drawer_placement(basket,cx); }
                owner.last_edit = Some((correlation, success));
                tracing::info!(event="desktop_management.settings.completed",correlation_id=%correlation,success,elapsed_ms=started.elapsed().as_millis(),"desktop settings update returned");
                owner.flush_pending_metadata_edits(cx);
                owner.resume_drawer_retracts(cx);
                cx.notify();
            });
        }).detach();
    }

    fn can_flush_metadata_edits(&self) -> bool {
        self.editing.is_none()
            && self.pending_move.is_none()
            && self.restore_scan.is_none()
            && self.restore_plan.is_none()
            && self.picker_receipt.is_none()
            && self.item_action_receipt.is_none()
            && self.tab_drag.is_none()
    }

    fn queue_metadata_edit(
        &mut self,
        edit: PendingMetadataEdit,
        correlation: Uuid,
        cx: &mut Context<Self>,
    ) {
        self.pending_metadata_edits.push_back(edit);
        if !self.can_flush_metadata_edits() {
            tracing::info!(
                event = "desktop_management.metadata_edit.queued",
                correlation_id = %correlation,
                pending_count = self.pending_metadata_edits.len(),
                "queued desktop metadata edit until active operation finishes"
            );
            return;
        }
        self.flush_pending_metadata_edits_with_correlation(correlation, cx);
    }

    pub(super) fn flush_pending_metadata_edits(&mut self, cx: &mut Context<Self>) {
        if self.pending_metadata_edits.is_empty() || !self.can_flush_metadata_edits() {
            return;
        }
        self.flush_pending_metadata_edits_with_correlation(Uuid::new_v4(), cx);
    }

    fn flush_pending_metadata_edits_with_correlation(
        &mut self,
        correlation: Uuid,
        cx: &mut Context<Self>,
    ) {
        if self.pending_metadata_edits.is_empty() || !self.can_flush_metadata_edits() {
            return;
        }
        let edits: Vec<_> = self.pending_metadata_edits.drain(..).collect();
        let batch_len = edits.len();
        let baseline = self.settings.clone();
        let config_path = self.config_path.clone();
        self.editing = Some(correlation);
        self.editing_preferences = None;
        let started = Instant::now();
        tracing::info!(
            event = "desktop_management.intent.accepted",
            correlation_id = %correlation,
            kind = "metadata",
            batch_len,
            "desktop metadata update admitted"
        );
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { commit_metadata_edits(edits, &config_path, &baseline) })
                .await;
            let _ = this.update(cx, |owner, cx| {
                if owner.editing != Some(correlation) {
                    return;
                }
                owner.editing = None;
                let success = result.is_ok();
                match result {
                    Ok(settings) => {
                        owner.settings = settings;
                    }
                    Err(_) => {
                        tracing::warn!(
                            event = "desktop_management.metadata_edit.failed",
                            correlation_id = %correlation,
                            batch_len,
                            elapsed_ms = started.elapsed().as_millis(),
                            "desktop metadata batch persistence failed"
                        );
                    }
                }
                tracing::info!(
                    event = "desktop_management.settings.completed",
                    correlation_id = %correlation,
                    kind = "metadata",
                    batch_len,
                    success,
                    elapsed_ms = started.elapsed().as_millis(),
                    "desktop metadata update returned"
                );
                owner.flush_pending_metadata_edits(cx);
                owner.resume_drawer_retracts(cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn edit_preferences(
        &mut self,
        basket: Uuid,
        patch: PreferencePatch,
        correlation: Uuid,
        cx: &mut Context<Self>,
    ) {
        if self.file_operation_busy()
            || (self.editing.is_some() && self.editing_preferences.is_none())
        {
            self.last_edit = Some((correlation, false));
            self.fail("请等待当前文件操作或配置保存完成。", cx);
            return;
        }
        let affects_placement = patch.affects_placement();
        if self.editing.is_some() {
            if let Err(message) = apply_preference_patch(&mut self.settings, basket, &patch) {
                self.last_edit = Some((correlation, false));
                self.fail(message, cx);
                return;
            }
            self.settings.normalize();
            if let Some((_, queued)) = self
                .queued_preferences
                .iter_mut()
                .find(|(id, _)| *id == basket)
            {
                queued.merge(patch);
            } else {
                self.queued_preferences.push((basket, patch));
            }
            if affects_placement {
                self.sync_drawers(cx);
            }
            cx.notify();
            return;
        }
        let baseline = self.settings.clone();
        if let Err(message) = apply_preference_patch(&mut self.settings, basket, &patch) {
            self.last_edit = Some((correlation, false));
            self.fail(message, cx);
            return;
        }
        self.settings.normalize();
        self.cancel_drawer_content_exits(cx);
        self.error = None;
        self.last_edit = None;
        if affects_placement {
            self.sync_drawers(cx);
        }
        self.spawn_preference_commit(basket, patch, baseline, correlation, cx);
        cx.notify();
    }
    fn spawn_preference_commit(
        &mut self,
        basket: Uuid,
        patch: PreferencePatch,
        baseline: DesktopManagementSettings,
        correlation: Uuid,
        cx: &mut Context<Self>,
    ) {
        let config_path = self.config_path.clone();
        let excluded = self.excluded.clone();
        let affects_placement = patch.affects_placement();
        self.editing = Some(correlation);
        self.editing_preferences = Some(baseline.clone());
        let started = Instant::now();
        tracing::info!(
            event = "desktop_management.intent.accepted",
            correlation_id = %correlation,
            kind = "preferences",
            "desktop preference update admitted"
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    commit_edit(
                        Edit::Preferences { basket, patch },
                        &config_path,
                        &baseline,
                        &excluded,
                        None,
                    )
                })
                .await;
            let _ = this.update(cx, |owner, cx| {
                if owner.editing != Some(correlation) {
                    return;
                }
                owner.editing = None;
                let rollback = owner.editing_preferences.take();
                let success = result.is_ok();
                match result {
                    Ok(committed) => {
                        if !owner.queued_preferences.is_empty() {
                            let (next_basket, next_patch) = owner.queued_preferences.remove(0);
                            owner.spawn_preference_commit(
                                next_basket,
                                next_patch,
                                committed,
                                Uuid::new_v4(),
                                cx,
                            );
                        } else {
                            owner.settings = committed;
                            owner.error = None;
                            if affects_placement {
                                owner.sync_drawers(cx);
                            }
                        }
                    }
                    Err(message) => {
                        owner.queued_preferences.clear();
                        if let Some(baseline) = rollback {
                            owner.settings = baseline;
                            owner.sync_drawers(cx);
                        }
                        owner.error = Some(message.into());
                        owner.notify_toast(
                            "desktop-management-error",
                            crate::notifications::NotificationLevel::Error,
                            message,
                            cx,
                        );
                    }
                }
                owner.last_edit = Some((correlation, success));
                tracing::info!(
                    event = "desktop_management.settings.completed",
                    correlation_id = %correlation,
                    success,
                    elapsed_ms = started.elapsed().as_millis(),
                    "desktop preference update returned"
                );
                owner.flush_pending_metadata_edits(cx);
                owner.resume_drawer_retracts(cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn refresh(&mut self, basket: Uuid, cx: &mut Context<Self>) {
        let Some(directory) = self
            .settings
            .baskets
            .iter()
            .find(|item| item.id == basket)
            .map(|item| item.directory.clone())
        else {
            return;
        };
        self.clear_failed_icons_for_directory(&directory);
        let snapshot = self.snapshots.entry(basket).or_default();
        snapshot.generation += 1;
        snapshot.staging.clear();
        snapshot.error = None;
        // Retain already-loaded items on screen while scanning in the background so expanding
        // or refreshing a basket never flashes empty or re-triggers loading text.
        if !snapshot.loaded && snapshot.entries.is_empty() {
            snapshot.loading = true;
        }
        if !self.listing_queue.contains(&basket) {
            self.listing_queue.push_back(basket);
        }
        self.start_listing(cx);
        cx.notify();
    }
    fn start_listing(&mut self, cx: &mut Context<Self>) {
        if self.listing_active.is_some() {
            return;
        }
        let Some(basket) = self.listing_queue.pop_front() else {
            return;
        };
        let Some(item) = self.settings.baskets.iter().find(|item| item.id == basket) else {
            self.start_listing(cx);
            return;
        };
        let directory = item.directory.clone();
        let generation = self.snapshots[&basket].generation;
        self.listing_active = Some((basket, generation));
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { storage::DirectoryScan::open(&directory) })
                .await;
            match result {
                Ok(mut scan) => loop {
                    let (returned, batch) = cx
                        .background_executor()
                        .spawn(async move {
                            let batch = scan.next_batch();
                            (scan, batch)
                        })
                        .await;
                    scan = returned;
                    let done = match &batch {
                        Ok(entries) => entries.is_empty(),
                        Err(_) => true,
                    };
                    let keep = this
                        .update(cx, |owner, cx| {
                            owner.publish_batch(basket, generation, batch, cx)
                        })
                        .unwrap_or(false);
                    if !keep || done {
                        break;
                    }
                },
                Err(error) => {
                    let _ = this.update(cx, |owner, cx| {
                        owner.publish_batch(basket, generation, Err(error), cx)
                    });
                }
            }
            let _ = this.update(cx, |owner, cx| {
                if owner.listing_active == Some((basket, generation)) {
                    owner.listing_active = None;
                }
                owner.start_listing(cx);
            });
        })
        .detach();
    }
    fn publish_batch(
        &mut self,
        basket: Uuid,
        generation: u64,
        batch: std::io::Result<Vec<storage::Entry>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(item) = self.settings.baskets.iter().find(|item| item.id == basket) else {
            return false;
        };
        let Some(snapshot) = self
            .snapshots
            .get_mut(&basket)
            .filter(|snapshot| snapshot.generation == generation)
        else {
            return false;
        };
        match batch {
            Ok(entries) if entries.is_empty() => {
                let mut next = std::mem::take(&mut snapshot.staging);
                let order = storage::reconcile_order(&item.order, &next);
                let positions: HashMap<_, _> = order
                    .iter()
                    .enumerate()
                    .map(|(index, name)| (name, index))
                    .collect();
                next.sort_by_key(|entry| positions.get(&entry.name).copied().unwrap_or(usize::MAX));
                let changed = snapshot.entries != next || snapshot.loading || !snapshot.loaded;
                snapshot.entries = next;
                snapshot.loaded = true;
                snapshot.loading = false;
                if changed {
                    cx.notify();
                }
                return true;
            }
            Ok(entries) => {
                snapshot.staging.extend(entries);
                if !snapshot.loaded {
                    let mut preview = snapshot.staging.clone();
                    let order = storage::reconcile_order(&item.order, &preview);
                    let positions: HashMap<_, _> = order
                        .iter()
                        .enumerate()
                        .map(|(index, name)| (name, index))
                        .collect();
                    preview.sort_by_key(|entry| {
                        positions.get(&entry.name).copied().unwrap_or(usize::MAX)
                    });
                    snapshot.entries = preview;
                    cx.notify();
                }
                return true;
            }
            Err(_) => {
                snapshot.loading = false;
                snapshot.staging.clear();
                let message = "无法读取收纳目录。请检查目录是否存在及其访问权限。";
                snapshot.error = Some(message.into());
                self.notify_toast(
                    "desktop-management-list-error",
                    crate::notifications::NotificationLevel::Error,
                    message,
                    cx,
                );
            }
        }
        cx.notify();
        true
    }
    pub(crate) fn handle(&mut self, notification: PlatformNotification, cx: &mut Context<Self>) {
        match notification {
            PlatformNotification::Connected => self.start(cx),
            PlatformNotification::Disconnected { .. } => {
                self.hide_drawers(cx);
                self.drawer_bounds_active = None;
                self.retire_icons();
                self.tab_drag = None;
                self.session = Uuid::new_v4();
                self.generation += 1;
                self.environment_receipt = None;
                self.environment = None;
                self.shell_receipt = None;
                self.item_action_receipt = None;
                self.pending_move = None;
                self.move_restore = None;
                self.restore_plan = None;
                self.environment_dirty = false;
                self.move_started = None;
                self.restore_scan = None;
                if let Some(id) = self.picker_receipt.take() {
                    self.directory_selection = Some((id, None));
                }
                self.drag = None;
                self.progress = None;
                self.shortcut_sync.reset_connection();
                tracing::warn!(
                    event = "desktop_management.native.disconnected",
                    "desktop native operations retired without replay"
                );
                self.fail(
                    "Windows 平台已断开。文件不会重放移动；重连后按实际目录刷新。",
                    cx,
                );
                self.flush_pending_metadata_edits(cx);
            }
            PlatformNotification::CommandResult {
                correlation_id,
                result,
            } => {
                if self.drawer_result(correlation_id, &result, cx)
                    || self.icon_result(correlation_id, &result, cx)
                    || self.handle_shortcut_sync_result(correlation_id, &result, cx)
                {
                    return;
                }
                if self.move_result(correlation_id, &result, cx)
                    || self.item_action_result(correlation_id, &result, cx)
                {
                    return;
                }
                if self.finish_drag(correlation_id, cx) {
                    if !result.success {
                        self.fail("拖动未完成，原项目状态已重新读取。", cx);
                    }
                    return;
                }
                if self.picker_receipt == Some(correlation_id) {
                    self.picker_receipt = None;
                    let path = result
                        .data
                        .as_ref()
                        .filter(|path| !path.is_empty())
                        .map(PathBuf::from);
                    self.directory_selection = Some((
                        correlation_id,
                        path.filter(|path| result.success && path.is_absolute()),
                    ));
                    if !result.success {
                        self.fail("目录选择未完成，请重试或输入绝对路径。", cx);
                    }
                    self.flush_pending_metadata_edits(cx);
                    self.resume_drawer_retracts(cx);
                    cx.notify();
                    return;
                }
                if self.environment_receipt == Some(correlation_id) {
                    self.environment_receipt = None;
                    let environment = result
                        .success
                        .then(|| {
                            result.data.as_deref().and_then(|data| {
                                serde_json::from_str::<DesktopEnvironment>(data).ok()
                            })
                        })
                        .flatten()
                        .filter(DesktopEnvironment::is_valid);
                    if let Some(environment) = environment {
                        self.environment = Some(environment);
                        self.error = None;
                        self.sync_drawers(cx);
                        self.maybe_run_startup_shortcut_sync(cx);
                    } else {
                        self.fail("无法读取实际桌面目录与屏幕信息。", cx);
                    }
                    cx.notify();
                    if std::mem::take(&mut self.environment_dirty) {
                        self.query_environment(cx);
                    }
                } else if self
                    .shell_receipt
                    .is_some_and(|(receipt, _)| receipt == correlation_id)
                {
                    let (_, collapse_basket) = self.shell_receipt.take().expect("shell receipt");
                    if !result.success {
                        if result.native_error_code == Some(1223) {
                            return;
                        }
                        self.fail("Windows 未能打开该项目，请检查文件是否仍存在。", cx);
                    } else if let Some(basket) = collapse_basket {
                        let should_collapse = self
                            .settings
                            .baskets
                            .iter()
                            .find(|item| item.id == basket)
                            .is_some_and(|item| item.auto_collapse_on_open)
                            && !self.drawer_pinned(basket);
                        if should_collapse {
                            self.dismiss_drawer(basket, cx);
                        }
                    }
                }
            }
            PlatformNotification::Event(PlatformEvent::DesktopEnvironmentChanged(_)) => {
                self.query_environment(cx)
            }
            PlatformNotification::Event(PlatformEvent::DesktopShortcutsChanged(_)) => {
                self.trigger_shortcut_sync(false, cx);
            }
            PlatformNotification::Event(PlatformEvent::GlobalPointerPressed(pointer)) => {
                self.handle_global_pointer_pressed(&pointer, cx);
            }
            PlatformNotification::Event(PlatformEvent::DesktopManagementProgress(progress))
                if self.pending_move.as_ref().is_some_and(|command| {
                    command.version == progress.version
                        && command.operation_id == progress.operation_id
                        && command.session_id == progress.session_id
                        && command.generation == progress.generation
                }) =>
            {
                self.progress = Some(progress);
                cx.notify();
            }
            _ => {}
        }
    }
    pub(super) fn notify_toast(
        &self,
        id: &'static str,
        level: crate::notifications::NotificationLevel,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        cx.defer(move |cx| {
            if let Some(center) = crate::notifications::current(cx) {
                center.update(cx, |center, cx| {
                    center.push(
                        crate::notifications::AppNotification::new(id, level, "桌面管理", message),
                        cx,
                    );
                });
            }
        });
    }
    pub(crate) fn fail(&mut self, message: &str, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        self.notify_toast(
            "desktop-management-error",
            crate::notifications::NotificationLevel::Error,
            message,
            cx,
        );
        cx.notify();
    }
}

fn commit_edit(
    edit: Edit,
    config_path: &std::path::Path,
    baseline: &DesktopManagementSettings,
    excluded: &[PathBuf],
    initial: Option<super::placement::SavedPlacement>,
) -> Result<DesktopManagementSettings, &'static str> {
    let mut desired = baseline.clone();
    let mut created = None;
    let mut removed = None;
    match edit {
        Edit::Settings(settings) => desired = settings,
        Edit::Create {
            name,
            root,
            display_device_name,
        } => {
            let name = storage::validate_display_name(&name)?.to_owned();
            let id = Uuid::new_v4();
            let directory = storage::create_directory(&root, id, excluded)
                .map_err(|_| "无法创建收纳目录。请选择软件目录以外可写的绝对路径。")?;
            created = Some(directory.clone());
            desired.enabled = true;
            desired.baskets.push(DesktopBasket {
                id,
                name,
                directory,
                display_device_name: initial.as_ref().map_or(display_device_name, |placement| {
                    placement.display_device_name.clone()
                }),
                edge: DesktopEdge::Right,
                anchor: initial.as_ref().map_or(0.5, |placement| placement.anchor),
                panel_width: 360.0,
                panel_height: 320.0,
                layout: DesktopBasketLayout::default(),
                order: Vec::new(),
                auto_collapse_on_outside_click: true,
                auto_collapse_on_open: true,
                panel_opacity: 94,
                item_origins: Default::default(),
            });
        }
        Edit::Rename { basket, name } => {
            let name = storage::validate_display_name(&name)?.to_owned();
            desired
                .baskets
                .iter_mut()
                .find(|item| item.id == basket)
                .ok_or("该收纳筐已不存在。")?
                .name = name;
        }
        Edit::Unregister(basket) => desired.baskets.retain(|item| item.id != basket),
        Edit::RemoveEmpty(basket) => {
            let item = desired
                .baskets
                .iter()
                .find(|item| item.id == basket)
                .ok_or("该收纳筐已不存在。")?;
            storage::remove_empty(&item.directory)
                .map_err(|_| "收纳目录不是空目录或无法移除。收纳筐及内容已保留。")?;
            removed = Some(item.directory.clone());
            desired.baskets.retain(|item| item.id != basket);
        }
        Edit::Order { basket, names } => {
            desired
                .baskets
                .iter_mut()
                .find(|item| item.id == basket)
                .ok_or("该收纳筐已不存在。")?
                .order = names;
        }
        Edit::Placement { basket, placement } => {
            let item = desired
                .baskets
                .iter_mut()
                .find(|item| item.id == basket)
                .ok_or("该收纳筐已不存在。")?;
            item.display_device_name = placement.display_device_name;
            item.edge = placement.edge;
            item.anchor = placement.anchor;
        }
        Edit::Resize {
            basket,
            panel_width,
            panel_height,
            anchor,
        } => {
            let item = desired
                .baskets
                .iter_mut()
                .find(|item| item.id == basket)
                .ok_or("该收纳筐已不存在。")?;
            item.panel_width = panel_width;
            item.panel_height = panel_height;
            if let Some(anchor) = anchor {
                item.anchor = anchor;
            }
        }
        Edit::Preferences { basket, patch } => {
            apply_preference_patch(&mut desired, basket, &patch)?;
        }
        Edit::SetAutoSyncShortcuts(enabled) => {
            desired.auto_sync_desktop_shortcuts = enabled;
        }
        Edit::RecordOrigins(updates) => {
            apply_metadata_edit(&mut desired, PendingMetadataEdit::RecordOrigins(updates));
        }
        Edit::ItemRenamed {
            basket,
            old_name,
            new_name,
        } => {
            apply_metadata_edit(
                &mut desired,
                PendingMetadataEdit::ItemRenamed {
                    basket,
                    old_name,
                    new_name,
                },
            );
        }
    }
    desired.normalize();
    match AppConfig::merge_desktop_management_settings(config_path, baseline, &desired) {
        Ok(config) => Ok(config.desktop_management),
        Err(_) => {
            if let Some(directory) = created {
                let _ = storage::remove_empty(&directory);
            }
            if let Some(directory) = removed {
                let _ = std::fs::create_dir(directory);
            }
            Err("收纳筐配置保存失败。请检查配置文件后重试；文件内容已保留。")
        }
    }
}

fn apply_metadata_edit(desired: &mut DesktopManagementSettings, edit: PendingMetadataEdit) {
    match edit {
        PendingMetadataEdit::RecordOrigins(updates) => {
            for update in updates {
                let Some(item) = desired
                    .baskets
                    .iter_mut()
                    .find(|item| item.id == update.basket)
                else {
                    continue;
                };
                for name in update.remove {
                    let matching: Vec<_> = item
                        .item_origins
                        .keys()
                        .filter(|key| key.eq_ignore_ascii_case(&name))
                        .cloned()
                        .collect();
                    for key in matching {
                        item.item_origins.remove(&key);
                    }
                }
                for (name, origin) in update.add {
                    let matching: Vec<_> = item
                        .item_origins
                        .keys()
                        .filter(|key| key.eq_ignore_ascii_case(&name))
                        .cloned()
                        .collect();
                    for key in matching {
                        item.item_origins.remove(&key);
                    }
                    if !name.is_empty()
                        && !matches!(name.as_str(), "." | "..")
                        && !name.contains(['/', '\\', ':', '\0'])
                        && origin.is_absolute()
                    {
                        item.item_origins.insert(name, origin);
                    }
                }
            }
        }
        PendingMetadataEdit::ItemRenamed {
            basket,
            old_name,
            new_name,
        } => {
            if let Some(item) = desired.baskets.iter_mut().find(|item| item.id == basket) {
                for entry in &mut item.order {
                    if entry.eq_ignore_ascii_case(&old_name) {
                        *entry = new_name.clone();
                    }
                }
                let matching: Vec<_> = item
                    .item_origins
                    .keys()
                    .filter(|key| key.eq_ignore_ascii_case(&old_name))
                    .cloned()
                    .collect();
                let mut preserved = None;
                for key in matching {
                    if let Some(origin) = item.item_origins.remove(&key) {
                        preserved = Some(origin);
                    }
                }
                if let Some(origin) = preserved {
                    item.item_origins.insert(new_name, origin);
                }
            }
        }
    }
}

fn commit_metadata_edits(
    edits: Vec<PendingMetadataEdit>,
    config_path: &std::path::Path,
    baseline: &DesktopManagementSettings,
) -> Result<DesktopManagementSettings, &'static str> {
    let mut desired = baseline.clone();
    for edit in edits {
        apply_metadata_edit(&mut desired, edit);
    }
    desired.normalize();
    AppConfig::merge_desktop_management_settings(config_path, baseline, &desired)
        .map(|config| config.desktop_management)
        .map_err(|_| "收纳筐配置保存失败。请检查配置文件后重试；文件内容已保留。")
}

fn apply_preference_patch(
    settings: &mut DesktopManagementSettings,
    basket: Uuid,
    patch: &PreferencePatch,
) -> Result<(), &'static str> {
    let item = settings
        .baskets
        .iter_mut()
        .find(|item| item.id == basket)
        .ok_or("该收纳筐已不存在。")?;
    if let Some(layout) = patch.layout {
        item.layout = layout;
    }
    if let Some(edge) = patch.edge {
        item.edge = edge;
    }
    if let Some((width, height)) = patch.panel_size {
        item.panel_width = width;
        item.panel_height = height;
    }
    if let Some(opacity) = patch.panel_opacity {
        item.panel_opacity = opacity.clamp(50, 100);
    }
    if let Some(auto_outside) = patch.auto_collapse_on_outside_click {
        item.auto_collapse_on_outside_click = auto_outside;
    }
    if let Some(auto_open) = patch.auto_collapse_on_open {
        item.auto_collapse_on_open = auto_open;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
