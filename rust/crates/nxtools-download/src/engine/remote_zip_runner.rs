use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use tracing::{info, warn};

use super::*;
use crate::remote_zip::{
    cleanup_prepared_remote_zip_files, commit_prepared_remote_zip_files,
    sanitize_remote_zip_relative_path,
};
use crate::{DownloadStorageRequirement, RemoteZipDownloadRequest, RemoteZipError};

pub(crate) async fn run_remote_zip_task(
    inner: Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    remote_zip: &RemoteZipDownloadRequest,
    http: &HttpDownloadClient,
) -> Result<(), DownloadEngineError> {
    let started_at = Instant::now();
    info!(
        event = "download.remote_zip.extract.started",
        %correlation_id,
        ?task_id,
        selected_count = remote_zip.entry_paths.len(),
        "remote ZIP selective extraction started"
    );

    let probe = http.probe(request).await?;
    let preview = http.probe_remote_zip(request, &probe).await?;

    let mut seen = HashSet::new();
    let mut total_compressed_bytes = 0u64;
    let mut total_uncompressed_bytes = 0u64;
    let mut resolved_targets = Vec::with_capacity(remote_zip.entry_paths.len());
    for entry_path in &remote_zip.entry_paths {
        if !seen.insert(entry_path.as_str()) {
            continue;
        }
        let relative = sanitize_remote_zip_relative_path(entry_path)?;
        let entry = preview
            .entries
            .iter()
            .find(|candidate| candidate.path == *entry_path)
            .ok_or(RemoteZipError::EntryNotFound)?;
        if entry.is_directory {
            return Err(RemoteZipError::EntryNotFound.into());
        }
        if entry.encrypted {
            return Err(RemoteZipError::EncryptedEntry.into());
        }
        if !entry.supported {
            return Err(RemoteZipError::UnsupportedCompression(entry.compression_method).into());
        }
        total_compressed_bytes = total_compressed_bytes.saturating_add(entry.compressed_size);
        total_uncompressed_bytes = total_uncompressed_bytes.saturating_add(entry.uncompressed_size);
        resolved_targets.push(request.save_directory.join(relative));
    }
    if resolved_targets.is_empty() {
        return Err(RemoteZipError::EntryNotFound.into());
    }

    tokio::fs::create_dir_all(&request.save_directory).await?;
    for target in &resolved_targets {
        if tokio::fs::try_exists(target).await? {
            return Err(RemoteZipError::DestinationExists(target.clone()).into());
        }
    }

    if total_uncompressed_bytes > 0 {
        let requirement = DownloadStorageRequirement::for_transfer(total_uncompressed_bytes, 0)?;
        if let Some(available_bytes) = inner
            .capacity_probe
            .available_space(&request.save_directory)
            && let Err(DownloadStorageCapacityError::Insufficient {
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

    let display_final_path = if resolved_targets.len() == 1 {
        resolved_targets[0].clone()
    } else {
        request.save_directory.clone()
    };

    let mut effective_probe = probe.clone();
    effective_probe.total_bytes = Some(total_compressed_bytes);

    let control = {
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state.transfer.probe = Some(effective_probe);
        state.transfer.temporary_path = None;
        state.transfer.final_path = Some(display_final_path);
        state.transfer.final_committed = false;
        state.transfer.downloaded_bytes = 0;
        if state.task.status() == DownloadStatus::Probing {
            state
                .task
                .transition_to(DownloadStatus::Waiting, now_unix_ms())?;
        }
        state
            .task
            .transition_to(DownloadStatus::Downloading, now_unix_ms())?;
        state.last_progress_event = None;
        state.transfer_rate = Some(TransferRateSampler::new(0, Instant::now()));
        let control = state
            .control
            .clone()
            .ok_or(DownloadEngineError::MissingTransferControl(task_id))?;
        inner.persist(state)?;
        let task = Box::new(state.task.clone());
        drop(tasks);
        inner.emit(DownloadEvent::TaskChanged { task });
        control
    };

    let extraction = http
        .extract_remote_zip_entries(
            request,
            &preview,
            &remote_zip.entry_paths,
            task_id,
            &control,
            |downloaded_bytes| {
                publish_transfer_progress(
                    &inner,
                    task_id,
                    downloaded_bytes,
                    Some(total_compressed_bytes),
                    1,
                    None,
                    None,
                );
            },
        )
        .await;

    let outcome = match extraction {
        Ok(outcome) => outcome,
        Err(RemoteZipError::Paused) => {
            transition_transfer_to_terminal(&inner, task_id, DownloadStatus::Paused, 0)?;
            return Ok(());
        }
        Err(RemoteZipError::Cancelled) => {
            transition_transfer_to_terminal(&inner, task_id, DownloadStatus::Cancelled, 0)?;
            return Ok(());
        }
        Err(error) => {
            warn!(
                event = "download.remote_zip.extract.failed",
                %correlation_id,
                ?task_id,
                error_kind = error.kind(),
                elapsed_ms = started_at.elapsed().as_millis(),
                "remote ZIP selective extraction failed"
            );
            return Err(error.into());
        }
    };

    {
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state.transfer.downloaded_bytes = outcome.compressed_bytes_transferred;
        state
            .task
            .transition_to(DownloadStatus::Finalizing, now_unix_ms())?;
        inner.persist(state)?;
        let task = Box::new(state.task.clone());
        drop(tasks);
        inner.emit(DownloadEvent::TaskChanged { task });
    }

    if let Err(error) = commit_prepared_remote_zip_files(&outcome.files) {
        cleanup_prepared_remote_zip_files(&outcome.files);
        warn!(
            event = "download.remote_zip.extract.failed",
            %correlation_id,
            ?task_id,
            error_kind = error.kind(),
            elapsed_ms = started_at.elapsed().as_millis(),
            "remote ZIP atomic publish failed"
        );
        return Err(error.into());
    }

    commit_completed_state(&inner, task_id)?;
    info!(
        event = "download.remote_zip.extract.completed",
        %correlation_id,
        ?task_id,
        extracted_files = outcome.files.len(),
        compressed_bytes = outcome.compressed_bytes_transferred,
        uncompressed_bytes = outcome.uncompressed_bytes_written,
        preview_bytes_fetched = preview.bytes_fetched,
        elapsed_ms = started_at.elapsed().as_millis(),
        "remote ZIP selective extraction completed"
    );
    Ok(())
}
