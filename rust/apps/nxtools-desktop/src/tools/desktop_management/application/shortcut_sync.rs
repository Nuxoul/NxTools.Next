//! Automatic deduplication and sync of software-update-recreated desktop shortcuts.
//! Rust owns matching policy, suppression windows, and notifications; C# owns COM/Shell I/O.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use gpui_kit::Context;
use nxtools_protocol::{
    PlatformCommand, PlatformCommandResult,
    desktop_management::{
        DesktopInspectShortcutsCommand, DesktopInspectShortcutsReply, DesktopManagementCommand,
        DesktopShortcutMetadata, DesktopShortcutSyncOutcome, DesktopSyncDuplicateShortcutCommand,
        DesktopSyncDuplicateShortcutReply, MAX_INSPECT_SHORTCUTS,
    },
};
use uuid::Uuid;

use super::DesktopManagementApplication;
use crate::tools::desktop_management::storage;

const SUPPRESSION_WINDOW: Duration = Duration::from_secs(15);

#[derive(Clone, Debug)]
pub(super) struct ScannedShortcutFile {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
pub(super) struct BasketShortcutCandidate {
    pub basket_id: Uuid,
    pub path: PathBuf,
    pub origin_dir: Option<PathBuf>,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PlannedSync {
    pub basket_id: Uuid,
    pub desktop_path: PathBuf,
    pub basket_path: PathBuf,
    pub display_name: String,
    pub update_basket_copy: bool,
    pub desktop_modified: Option<SystemTime>,
}

struct PendingInspect {
    desktop_dirs: Vec<PathBuf>,
    desktop_files: Vec<ScannedShortcutFile>,
    basket_files: Vec<BasketShortcutCandidate>,
    manual: bool,
}

#[derive(Default)]
pub(super) struct ShortcutSyncState {
    scanning: bool,
    dirty: bool,
    manual_pending: bool,
    startup_scanned: bool,
    inspect_receipt: Option<(Uuid, PendingInspect)>,
    sync_queue: VecDeque<PlannedSync>,
    active_sync: Option<(Uuid, PlannedSync)>,
    suppressed_names: HashMap<String, Instant>,
    reported_access_denied: HashMap<String, Option<SystemTime>>,
    batch_manual: bool,
    batch_synced_names: Vec<String>,
    batch_access_denied_names: Vec<String>,
}

impl ShortcutSyncState {
    pub(super) fn busy(&self) -> bool {
        self.scanning || self.inspect_receipt.is_some() || self.active_sync.is_some()
    }

    pub(super) fn suppress_paths(&mut self, paths: &[PathBuf]) {
        let now = Instant::now();
        self.prune_suppressions(now);
        for path in paths {
            if let Some(name) = file_name_lower(path) {
                self.suppressed_names.insert(name, now + SUPPRESSION_WINDOW);
            }
        }
    }

    pub(super) fn is_suppressed(&self, path: &Path, now: Instant) -> bool {
        file_name_lower(path)
            .and_then(|name| self.suppressed_names.get(&name))
            .is_some_and(|until| *until > now)
    }

    fn prune_suppressions(&mut self, now: Instant) {
        self.suppressed_names.retain(|_, until| *until > now);
    }

    pub(super) fn reset_connection(&mut self) {
        self.inspect_receipt = None;
        self.active_sync = None;
        self.sync_queue.clear();
        self.batch_synced_names.clear();
        self.batch_access_denied_names.clear();
        self.batch_manual = false;
    }
}

pub(super) fn is_shortcut_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("lnk")
                || ext.eq_ignore_ascii_case("url")
                || ext.eq_ignore_ascii_case("website")
        })
}

fn file_name_lower(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
}

fn filter_same_name_candidates(
    desktop_files: Vec<ScannedShortcutFile>,
    basket_files: Vec<BasketShortcutCandidate>,
) -> (Vec<ScannedShortcutFile>, Vec<BasketShortcutCandidate>) {
    let basket_names: HashSet<String> = basket_files
        .iter()
        .filter_map(|file| file_name_lower(&file.path))
        .collect();
    let desktop_files: Vec<_> = desktop_files
        .into_iter()
        .filter(|file| {
            file_name_lower(&file.path)
                .as_deref()
                .is_some_and(|name| basket_names.contains(name))
        })
        .collect();
    if desktop_files.is_empty() {
        return (desktop_files, Vec::new());
    }
    let desktop_names: HashSet<String> = desktop_files
        .iter()
        .filter_map(|file| file_name_lower(&file.path))
        .collect();
    let basket_files: Vec<_> = basket_files
        .into_iter()
        .filter(|file| {
            file_name_lower(&file.path)
                .as_deref()
                .is_some_and(|name| desktop_names.contains(name))
        })
        .collect();
    (desktop_files, basket_files)
}

fn display_shortcut_name(path: &Path) -> String {
    let raw = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if is_shortcut_path(path)
        && let Some((stem, _)) = raw.rsplit_once('.')
        && !stem.is_empty()
    {
        return stem.to_owned();
    }
    raw
}

fn norm_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_lowercase())
}

fn args_compatible(a: Option<&str>, b: Option<&str>) -> bool {
    norm_opt(a) == norm_opt(b)
}

fn has_valid_metadata(meta: &DesktopShortcutMetadata) -> bool {
    norm_opt(meta.target_path.as_deref()).is_some()
        || norm_opt(meta.app_user_model_id.as_deref()).is_some()
        || norm_opt(meta.url.as_deref()).is_some()
}

fn target_file_name_lower(target: Option<&str>) -> Option<String> {
    let target = target?;
    Path::new(target)
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
}

fn desktop_target_verified_ok(meta: &DesktopShortcutMetadata) -> bool {
    if norm_opt(meta.target_path.as_deref()).is_some() {
        meta.target_exists == Some(true)
    } else {
        norm_opt(meta.url.as_deref()).is_some()
            || norm_opt(meta.app_user_model_id.as_deref()).is_some()
    }
}

fn metadata_differs(
    desktop: Option<&DesktopShortcutMetadata>,
    basket: Option<&DesktopShortcutMetadata>,
) -> bool {
    let (Some(d), Some(b)) = (desktop, basket) else {
        return false;
    };
    norm_opt(d.target_path.as_deref()) != norm_opt(b.target_path.as_deref())
        || norm_opt(d.arguments.as_deref()) != norm_opt(b.arguments.as_deref())
        || norm_opt(d.app_user_model_id.as_deref()) != norm_opt(b.app_user_model_id.as_deref())
        || norm_opt(d.url.as_deref()) != norm_opt(b.url.as_deref())
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MatchRank {
    NameDesktopOrigin = 2,
    NameMetadata = 1,
}

fn match_candidate(
    desktop_path: &Path,
    desktop_meta: Option<&DesktopShortcutMetadata>,
    basket: &BasketShortcutCandidate,
    basket_meta: Option<&DesktopShortcutMetadata>,
    desktop_dirs: &[PathBuf],
) -> Option<MatchRank> {
    if !is_shortcut_path(desktop_path) || !is_shortcut_path(&basket.path) {
        return None;
    }
    if storage::same_path(desktop_path, &basket.path) {
        return None;
    }
    // Never auto-recycle shortcuts with different filenames without explicit user confirmation.
    if file_name_lower(desktop_path) != file_name_lower(&basket.path) {
        return None;
    }
    // Skip whenever inspection metadata is missing or empty on either side.
    let d_meta = desktop_meta.filter(|meta| has_valid_metadata(meta))?;
    let b_meta = basket_meta.filter(|meta| has_valid_metadata(meta))?;

    let d_target = norm_opt(d_meta.target_path.as_deref());
    let b_target = norm_opt(b_meta.target_path.as_deref());
    let d_args = d_meta.arguments.as_deref();
    let b_args = b_meta.arguments.as_deref();
    let d_aumid = norm_opt(d_meta.app_user_model_id.as_deref());
    let b_aumid = norm_opt(b_meta.app_user_model_id.as_deref());
    let d_url = norm_opt(d_meta.url.as_deref());
    let b_url = norm_opt(b_meta.url.as_deref());

    let same_args = args_compatible(d_args, b_args);
    let same_target = d_target.is_some() && d_target == b_target;
    let same_aumid = d_aumid.is_some() && d_aumid == b_aumid;
    let same_url = d_url.is_some() && d_url == b_url;
    let target_conflicts = d_target.is_some() && b_target.is_some() && d_target != b_target;
    let aumid_conflicts = d_aumid.is_some() && b_aumid.is_some() && d_aumid != b_aumid;
    let url_conflicts = d_url.is_some() && b_url.is_some() && d_url != b_url;
    if aumid_conflicts || url_conflicts {
        return None;
    }

    let basket_target_broken = b_meta.target_exists == Some(false);
    let desktop_target_exists = d_meta.target_exists == Some(true);
    let verified_upgrade = basket_target_broken
        && desktop_target_exists
        && same_args
        && (same_target
            || same_aumid
            || (target_file_name_lower(d_target.as_deref()).is_some()
                && target_file_name_lower(d_target.as_deref())
                    == target_file_name_lower(b_target.as_deref())));

    if target_conflicts && !verified_upgrade {
        return None;
    }

    let identity_matched =
        same_url || ((same_target || same_aumid) && same_args) || verified_upgrade;
    if !identity_matched {
        return None;
    }

    let origin_is_desktop = basket.origin_dir.as_deref().is_some_and(|origin| {
        desktop_dirs
            .iter()
            .any(|desktop_dir| storage::same_path(origin, desktop_dir))
    });
    if origin_is_desktop {
        Some(MatchRank::NameDesktopOrigin)
    } else {
        Some(MatchRank::NameMetadata)
    }
}

pub(super) fn plan_duplicate_syncs(
    desktop_dirs: &[PathBuf],
    desktop_files: &[ScannedShortcutFile],
    basket_files: &[BasketShortcutCandidate],
    metadata: &HashMap<String, DesktopShortcutMetadata>,
) -> Vec<PlannedSync> {
    struct WinningCandidate {
        order: usize,
        rank: MatchRank,
        origin_matches_desktop_dir: bool,
        desktop_target_ok: bool,
        modified: Option<SystemTime>,
        planned: PlannedSync,
    }

    let mut per_basket: HashMap<String, WinningCandidate> = HashMap::new();
    let mut next_order = 0usize;

    for desktop in desktop_files {
        let d_key = storage::shell_path_string(&desktop.path).to_lowercase();
        let d_meta = metadata.get(&d_key);
        let mut best: Option<(
            MatchRank,
            &BasketShortcutCandidate,
            &DesktopShortcutMetadata,
        )> = None;
        for basket in basket_files {
            if let Some(parent) = desktop.path.parent()
                && let Some(basket_parent) = basket.path.parent()
                && storage::same_path(parent, basket_parent)
            {
                continue;
            }
            let b_key = storage::shell_path_string(&basket.path).to_lowercase();
            let Some(b_meta) = metadata.get(&b_key) else {
                continue;
            };
            if let Some(rank) =
                match_candidate(&desktop.path, d_meta, basket, Some(b_meta), desktop_dirs)
                && best.is_none_or(|(best_rank, _, _)| rank > best_rank)
            {
                best = Some((rank, basket, b_meta));
            }
        }
        if let Some((rank, basket, b_meta)) = best
            && let Some(d_meta) = d_meta
        {
            let desktop_target_ok = desktop_target_verified_ok(d_meta);
            let basket_target_broken = b_meta.target_exists == Some(false);
            let desktop_newer = matches!(
                (desktop.modified, basket.modified),
                (Some(dm), Some(bm)) if dm > bm
            );
            let update_basket_copy = desktop_target_ok
                && (basket_target_broken
                    || metadata_differs(Some(d_meta), Some(b_meta))
                    || desktop_newer);
            let origin_matches_desktop_dir = basket
                .origin_dir
                .as_deref()
                .zip(desktop.path.parent())
                .is_some_and(|(origin, parent)| storage::same_path(origin, parent));
            let basket_key = storage::shell_path_string(&basket.path).to_lowercase();
            let candidate = WinningCandidate {
                order: next_order,
                rank,
                origin_matches_desktop_dir,
                desktop_target_ok,
                modified: desktop.modified,
                planned: PlannedSync {
                    basket_id: basket.basket_id,
                    desktop_path: desktop.path.clone(),
                    basket_path: basket.path.clone(),
                    display_name: display_shortcut_name(&desktop.path),
                    update_basket_copy,
                    desktop_modified: desktop.modified,
                },
            };
            next_order += 1;

            let replace = match per_basket.get(&basket_key) {
                None => true,
                Some(existing) => {
                    (
                        candidate.rank,
                        candidate.desktop_target_ok,
                        candidate.origin_matches_desktop_dir,
                        candidate.modified,
                    ) > (
                        existing.rank,
                        existing.desktop_target_ok,
                        existing.origin_matches_desktop_dir,
                        existing.modified,
                    )
                }
            };
            if replace {
                per_basket.insert(basket_key, candidate);
            }
        }
    }

    let mut winners: Vec<WinningCandidate> = per_basket.into_values().collect();
    winners.sort_by_key(|winner| winner.order);
    winners.into_iter().map(|winner| winner.planned).collect()
}

fn scan_shortcuts_in_dir(dir: &Path) -> Vec<ScannedShortcutFile> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !is_shortcut_path(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        found.push(ScannedShortcutFile {
            path,
            modified: meta.modified().ok(),
        });
    }
    found
}

impl DesktopManagementApplication {
    pub(crate) fn shortcut_sync_busy(&self) -> bool {
        self.shortcut_sync.busy()
    }

    pub(super) fn suppress_desktop_shortcuts(&mut self, paths: &[PathBuf]) {
        self.shortcut_sync.suppress_paths(paths);
    }

    pub(super) fn maybe_run_startup_shortcut_sync(&mut self, cx: &mut Context<Self>) {
        if self.shortcut_sync.startup_scanned
            || !self.settings.enabled
            || !self.settings.auto_sync_desktop_shortcuts
            || self.settings.baskets.is_empty()
        {
            return;
        }
        self.shortcut_sync.startup_scanned = true;
        self.trigger_shortcut_sync(false, cx);
    }

    pub(crate) fn trigger_shortcut_sync(&mut self, manual: bool, cx: &mut Context<Self>) {
        if !self.settings.enabled || self.settings.baskets.is_empty() {
            if manual {
                self.notify_toast(
                    "desktop-shortcut-sync-empty",
                    crate::notifications::NotificationLevel::Info,
                    "当前没有已启用的收纳筐，无需扫描桌面快捷方式。",
                    cx,
                );
            }
            return;
        }
        if !manual && !self.settings.auto_sync_desktop_shortcuts {
            return;
        }
        let Some(env) = self.environment.as_ref() else {
            if manual {
                self.notify_toast(
                    "desktop-shortcut-sync-no-env",
                    crate::notifications::NotificationLevel::Info,
                    "尚未获取桌面目录信息，请稍后再试。",
                    cx,
                );
            }
            return;
        };
        if !self.platform.is_connected() {
            return;
        }
        if self.shortcut_sync.busy()
            || self.pending_move.is_some()
            || self.restore_scan.is_some()
            || self.drag.as_ref().is_some_and(|drag| !drag.finished)
        {
            self.shortcut_sync.dirty = true;
            self.shortcut_sync.manual_pending |= manual;
            return;
        }

        let mut desktop_dirs = vec![PathBuf::from(&env.desktop_directory)];
        if let Some(pub_dir) = &env.public_desktop_directory {
            let candidate = PathBuf::from(pub_dir);
            if !desktop_dirs
                .iter()
                .any(|existing| storage::same_path(existing, &candidate))
            {
                desktop_dirs.push(candidate);
            }
        }
        let baskets: Vec<(Uuid, PathBuf, HashMap<String, PathBuf>)> = self
            .settings
            .baskets
            .iter()
            .map(|basket| {
                let origins = basket
                    .item_origins
                    .iter()
                    .map(|(name, dir)| (name.to_lowercase(), dir.clone()))
                    .collect();
                (basket.id, basket.directory.clone(), origins)
            })
            .collect();

        self.shortcut_sync.scanning = true;
        self.shortcut_sync.dirty = false;
        self.shortcut_sync.manual_pending = false;
        self.shortcut_sync.batch_manual = manual;
        self.shortcut_sync.batch_synced_names.clear();
        self.shortcut_sync.batch_access_denied_names.clear();
        cx.notify();

        cx.spawn(async move |owner, cx| {
            let (desktop_files, basket_files) = cx
                .background_executor()
                .spawn(async move {
                    let mut desktop_files = Vec::new();
                    for dir in &desktop_dirs {
                        desktop_files.extend(scan_shortcuts_in_dir(dir));
                    }
                    let mut basket_files = Vec::new();
                    for (basket_id, dir, origins) in &baskets {
                        for file in scan_shortcuts_in_dir(dir) {
                            let origin_dir = file_name_lower(&file.path)
                                .and_then(|name| origins.get(&name).cloned());
                            basket_files.push(BasketShortcutCandidate {
                                basket_id: *basket_id,
                                path: file.path,
                                origin_dir,
                                modified: file.modified,
                            });
                        }
                    }
                    (desktop_files, basket_files)
                })
                .await;
            let _ = owner.update(cx, |app, cx| {
                app.finish_shortcut_scan(desktop_files, basket_files, manual, cx);
            });
        })
        .detach();
    }

    fn finish_shortcut_scan(
        &mut self,
        desktop_files: Vec<ScannedShortcutFile>,
        basket_files: Vec<BasketShortcutCandidate>,
        manual: bool,
        cx: &mut Context<Self>,
    ) {
        self.shortcut_sync.scanning = false;
        let now = Instant::now();
        self.shortcut_sync.prune_suppressions(now);

        let desktop_files: Vec<_> = desktop_files
            .into_iter()
            .filter(|file| {
                if !manual && self.shortcut_sync.is_suppressed(&file.path, now) {
                    return false;
                }
                if !manual {
                    let key = storage::shell_path_string(&file.path).to_lowercase();
                    if let Some(reported_mtime) =
                        self.shortcut_sync.reported_access_denied.get(&key)
                        && *reported_mtime == file.modified
                    {
                        return false;
                    }
                }
                true
            })
            .collect();

        let (desktop_files, basket_files) =
            filter_same_name_candidates(desktop_files, basket_files);

        if desktop_files.is_empty() || basket_files.is_empty() || !self.platform.is_connected() {
            if manual {
                self.notify_toast(
                    "desktop-shortcut-sync-clean",
                    crate::notifications::NotificationLevel::Info,
                    "未发现与收纳筐重复的桌面快捷方式。",
                    cx,
                );
            }
            self.pump_dirty_shortcut_sync(cx);
            cx.notify();
            return;
        }

        let Some(env) = self.environment.as_ref() else {
            self.pump_dirty_shortcut_sync(cx);
            cx.notify();
            return;
        };
        let mut desktop_dirs = vec![PathBuf::from(&env.desktop_directory)];
        if let Some(pub_dir) = &env.public_desktop_directory {
            let candidate = PathBuf::from(pub_dir);
            if !desktop_dirs
                .iter()
                .any(|existing| storage::same_path(existing, &candidate))
            {
                desktop_dirs.push(candidate);
            }
        }

        let mut paths = Vec::with_capacity(
            (desktop_files.len() + basket_files.len()).min(MAX_INSPECT_SHORTCUTS),
        );
        for file in &desktop_files {
            if paths.len() < MAX_INSPECT_SHORTCUTS {
                paths.push(storage::shell_path_string(&file.path));
            }
        }
        for file in &basket_files {
            if paths.len() < MAX_INSPECT_SHORTCUTS {
                paths.push(storage::shell_path_string(&file.path));
            }
        }
        let receipt = Uuid::new_v4();
        let command = PlatformCommand::DesktopManagement(
            DesktopManagementCommand::InspectShortcuts(DesktopInspectShortcutsCommand { paths }),
        );
        if self
            .platform
            .send_command_with_id_correlated(command, receipt, receipt)
            .is_ok()
        {
            self.shortcut_sync.inspect_receipt = Some((
                receipt,
                PendingInspect {
                    desktop_dirs,
                    desktop_files,
                    basket_files,
                    manual,
                },
            ));
        } else {
            self.pump_dirty_shortcut_sync(cx);
        }
        cx.notify();
    }

    pub(super) fn handle_shortcut_sync_result(
        &mut self,
        correlation_id: Uuid,
        result: &PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .shortcut_sync
            .inspect_receipt
            .as_ref()
            .is_some_and(|(id, _)| *id == correlation_id)
        {
            let (_, pending) = self
                .shortcut_sync
                .inspect_receipt
                .take()
                .expect("inspect receipt");
            let reply = result
                .success
                .then(|| {
                    result.data.as_deref().and_then(|data| {
                        serde_json::from_str::<DesktopInspectShortcutsReply>(data).ok()
                    })
                })
                .flatten();
            let Some(reply) = reply else {
                tracing::warn!(
                    event = "desktop_management.shortcut_sync.inspect_failed",
                    correlation_id = %correlation_id,
                    native_error_code = ?result.native_error_code,
                    manual = pending.manual,
                    "shortcut metadata inspection failed; skipping duplicate sync"
                );
                if pending.manual {
                    self.notify_toast(
                        "desktop-shortcut-sync-inspect-failed",
                        crate::notifications::NotificationLevel::Error,
                        "无法读取快捷方式元数据，已跳过本次自动同步。",
                        cx,
                    );
                }
                self.pump_dirty_shortcut_sync(cx);
                cx.notify();
                return true;
            };
            let mut metadata = HashMap::with_capacity(reply.items.len());
            for item in reply.items {
                metadata.insert(item.path.to_lowercase(), item);
            }
            let planned = plan_duplicate_syncs(
                &pending.desktop_dirs,
                &pending.desktop_files,
                &pending.basket_files,
                &metadata,
            );
            tracing::info!(
                event = "desktop_management.shortcut_sync.planned",
                correlation_id = %correlation_id,
                candidate_count = pending.desktop_files.len(),
                matched_count = planned.len(),
                manual = pending.manual,
                "planned duplicate desktop shortcut sync"
            );
            if planned.is_empty() {
                if pending.manual {
                    self.notify_toast(
                        "desktop-shortcut-sync-clean",
                        crate::notifications::NotificationLevel::Info,
                        "未发现与收纳筐重复的桌面快捷方式。",
                        cx,
                    );
                }
                self.pump_dirty_shortcut_sync(cx);
            } else {
                self.shortcut_sync.sync_queue.extend(planned);
                self.pump_shortcut_sync_queue(cx);
            }
            cx.notify();
            return true;
        }

        if self
            .shortcut_sync
            .active_sync
            .as_ref()
            .is_some_and(|(id, _)| *id == correlation_id)
        {
            let (_, planned) = self
                .shortcut_sync
                .active_sync
                .take()
                .expect("active shortcut sync");
            let reply = result
                .success
                .then(|| {
                    result.data.as_deref().and_then(|data| {
                        serde_json::from_str::<DesktopSyncDuplicateShortcutReply>(data).ok()
                    })
                })
                .flatten();
            if let Some(reply) = reply {
                tracing::info!(
                    event = "desktop_management.shortcut_sync.item_completed",
                    correlation_id = %correlation_id,
                    basket_id = %planned.basket_id,
                    outcome = ?reply.outcome,
                    basket_updated = reply.basket_updated,
                    native_error_code = reply.native_error_code,
                    "completed duplicate desktop shortcut sync item"
                );
                if reply.basket_updated {
                    self.invalidate_drawer_icon(&planned.basket_path);
                    self.refresh(planned.basket_id, cx);
                }
                match reply.outcome {
                    DesktopShortcutSyncOutcome::Synced => {
                        let key = storage::shell_path_string(&planned.desktop_path).to_lowercase();
                        self.shortcut_sync.reported_access_denied.remove(&key);
                        self.shortcut_sync
                            .batch_synced_names
                            .push(planned.display_name);
                    }
                    DesktopShortcutSyncOutcome::AccessDenied => {
                        let key = storage::shell_path_string(&planned.desktop_path).to_lowercase();
                        self.shortcut_sync
                            .reported_access_denied
                            .insert(key, planned.desktop_modified);
                        self.shortcut_sync
                            .batch_access_denied_names
                            .push(planned.display_name);
                    }
                    DesktopShortcutSyncOutcome::NotFound
                    | DesktopShortcutSyncOutcome::Locked
                    | DesktopShortcutSyncOutcome::Failed => {}
                }
            }
            self.pump_shortcut_sync_queue(cx);
            cx.notify();
            return true;
        }
        false
    }

    fn pump_shortcut_sync_queue(&mut self, cx: &mut Context<Self>) {
        if self.shortcut_sync.active_sync.is_some() {
            return;
        }
        while let Some(planned) = self.shortcut_sync.sync_queue.pop_front() {
            if !self.platform.is_connected() {
                self.shortcut_sync.sync_queue.clear();
                break;
            }
            // Re-check suppression right before executing in case user dragged/restored mid-scan.
            if !self.shortcut_sync.batch_manual
                && self
                    .shortcut_sync
                    .is_suppressed(&planned.desktop_path, Instant::now())
            {
                continue;
            }
            let op_id = Uuid::new_v4();
            let command = PlatformCommand::DesktopManagement(
                DesktopManagementCommand::SyncDuplicateShortcut(
                    DesktopSyncDuplicateShortcutCommand {
                        version: 1,
                        operation_id: op_id,
                        desktop_path: storage::shell_path_string(&planned.desktop_path),
                        basket_path: storage::shell_path_string(&planned.basket_path),
                        update_basket_copy: planned.update_basket_copy,
                    },
                ),
            );
            if self
                .platform
                .send_command_with_id_correlated(command, op_id, op_id)
                .is_ok()
            {
                self.shortcut_sync.active_sync = Some((op_id, planned));
                return;
            }
        }
        self.finish_shortcut_sync_batch(cx);
    }

    fn finish_shortcut_sync_batch(&mut self, cx: &mut Context<Self>) {
        let synced = std::mem::take(&mut self.shortcut_sync.batch_synced_names);
        let denied = std::mem::take(&mut self.shortcut_sync.batch_access_denied_names);
        let manual = std::mem::replace(&mut self.shortcut_sync.batch_manual, false);

        if !synced.is_empty() {
            let message = if synced.len() == 1 {
                format!(
                    "已同步收纳筐快捷方式「{}」并将桌面重复项移至回收站。",
                    synced[0]
                )
            } else {
                format!(
                    "已同步 {} 个收纳筐快捷方式并将桌面重复项移至回收站。",
                    synced.len()
                )
            };
            self.notify_toast(
                "desktop-shortcut-sync-done",
                crate::notifications::NotificationLevel::Success,
                message,
                cx,
            );
        }
        if !denied.is_empty() {
            let message = if denied.len() == 1 {
                format!(
                    "已更新收纳筐中的「{}」；公共桌面副本需管理员权限清理。",
                    denied[0]
                )
            } else {
                format!(
                    "已更新 {} 个收纳筐快捷方式；公共桌面重复副本需管理员权限清理。",
                    denied.len()
                )
            };
            self.notify_toast(
                "desktop-shortcut-sync-denied",
                crate::notifications::NotificationLevel::Info,
                message,
                cx,
            );
        } else if synced.is_empty() && manual {
            self.notify_toast(
                "desktop-shortcut-sync-clean",
                crate::notifications::NotificationLevel::Info,
                "未发现需要清理的桌面重复快捷方式。",
                cx,
            );
        }
        self.pump_dirty_shortcut_sync(cx);
    }

    pub(super) fn pump_dirty_shortcut_sync(&mut self, cx: &mut Context<Self>) {
        if self.shortcut_sync.dirty && !self.shortcut_sync.busy() {
            let manual = self.shortcut_sync.manual_pending;
            self.shortcut_sync.dirty = false;
            self.shortcut_sync.manual_pending = false;
            self.trigger_shortcut_sync(manual, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(
        path: &str,
        target: Option<&str>,
        args: Option<&str>,
        aumid: Option<&str>,
        url: Option<&str>,
        target_exists: Option<bool>,
    ) -> (String, DesktopShortcutMetadata) {
        (
            path.to_lowercase(),
            DesktopShortcutMetadata {
                path: path.into(),
                target_path: target.map(str::to_owned),
                arguments: args.map(str::to_owned),
                app_user_model_id: aumid.map(str::to_owned),
                url: url.map(str::to_owned),
                target_exists,
            },
        )
    }

    #[test]
    fn matches_versioned_upgrade_shortcut_by_origin_and_marks_basket_for_update() {
        let desktop_dir = PathBuf::from(r"C:\Users\Alice\Desktop");
        let desktop_lnk = desktop_dir.join("WeChat.lnk");
        let basket_lnk = PathBuf::from(r"C:\Users\Alice\Documents\NxTools\Baskets\a\WeChat.lnk");
        let basket_id = Uuid::new_v4();

        let metadata: HashMap<_, _> = [
            meta(
                &desktop_lnk.to_string_lossy(),
                Some(r"C:\Program Files\Tencent\WeChat\4.0.2\WeChat.exe"),
                None,
                None,
                None,
                Some(true),
            ),
            meta(
                &basket_lnk.to_string_lossy(),
                Some(r"C:\Program Files\Tencent\WeChat\4.0.1\WeChat.exe"),
                None,
                None,
                None,
                Some(false),
            ),
        ]
        .into_iter()
        .collect();

        let planned = plan_duplicate_syncs(
            std::slice::from_ref(&desktop_dir),
            &[ScannedShortcutFile {
                path: desktop_lnk.clone(),
                modified: None,
            }],
            &[BasketShortcutCandidate {
                basket_id,
                path: basket_lnk.clone(),
                origin_dir: Some(desktop_dir.clone()),
                modified: None,
            }],
            &metadata,
        );
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].basket_id, basket_id);
        assert_eq!(planned[0].desktop_path, desktop_lnk);
        assert_eq!(planned[0].basket_path, basket_lnk);
        assert!(
            planned[0].update_basket_copy,
            "versioned upgrade must update basket shortcut copy before recycling desktop duplicate"
        );
    }

    #[test]
    fn never_matches_distinct_chrome_profiles_with_different_arguments() {
        let desktop_dir = PathBuf::from(r"C:\Users\Alice\Desktop");
        let work_lnk = desktop_dir.join("Chrome - Work.lnk");
        let personal_lnk =
            PathBuf::from(r"C:\Users\Alice\Documents\NxTools\Baskets\a\Chrome - Personal.lnk");

        let metadata: HashMap<_, _> = [
            meta(
                &work_lnk.to_string_lossy(),
                Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
                Some(r#"--profile-directory="Profile 2""#),
                None,
                None,
                Some(true),
            ),
            meta(
                &personal_lnk.to_string_lossy(),
                Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
                Some(r#"--profile-directory="Default""#),
                None,
                None,
                Some(true),
            ),
        ]
        .into_iter()
        .collect();

        let planned = plan_duplicate_syncs(
            &[desktop_dir],
            &[ScannedShortcutFile {
                path: work_lnk,
                modified: None,
            }],
            &[BasketShortcutCandidate {
                basket_id: Uuid::new_v4(),
                path: personal_lnk,
                origin_dir: None,
                modified: None,
            }],
            &metadata,
        );
        assert!(
            planned.is_empty(),
            "different Chrome profile shortcuts must never be merged"
        );
    }

    #[test]
    fn matches_same_name_url_shortcut_and_never_auto_recycles_different_name_shortcuts() {
        let desktop_dir = PathBuf::from(r"C:\Users\Public\Desktop");
        let new_lnk = desktop_dir.join("MyApp 2.0.lnk");
        let old_lnk = PathBuf::from(r"D:\Baskets\a\MyApp 1.0.lnk");
        let new_url = desktop_dir.join("Portal.url");
        let old_url = PathBuf::from(r"D:\Baskets\a\Portal.url");

        let metadata: HashMap<_, _> = [
            meta(
                &new_lnk.to_string_lossy(),
                Some(r"C:\Apps\MyApp\2.0\app.exe"),
                None,
                Some("com.squirrel.MyApp.MyApp"),
                None,
                Some(true),
            ),
            meta(
                &old_lnk.to_string_lossy(),
                Some(r"C:\Apps\MyApp\1.0\app.exe"),
                None,
                Some("com.squirrel.MyApp.MyApp"),
                None,
                Some(false),
            ),
            meta(
                &new_url.to_string_lossy(),
                None,
                None,
                None,
                Some("https://portal.example.com/"),
                None,
            ),
            meta(
                &old_url.to_string_lossy(),
                None,
                None,
                None,
                Some("HTTPS://PORTAL.EXAMPLE.COM/"),
                None,
            ),
        ]
        .into_iter()
        .collect();

        let planned = plan_duplicate_syncs(
            &[desktop_dir],
            &[
                ScannedShortcutFile {
                    path: new_lnk,
                    modified: None,
                },
                ScannedShortcutFile {
                    path: new_url.clone(),
                    modified: None,
                },
            ],
            &[
                BasketShortcutCandidate {
                    basket_id: Uuid::new_v4(),
                    path: old_lnk,
                    origin_dir: None,
                    modified: None,
                },
                BasketShortcutCandidate {
                    basket_id: Uuid::new_v4(),
                    path: old_url.clone(),
                    origin_dir: None,
                    modified: None,
                },
            ],
            &metadata,
        );
        assert_eq!(
            planned.len(),
            1,
            "different-filename shortcut must not be auto-recycled without confirmation"
        );
        assert_eq!(planned[0].desktop_path, new_url);
        assert_eq!(planned[0].basket_path, old_url);
        assert!(!planned[0].update_basket_copy);
    }

    #[test]
    fn skips_same_name_conflicting_targets_missing_metadata_and_different_name_same_target() {
        let desktop_dir = PathBuf::from(r"C:\Users\Alice\Desktop");
        let basket_id = Uuid::new_v4();

        // 1. Same name + desktop origin, but different live targets -> must NOT overwrite or recycle.
        let conflict_desktop = desktop_dir.join("Tool.lnk");
        let conflict_basket = PathBuf::from(r"D:\Baskets\a\Tool.lnk");
        let conflict_meta: HashMap<_, _> = [
            meta(
                &conflict_desktop.to_string_lossy(),
                Some(r"C:\Tools\NewTool\new_tool.exe"),
                None,
                None,
                None,
                Some(true),
            ),
            meta(
                &conflict_basket.to_string_lossy(),
                Some(r"C:\Tools\OldTool\old_tool.exe"),
                None,
                None,
                None,
                Some(true),
            ),
        ]
        .into_iter()
        .collect();
        assert!(
            plan_duplicate_syncs(
                std::slice::from_ref(&desktop_dir),
                &[ScannedShortcutFile {
                    path: conflict_desktop.clone(),
                    modified: None,
                }],
                &[BasketShortcutCandidate {
                    basket_id,
                    path: conflict_basket.clone(),
                    origin_dir: Some(desktop_dir.clone()),
                    modified: None,
                }],
                &conflict_meta,
            )
            .is_empty(),
            "same-name shortcuts with different live targets must never overwrite or recycle"
        );

        // 2. Missing metadata on either side (e.g. InspectShortcuts truncated/empty) -> must skip.
        let partial_meta: HashMap<_, _> = [meta(
            &conflict_desktop.to_string_lossy(),
            Some(r"C:\Tools\NewTool\new_tool.exe"),
            None,
            None,
            None,
            Some(true),
        )]
        .into_iter()
        .collect();
        for missing_meta in [HashMap::new(), partial_meta] {
            assert!(
                plan_duplicate_syncs(
                    std::slice::from_ref(&desktop_dir),
                    &[ScannedShortcutFile {
                        path: conflict_desktop.clone(),
                        modified: None,
                    }],
                    &[BasketShortcutCandidate {
                        basket_id,
                        path: conflict_basket.clone(),
                        origin_dir: Some(desktop_dir.clone()),
                        modified: None,
                    }],
                    &missing_meta,
                )
                .is_empty(),
                "missing or empty metadata must never trigger blind sync/recycle"
            );
        }

        // 3. Different filename pointing to identical target + args -> must NOT auto-recycle.
        let alias_desktop = desktop_dir.join("My Custom App Alias.lnk");
        let original_basket = PathBuf::from(r"D:\Baskets\a\App.lnk");
        let same_target_meta: HashMap<_, _> = [
            meta(
                &alias_desktop.to_string_lossy(),
                Some(r"C:\Apps\App\app.exe"),
                Some("--flag"),
                None,
                None,
                Some(true),
            ),
            meta(
                &original_basket.to_string_lossy(),
                Some(r"C:\Apps\App\app.exe"),
                Some("--flag"),
                None,
                None,
                Some(true),
            ),
        ]
        .into_iter()
        .collect();
        assert!(
            plan_duplicate_syncs(
                std::slice::from_ref(&desktop_dir),
                &[ScannedShortcutFile {
                    path: alias_desktop,
                    modified: None,
                }],
                &[BasketShortcutCandidate {
                    basket_id,
                    path: original_basket,
                    origin_dir: Some(desktop_dir.clone()),
                    modified: None,
                }],
                &same_target_meta,
            )
            .is_empty(),
            "different-filename shortcut with same target must not be auto-recycled"
        );
    }

    #[test]
    fn deduplicates_multiple_desktop_sources_pointing_to_the_same_basket_path() {
        let user_desktop = PathBuf::from(r"C:\Users\Alice\Desktop");
        let public_desktop = PathBuf::from(r"C:\Users\Public\Desktop");
        let user_lnk = user_desktop.join("WeChat.lnk");
        let public_lnk = public_desktop.join("WeChat.lnk");
        let basket_lnk = PathBuf::from(r"D:\Baskets\a\WeChat.lnk");
        let basket_id = Uuid::new_v4();

        let metadata: HashMap<_, _> = [
            meta(
                &public_lnk.to_string_lossy(),
                Some(r"C:\Apps\WeChat\4.0.2\WeChat.exe"),
                None,
                None,
                None,
                Some(true),
            ),
            meta(
                &user_lnk.to_string_lossy(),
                Some(r"C:\Apps\WeChat\4.0.2\WeChat.exe"),
                None,
                None,
                None,
                Some(true),
            ),
            meta(
                &basket_lnk.to_string_lossy(),
                Some(r"C:\Apps\WeChat\4.0.1\WeChat.exe"),
                None,
                None,
                None,
                Some(false),
            ),
        ]
        .into_iter()
        .collect();

        let older = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let newer = SystemTime::UNIX_EPOCH + Duration::from_secs(200);
        let planned = plan_duplicate_syncs(
            &[user_desktop.clone(), public_desktop],
            &[
                ScannedShortcutFile {
                    path: public_lnk,
                    modified: Some(newer),
                },
                ScannedShortcutFile {
                    path: user_lnk.clone(),
                    modified: Some(older),
                },
            ],
            &[BasketShortcutCandidate {
                basket_id,
                path: basket_lnk.clone(),
                origin_dir: Some(user_desktop),
                modified: None,
            }],
            &metadata,
        );
        assert_eq!(
            planned.len(),
            1,
            "at most one sync plan may target a given basket_path per batch"
        );
        assert_eq!(planned[0].basket_path, basket_lnk);
        assert_eq!(
            planned[0].desktop_path, user_lnk,
            "origin-matching desktop shortcut should win deduplication"
        );
    }

    #[test]
    fn ignores_generic_shell_launchers_with_different_names_and_empty_args() {
        let desktop_dir = PathBuf::from(r"C:\Users\Alice\Desktop");
        let desktop_lnk = desktop_dir.join("Terminal A.lnk");
        let basket_lnk = PathBuf::from(r"D:\Baskets\a\Terminal B.lnk");
        let metadata: HashMap<_, _> = [
            meta(
                &desktop_lnk.to_string_lossy(),
                Some(r"C:\Windows\System32\cmd.exe"),
                None,
                None,
                None,
                Some(true),
            ),
            meta(
                &basket_lnk.to_string_lossy(),
                Some(r"C:\Windows\System32\cmd.exe"),
                None,
                None,
                None,
                Some(true),
            ),
        ]
        .into_iter()
        .collect();

        let planned = plan_duplicate_syncs(
            &[desktop_dir],
            &[ScannedShortcutFile {
                path: desktop_lnk,
                modified: None,
            }],
            &[BasketShortcutCandidate {
                basket_id: Uuid::new_v4(),
                path: basket_lnk,
                origin_dir: None,
                modified: None,
            }],
            &metadata,
        );
        assert!(planned.is_empty());
    }

    #[test]
    fn filter_same_name_candidates_intersects_filenames_before_inspect_limit() {
        let basket_id = Uuid::new_v4();
        let mut desktop_files: Vec<_> = (0..600)
            .map(|idx| ScannedShortcutFile {
                path: PathBuf::from(format!(r"C:\Users\Alice\Desktop\DesktopOnly{idx:03}.lnk")),
                modified: None,
            })
            .collect();
        desktop_files.push(ScannedShortcutFile {
            path: PathBuf::from(r"C:\Users\Alice\Desktop\WeChat.lnk"),
            modified: None,
        });
        let mut basket_files: Vec<_> = (0..600)
            .map(|idx| BasketShortcutCandidate {
                basket_id,
                path: PathBuf::from(format!(r"D:\Baskets\a\BasketOnly{idx:03}.lnk")),
                origin_dir: None,
                modified: None,
            })
            .collect();
        basket_files.push(BasketShortcutCandidate {
            basket_id,
            path: PathBuf::from(r"D:\Baskets\a\wechat.lnk"),
            origin_dir: None,
            modified: None,
        });

        let (matched_desktop, matched_basket) =
            filter_same_name_candidates(desktop_files, basket_files);
        assert_eq!(matched_desktop.len(), 1);
        assert_eq!(matched_basket.len(), 1);
        assert_eq!(
            file_name_lower(&matched_desktop[0].path).as_deref(),
            Some("wechat.lnk")
        );
        assert_eq!(
            file_name_lower(&matched_basket[0].path).as_deref(),
            Some("wechat.lnk")
        );
        assert!(matched_desktop.len() + matched_basket.len() <= MAX_INSPECT_SHORTCUTS);

        // Disjoint sets must return empty so InspectShortcuts is skipped altogether.
        let (empty_desktop, empty_basket) = filter_same_name_candidates(
            vec![ScannedShortcutFile {
                path: PathBuf::from(r"C:\Users\Alice\Desktop\OnlyA.lnk"),
                modified: None,
            }],
            vec![BasketShortcutCandidate {
                basket_id,
                path: PathBuf::from(r"D:\Baskets\a\OnlyB.lnk"),
                origin_dir: None,
                modified: None,
            }],
        );
        assert!(empty_desktop.is_empty());
        assert!(empty_basket.is_empty());
    }
}
