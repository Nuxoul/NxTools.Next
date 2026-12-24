use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use tracing::{info, warn};

use super::{
    DownloadEngine, DownloadEngineError, EngineTaskState, now_unix_ms, remove_path_if_exists,
};
use crate::{
    DownloadEvent, DownloadRequestError, DownloadStatus, DownloadStorageCapacityError,
    DownloadStorageRequirement, DownloadTaskId, HttpDownloadError, is_safe_windows_file_name,
};

const MOVE_COPY_BUFFER_BYTES: usize = 256 * 1024;
#[cfg(windows)]
const ERROR_NOT_SAME_DEVICE: i32 = 17;

pub(super) fn can_move_task_directory(state: &EngineTaskState) -> bool {
    state.task.request().media.is_none()
        && !state.transfer.final_committed
        && state.control.is_none()
        && state.paused_url_replacement.is_none()
        && matches!(
            state.task.status(),
            DownloadStatus::Created
                | DownloadStatus::Waiting
                | DownloadStatus::Paused
                | DownloadStatus::Failed
        )
}

pub(super) fn can_rename_task_file(state: &EngineTaskState) -> bool {
    !matches!(
        state.task.request().media,
        Some(crate::DownloadRequestMedia::RemoteZip(_))
    ) && !state.transfer.final_committed
        && matches!(
            state.task.status(),
            DownloadStatus::Created
                | DownloadStatus::Waiting
                | DownloadStatus::Paused
                | DownloadStatus::Failed
                | DownloadStatus::Probing
                | DownloadStatus::Downloading
        )
}

pub(super) fn resolve_commit_final_path(state: &EngineTaskState, fallback: PathBuf) -> PathBuf {
    if let Some(file_name) = state.task.request().file_name.as_deref()
        && is_safe_windows_file_name(file_name)
    {
        return state.task.request().save_directory.join(file_name);
    }
    fallback
}

fn normalized_directory_key(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    crate::organization::windows_path_key(&resolved)
}

fn is_cross_device_error(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::CrossesDevices {
        return true;
    }
    #[cfg(windows)]
    {
        error.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn ensure_writable_directory(target_directory: &Path) -> Result<(), io::Error> {
    if let Ok(metadata) = std::fs::metadata(target_directory) {
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "target save directory path is an existing file",
            ));
        }
    } else {
        std::fs::create_dir_all(target_directory)?;
    }
    let probe_path =
        target_directory.join(format!(".nxtools-move-probe-{}.tmp", uuid::Uuid::new_v4()));
    let probe_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path)?;
    drop(probe_file);
    let _ = remove_path_if_exists(&probe_path);
    Ok(())
}

pub(super) fn copy_and_verify_temp_file(
    source: &Path,
    destination: &Path,
) -> Result<u64, io::Error> {
    let mut reader = File::open(source)?;
    let expected_len = reader.metadata()?.len();
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let mut buffer = vec![0_u8; MOVE_COPY_BUFFER_BYTES];
    let mut copied = 0_u64;
    let copy_result = (|| -> Result<u64, io::Error> {
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            writer.write_all(&buffer[..read])?;
            copied = copied.saturating_add(read as u64);
        }
        writer.sync_all()?;
        if copied != expected_len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "copied temporary artifact length did not match source file length",
            ));
        }
        Ok(copied)
    })();
    if let Err(error) = copy_result {
        drop(writer);
        let _ = remove_path_if_exists(destination);
        return Err(error);
    }
    Ok(copied)
}

fn updated_path_in_directory(
    existing: Option<&PathBuf>,
    target_directory: &Path,
) -> Option<PathBuf> {
    existing
        .and_then(|path| path.file_name())
        .map(|name| target_directory.join(name))
}

impl DownloadEngine {
    pub fn move_task_directory(
        &self,
        task_id: DownloadTaskId,
        target_directory: PathBuf,
    ) -> Result<(), DownloadEngineError> {
        self.move_task_directory_correlated(task_id, target_directory, uuid::Uuid::new_v4())
    }

    pub fn rename_task_file(
        &self,
        task_id: DownloadTaskId,
        file_name: String,
    ) -> Result<(), DownloadEngineError> {
        self.rename_task_file_correlated(task_id, file_name, uuid::Uuid::new_v4())
    }

    pub(crate) fn move_task_directory_correlated(
        &self,
        task_id: DownloadTaskId,
        target_directory: PathBuf,
        correlation_id: uuid::Uuid,
    ) -> Result<(), DownloadEngineError> {
        let started_at = Instant::now();
        info!(
            event = "download.task.move_directory.started",
            %correlation_id,
            task_id = %task_id.as_uuid(),
            "download task directory move started"
        );
        let outcome = self.move_task_directory_inner(task_id, target_directory, correlation_id);
        match outcome {
            Ok(summary) => {
                if summary.reschedule_after_move
                    && let Ok(queue_id) = self.inner.store.queue_id_for_task(task_id)
                    && let Err(error) = self.schedule_queue(&queue_id, correlation_id)
                {
                    warn!(
                        event = "download.task.move_directory.reschedule_deferred",
                        %correlation_id,
                        task_id = %task_id.as_uuid(),
                        queue_id,
                        error = %error,
                        "moved space-waiting task remains eligible for queue refill"
                    );
                }
                info!(
                    event = "download.task.move_directory.completed",
                    %correlation_id,
                    task_id = %task_id.as_uuid(),
                    same_directory = summary.same_directory,
                    migrated_temp_file = summary.migrated_temp_file,
                    cross_device = summary.cross_device,
                    elapsed_ms = started_at.elapsed().as_millis(),
                    "download task directory move completed"
                );
                Ok(())
            }
            Err(error) => {
                warn!(
                    event = "download.task.move_directory.failed",
                    %correlation_id,
                    task_id = %task_id.as_uuid(),
                    fault_code = ?error.fault().code,
                    native_error_code = error.native_os_error(),
                    elapsed_ms = started_at.elapsed().as_millis(),
                    "download task directory move failed"
                );
                Err(error)
            }
        }
    }

    fn move_task_directory_inner(
        &self,
        task_id: DownloadTaskId,
        target_directory: PathBuf,
        correlation_id: uuid::Uuid,
    ) -> Result<MoveDirectorySummary, DownloadEngineError> {
        if target_directory.as_os_str().is_empty() {
            return Err(DownloadRequestError::MissingSaveDirectory.into());
        }

        let (current_directory, existing_temp, temp_exists_on_disk) = {
            let tasks = self.inner.lock_tasks()?;
            let state = tasks
                .get(&task_id)
                .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
            if !can_move_task_directory(state) {
                return Err(DownloadEngineError::InvalidAction {
                    task_id,
                    action: "move_directory",
                    status: state.task.status(),
                });
            }
            let temp = state.transfer.temporary_path.clone();
            let exists = temp.as_ref().is_some_and(|path| path.exists());
            (state.task.request().save_directory.clone(), temp, exists)
        };

        if normalized_directory_key(&current_directory)
            == normalized_directory_key(&target_directory)
        {
            return Ok(MoveDirectorySummary {
                same_directory: true,
                migrated_temp_file: false,
                cross_device: false,
                reschedule_after_move: false,
            });
        }

        ensure_writable_directory(&target_directory)?;

        if normalized_directory_key(&current_directory)
            == normalized_directory_key(&target_directory)
        {
            return Ok(MoveDirectorySummary {
                same_directory: true,
                migrated_temp_file: false,
                cross_device: false,
                reschedule_after_move: false,
            });
        }

        let target_temp = updated_path_in_directory(existing_temp.as_ref(), &target_directory);
        if temp_exists_on_disk
            && let Some(new_temp) = target_temp.as_ref()
            && new_temp.exists()
        {
            return Err(HttpDownloadError::DestinationExists(new_temp.clone()).into());
        }

        // Fast path: attempt same-volume rename or metadata-only update under lock.
        let need_cross_device_copy = {
            let mut tasks = self.inner.lock_tasks()?;
            let state = tasks
                .get_mut(&task_id)
                .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
            if !can_move_task_directory(state) {
                return Err(DownloadEngineError::InvalidAction {
                    task_id,
                    action: "move_directory",
                    status: state.task.status(),
                });
            }
            let current_temp = state.transfer.temporary_path.clone();
            let next_temp = updated_path_in_directory(current_temp.as_ref(), &target_directory);
            let current_temp_exists = current_temp.as_ref().is_some_and(|path| path.exists());

            if current_temp_exists {
                let old_temp = current_temp
                    .as_ref()
                    .expect("existing temp file implies temporary_path");
                let new_temp = next_temp
                    .as_ref()
                    .expect("existing temp file has a file name");
                if new_temp.exists() {
                    return Err(HttpDownloadError::DestinationExists(new_temp.clone()).into());
                }
                match std::fs::rename(old_temp, new_temp) {
                    Ok(()) => {
                        let was_waiting_for_space = state.waiting_for_space_bytes.is_some();
                        let mut committed = state.clone();
                        apply_moved_directory(&mut committed, &target_directory);
                        if let Err(error) = self.inner.persist(&mut committed) {
                            let _ = std::fs::rename(new_temp, old_temp);
                            return Err(error);
                        }
                        *state = committed;
                        let task = Box::new(state.task.clone());
                        drop(tasks);
                        self.inner.emit(DownloadEvent::TaskChanged { task });
                        return Ok(MoveDirectorySummary {
                            same_directory: false,
                            migrated_temp_file: true,
                            cross_device: false,
                            reschedule_after_move: was_waiting_for_space,
                        });
                    }
                    Err(error) if is_cross_device_error(&error) => {
                        Some((old_temp.clone(), new_temp.clone()))
                    }
                    Err(error) => return Err(error.into()),
                }
            } else {
                let was_waiting_for_space = state.waiting_for_space_bytes.is_some();
                let mut committed = state.clone();
                apply_moved_directory(&mut committed, &target_directory);
                self.inner.persist(&mut committed)?;
                *state = committed;
                let task = Box::new(state.task.clone());
                drop(tasks);
                self.inner.emit(DownloadEvent::TaskChanged { task });
                return Ok(MoveDirectorySummary {
                    same_directory: false,
                    migrated_temp_file: false,
                    cross_device: false,
                    reschedule_after_move: was_waiting_for_space,
                });
            }
        };

        // Cross-device copy path: check target space, stream-copy + verify off lock,
        // re-validate task eligibility under lock, persist DB first, then delete source temp file.
        if let Some((old_temp, new_temp)) = need_cross_device_copy {
            let source_len = std::fs::metadata(&old_temp)?.len();
            if let Some(available_bytes) =
                self.inner.capacity_probe.available_space(&target_directory)
            {
                let requirement = DownloadStorageRequirement::for_transfer(source_len, 0)?;
                if let Err(DownloadStorageCapacityError::Insufficient {
                    available_bytes,
                    required_bytes,
                }) = requirement.ensure_available(available_bytes)
                {
                    return Err(HttpDownloadError::InsufficientDiskSpace {
                        available_bytes,
                        required_bytes,
                    }
                    .into());
                }
            }

            copy_and_verify_temp_file(&old_temp, &new_temp)?;

            let committed_task = {
                let mut tasks = self.inner.lock_tasks()?;
                let Some(state) = tasks.get_mut(&task_id) else {
                    let _ = remove_path_if_exists(&new_temp);
                    return Err(DownloadEngineError::TaskNotFound(task_id));
                };
                if !can_move_task_directory(state)
                    || state.transfer.temporary_path.as_ref() != Some(&old_temp)
                {
                    let status = state.task.status();
                    drop(tasks);
                    let _ = remove_path_if_exists(&new_temp);
                    return Err(DownloadEngineError::InvalidAction {
                        task_id,
                        action: "move_directory",
                        status,
                    });
                }
                let was_waiting_for_space = state.waiting_for_space_bytes.is_some();
                let mut committed = state.clone();
                apply_moved_directory(&mut committed, &target_directory);
                if let Err(error) = self.inner.persist(&mut committed) {
                    drop(tasks);
                    let _ = remove_path_if_exists(&new_temp);
                    return Err(error);
                }
                *state = committed;
                (Box::new(state.task.clone()), was_waiting_for_space)
            };

            if let Err(error) = remove_path_if_exists(&old_temp) {
                warn!(
                    event = "download.task.move_directory.source_cleanup_failed",
                    %correlation_id,
                    task_id = %task_id.as_uuid(),
                    native_error_code = error.raw_os_error(),
                    "original temporary artifact could not be removed after cross-device move"
                );
            }
            self.inner.emit(DownloadEvent::TaskChanged {
                task: committed_task.0,
            });
            return Ok(MoveDirectorySummary {
                same_directory: false,
                migrated_temp_file: true,
                cross_device: true,
                reschedule_after_move: committed_task.1,
            });
        }

        Ok(MoveDirectorySummary {
            same_directory: false,
            migrated_temp_file: false,
            cross_device: false,
            reschedule_after_move: false,
        })
    }

    pub(crate) fn rename_task_file_correlated(
        &self,
        task_id: DownloadTaskId,
        file_name: String,
        correlation_id: uuid::Uuid,
    ) -> Result<(), DownloadEngineError> {
        let started_at = Instant::now();
        info!(
            event = "download.task.rename_file.started",
            %correlation_id,
            task_id = %task_id.as_uuid(),
            "download task rename started"
        );
        let outcome = self.rename_task_file_inner(task_id, file_name);
        match outcome {
            Ok((deferred, unchanged)) => {
                info!(
                    event = "download.task.rename_file.completed",
                    %correlation_id,
                    task_id = %task_id.as_uuid(),
                    deferred,
                    unchanged,
                    elapsed_ms = started_at.elapsed().as_millis(),
                    "download task rename completed"
                );
                Ok(())
            }
            Err(error) => {
                warn!(
                    event = "download.task.rename_file.failed",
                    %correlation_id,
                    task_id = %task_id.as_uuid(),
                    fault_code = ?error.fault().code,
                    native_error_code = error.native_os_error(),
                    elapsed_ms = started_at.elapsed().as_millis(),
                    "download task rename failed"
                );
                Err(error)
            }
        }
    }

    fn rename_task_file_inner(
        &self,
        task_id: DownloadTaskId,
        file_name: String,
    ) -> Result<(bool, bool), DownloadEngineError> {
        if file_name.trim().is_empty() || !is_safe_windows_file_name(&file_name) {
            return Err(DownloadRequestError::InvalidFileName.into());
        }

        let (task, deferred, unchanged) = {
            let mut tasks = self.inner.lock_tasks()?;
            let state = tasks
                .get_mut(&task_id)
                .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
            if !can_rename_task_file(state) {
                return Err(DownloadEngineError::InvalidAction {
                    task_id,
                    action: "rename_file",
                    status: state.task.status(),
                });
            }
            let deferred = matches!(
                state.task.status(),
                DownloadStatus::Probing | DownloadStatus::Downloading
            );
            let target_final = state.task.request().save_directory.join(&file_name);
            let same_request_name =
                state.task.request().file_name.as_deref() == Some(file_name.as_str());
            let same_final_path = state
                .transfer
                .final_path
                .as_ref()
                .is_none_or(|path| path == &target_final);
            if same_request_name && same_final_path {
                return Ok((deferred, true));
            }
            let mut committed = state.clone();
            committed.task.set_file_name(file_name, now_unix_ms());
            if committed.transfer.final_path.is_some() {
                committed.transfer.final_path = Some(target_final);
            }
            self.inner.persist(&mut committed)?;
            *state = committed;
            (Box::new(state.task.clone()), deferred, false)
        };

        self.inner.emit(DownloadEvent::TaskChanged { task });
        Ok((deferred, unchanged))
    }
}

struct MoveDirectorySummary {
    same_directory: bool,
    migrated_temp_file: bool,
    cross_device: bool,
    reschedule_after_move: bool,
}

fn apply_moved_directory(state: &mut EngineTaskState, target_directory: &Path) {
    state.waiting_for_space_bytes = None;
    state
        .task
        .set_save_directory(target_directory.to_path_buf(), true, now_unix_ms());
    if let Some(new_temp) =
        updated_path_in_directory(state.transfer.temporary_path.as_ref(), target_directory)
    {
        state.transfer.temporary_path = Some(new_temp);
    }
    if let Some(new_final) =
        updated_path_in_directory(state.transfer.final_path.as_ref(), target_directory)
    {
        state.transfer.final_path = Some(new_final);
    }
}
