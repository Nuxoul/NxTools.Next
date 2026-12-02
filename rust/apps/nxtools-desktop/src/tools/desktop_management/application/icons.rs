use super::*;
use std::collections::HashSet;
use std::path::Path;

const DRAWER_ICON_MAX_IN_FLIGHT: usize = 4;
const DRAWER_ICON_MAX_TRANSIENT_RETRIES: u8 = 3;

#[derive(Default)]
pub(super) struct DrawerIcons {
    cache: HashMap<PathBuf, PathBuf>,
    failed: HashSet<PathBuf>,
    retries: HashMap<PathBuf, u8>,
    pending: HashMap<Uuid, (PathBuf, Uuid, bool)>,
    completed_count: u64,
}

fn is_transient_icon_error(result: &nxtools_protocol::PlatformCommandResult) -> bool {
    matches!(
        result.error.as_deref(),
        Some("shell_icon_sta_unavailable" | "shell_icon_cancelled" | "timeout")
    ) || matches!(result.native_error_code, Some(995 | 1460))
}

impl DesktopManagementApplication {
    pub(crate) fn drawer_icon(&self, path: &Path) -> Option<&PathBuf> {
        self.icons.cache.get(path)
    }
    pub(crate) fn drawer_icon_completed_count(&self) -> u64 {
        self.icons.completed_count
    }
    pub(crate) fn drawer_icon_missing(&self, path: &Path) -> bool {
        !self.icons.cache.contains_key(path)
            && !self.icons.failed.contains(path)
            && !self
                .icons
                .pending
                .values()
                .any(|(pending, _, _)| pending == path)
    }
    pub(super) fn invalidate_drawer_icon(&mut self, path: &Path) {
        self.icons.cache.remove(path);
        self.icons.failed.remove(path);
        self.icons.retries.remove(path);
    }
    pub(super) fn clear_failed_icons_for_directory(&mut self, directory: &Path) {
        self.icons.failed.retain(|path| {
            path.parent()
                .is_none_or(|parent| !storage::same_path(parent, directory))
        });
        self.icons.retries.retain(|path, _| {
            path.parent()
                .is_none_or(|parent| !storage::same_path(parent, directory))
        });
    }
    pub(crate) fn request_drawer_icons(
        &mut self,
        basket: Uuid,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.snapshots.get(&basket) else {
            return;
        };
        if !self.platform.is_connected() {
            return;
        }
        if self.icons.cache.len() >= 256 {
            self.icons.cache.retain(|path, _| paths.contains(path));
        }
        if self.icons.failed.len() >= 256 {
            self.icons.failed.retain(|path| paths.contains(path));
            self.icons.retries.retain(|path, _| paths.contains(path));
        }
        for path in paths.into_iter().take(128) {
            if self.icons.pending.len() >= DRAWER_ICON_MAX_IN_FLIGHT {
                break;
            }
            if !snapshot.entries.iter().any(|entry| entry.path == path)
                || self.icons.cache.contains_key(&path)
                || self.icons.failed.contains(&path)
                || self
                    .icons
                    .pending
                    .values()
                    .any(|(pending, _, _)| pending == &path)
            {
                continue;
            }
            let id = Uuid::new_v4();
            self.icons
                .pending
                .insert(id, (path.clone(), self.session, false));
            if self
                .platform
                .send_command_with_id(
                    PlatformCommand::ExtractShellIcon(nxtools_protocol::ExtractShellIconCommand {
                        target: storage::shell_path_string(&path),
                        size: 32,
                    }),
                    id,
                )
                .is_err()
            {
                self.icons.pending.remove(&id);
                let attempts = self.icons.retries.entry(path.clone()).or_insert(0);
                *attempts = attempts.saturating_add(1);
                if *attempts >= DRAWER_ICON_MAX_TRANSIENT_RETRIES {
                    self.icons.failed.insert(path);
                }
            }
        }
        let _ = cx;
    }
    pub(super) fn icon_result(
        &mut self,
        id: Uuid,
        result: &nxtools_protocol::PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((_, _, validating)) = self.icons.pending.get_mut(&id) else {
            return false;
        };
        if *validating {
            return true;
        }
        *validating = true;
        let path = result
            .success
            .then(|| result.data.as_deref().map(PathBuf::from))
            .flatten();
        let transient = !result.success && is_transient_icon_error(result);
        let native_error_code = result.native_error_code;
        cx.spawn(async move |this, cx| {
            let path = cx
                .background_executor()
                .spawn(async move {
                    path.filter(|path| crate::icons::shell_icon_path_is_renderable(path))
                })
                .await;
            let _ = this.update(cx, |owner, cx| {
                let Some((target, session, _)) = owner.icons.pending.remove(&id) else {
                    return;
                };
                if owner.session != session {
                    return;
                }
                let success = path.is_some();
                if let Some(path) = path {
                    owner.icons.retries.remove(&target);
                    owner.icons.failed.remove(&target);
                    owner.icons.cache.insert(target, path);
                } else if transient {
                    let attempts = owner.icons.retries.entry(target.clone()).or_insert(0);
                    *attempts = attempts.saturating_add(1);
                    if *attempts >= DRAWER_ICON_MAX_TRANSIENT_RETRIES {
                        owner.icons.failed.insert(target);
                    }
                } else {
                    owner.icons.failed.insert(target);
                }
                owner.icons.completed_count = owner.icons.completed_count.wrapping_add(1);
                tracing::debug!(
                    event = "desktop_management.icon.completed",
                    correlation_id = %id,
                    success,
                    transient,
                    native_error_code,
                    "desktop Shell icon completed"
                );
                cx.notify();
            });
        })
        .detach();
        true
    }
    pub(super) fn retire_icons(&mut self) {
        self.icons.pending.clear();
        self.icons.failed.clear();
        self.icons.retries.clear();
    }
}
