//! On-demand inventory and single-use cleanup previews owned by the current Settings window.
use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use uuid::Uuid;

mod files;
mod presentation;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Center {
    report: Option<files::Overview>,
    work: Option<Work>,
    outcome: Option<files::Outcome>,
    message: Option<&'static str>,
    opening: Option<Uuid>,
}

struct Work {
    id: Uuid,
    cleaning: bool,
    stop: Arc<AtomicBool>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Center {
    pub(super) fn busy(&self) -> bool {
        self.work.is_some()
    }

    fn take_preview(&mut self, id: Uuid) -> Option<Vec<files::Candidate>> {
        if self.busy() || self.report.as_ref()?.id != id {
            return None;
        }
        Some(self.report.take()?.candidates)
    }
}

struct Sources {
    paths: nxtools_core::AppPaths,
    clipboard: Option<PathBuf>,
    downloads: Option<nxtools_download::WeakDownloadEngine>,
}

impl Sources {
    fn inventory(self) -> files::Inventory {
        let archive = AppConfig::load_from(&self.paths.config_file())
            .ok()
            .map(|config| {
                let base = config.archive.temp.base_directory;
                if base.is_empty() {
                    self.paths.cache_dir.join("archive").join("sessions")
                } else {
                    PathBuf::from(base)
                        .join("NxTools.Next")
                        .join("archive")
                        .join("sessions")
                }
            });
        let index = std::env::var_os("PROGRAMDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
            .join("NxTools")
            .join("NxTools.Next")
            .join("indexer");
        let downloads = self.downloads.and_then(|engine| {
            let mut artifacts = files::Artifacts::default();
            for task in engine.upgrade()?.tasks().ok()? {
                artifacts.finals.extend(task.final_path);
                if task.has_final_artifact {
                    artifacts.finals.extend(task.temporary_path);
                } else {
                    artifacts.partials.extend(task.temporary_path);
                }
            }
            Some(artifacts)
        });
        files::Inventory {
            paths: self.paths,
            clipboard: self.clipboard,
            archive,
            index,
            downloads,
        }
    }
}

impl NetworkSettingsView {
    fn run_storage(&mut self, confirmed: Option<Uuid>, cx: &mut Context<Self>) {
        if self.saving || self.storage.busy() {
            return;
        }
        let app = self.application.read(cx);
        if app.active_view.as_ref().and_then(WeakEntity::upgrade) != Some(cx.entity()) {
            return;
        }
        let Some(paths) = app.data_paths.clone() else {
            self.storage.message = Some("无法确定数据目录，请检查设置后重试。");
            cx.notify();
            return;
        };
        let sources = Sources {
            paths,
            clipboard: app
                .clipboard
                .as_ref()
                .and_then(WeakEntity::upgrade)
                .map(|owner| owner.read(cx).clipboard_worker_handle().database_path()),
            downloads: app.storage_downloads.clone(),
        };
        let candidates = match confirmed {
            Some(id) => {
                let Some(items) = self.storage.take_preview(id) else {
                    return;
                };
                Some(items)
            }
            None => None,
        };
        let id = confirmed.unwrap_or_else(Uuid::new_v4);
        let stop = Arc::new(AtomicBool::new(false));
        let cleaning = candidates.is_some();
        self.storage.report = None;
        self.storage.outcome = None;
        self.storage.message = None;
        self.storage.work = Some(Work {
            id,
            cleaning,
            stop: stop.clone(),
        });
        let started = Instant::now();
        info!(event = "storage.started", correlation_id = %id, cleaning, "storage operation accepted");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (report, outcome) = cx.background_executor().spawn(async move {
                let inventory = sources.inventory();
                if let Some(items) = candidates {
                    let result = inventory.cleanup(&items, &stop);
                    info!(event = "storage.cleanup.completed", correlation_id = %id,
                        cancelled = result.cancelled, deleted = result.deleted, released = result.released,
                        failed = result.failed, skipped = result.skipped, native_error_code = result.native_error,
                        elapsed_ms = started.elapsed().as_millis() as u64, "storage cleanup finished");
                    (None, Some(result))
                } else {
                    let mut report = inventory.scan(&stop);
                    if let Some(report) = &mut report {
                        report.id = id;
                        info!(event = "storage.scan.completed", correlation_id = %id,
                            occupied = report.occupied(), reclaimable = report.reclaimable(),
                            candidates = report.candidates.len(), native_error_code = report.native_error,
                            errors = report.rows.iter().map(|row| row.errors).sum::<usize>(),
                            elapsed_ms = started.elapsed().as_millis() as u64, "storage scan finished");
                    } else {
                        info!(event = "storage.scan.cancelled", correlation_id = %id,
                            elapsed_ms = started.elapsed().as_millis() as u64, "storage scan cancelled");
                    }
                    (report, None)
                }
            }).await;
            let _ = this.update(cx, |view, cx| {
                let center = &mut view.storage;
                let Some(work) = &center.work else { return };
                if work.id != id {
                    return;
                }
                if !cleaning && work.stop.load(Ordering::Relaxed) {
                    center.message = Some("扫描已取消，请重新扫描。");
                } else {
                    center.report = report;
                    center.outcome = outcome;
                }
                center.work = None;
                cx.notify();
            });
        }).detach();
    }

    fn open_storage_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.storage.opening.is_some() {
            return;
        }
        let id = Uuid::new_v4();
        self.storage.opening = Some(id);
        self.storage.message = None;
        let app = self.application.clone();
        let view = cx.entity().downgrade();
        cx.defer(move |cx| {
            app.update(cx, |app, cx| {
                if view.upgrade() != app.active_view.as_ref().and_then(WeakEntity::upgrade)
                    || app.window.is_none()
                {
                    return;
                }
                app.storage_folder = Some(PendingFolder { id, view, started: Instant::now() });
                let command = PlatformCommand::OpenShellTarget(nxtools_protocol::OpenShellTargetCommand {
                    target: path.to_string_lossy().trim_start_matches(r"\\?\").to_owned(),
                    action: nxtools_protocol::ShellOpenAction::OpenInExplorer,
                });
                let queued = app.platform.as_ref().is_some_and(|bridge| {
                    bridge.send_command_with_id_correlated(command, id, id).is_ok()
                });
                info!(event = "storage.folder.started", correlation_id = %id, queued, "open storage folder");
                if !queued {
                    app.finish_storage_folder(id, "unavailable", None, cx);
                    return;
                }
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(30)).await;
                    let _ = this.update(cx, |app, cx| app.finish_storage_folder(id, "timeout", None, cx));
                }).detach();
            });
        });
        cx.notify();
    }
}

pub(super) struct PendingFolder {
    id: Uuid,
    view: WeakEntity<NetworkSettingsView>,
    started: Instant,
}

impl NetworkSettingsApplication {
    pub(crate) fn bind_storage_downloads(&mut self, engine: nxtools_download::WeakDownloadEngine) {
        self.storage_downloads = Some(engine);
    }

    pub(super) fn retire_storage(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.active_view.as_ref().and_then(WeakEntity::upgrade)
            && let Some(work) = &view.read(cx).storage.work
        {
            work.stop.store(true, Ordering::Relaxed);
        }
        if let Some(pending) = &self.storage_folder {
            self.finish_storage_folder(pending.id, "closed", None, cx);
        }
    }

    pub(super) fn handle_storage_folder(
        &mut self,
        notification: &PlatformNotification,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pending) = &self.storage_folder else {
            return false;
        };
        match notification {
            PlatformNotification::CommandResult {
                correlation_id,
                result,
            } if *correlation_id == pending.id => {
                let reason = if result.success { "opened" } else { "failed" };
                self.finish_storage_folder(pending.id, reason, result.native_error_code, cx);
                true
            }
            PlatformNotification::Disconnected { .. } => {
                self.finish_storage_folder(pending.id, "disconnected", None, cx);
                false
            }
            _ => false,
        }
    }

    fn finish_storage_folder(
        &mut self,
        id: Uuid,
        reason: &'static str,
        native_error_code: Option<i32>,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.storage_folder.take_if(|pending| pending.id == id) else {
            return;
        };
        info!(event = "storage.folder.completed", correlation_id = %id, reason, native_error_code,
            elapsed_ms = pending.started.elapsed().as_millis() as u64, "folder request finished");
        if reason != "closed" {
            cx.defer(move |cx| {
                let _ = pending.view.update(cx, |view, cx| {
                    if view.storage.opening == Some(id) {
                        view.storage.opening = None;
                        if reason != "opened" {
                            view.storage.message =
                                Some("无法打开目录，请检查目录权限和 Windows 连接后重试。");
                        }
                        cx.notify();
                    }
                });
            });
        }
    }
}
