use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use sysinfo::Disks;
use thiserror::Error;

use crate::DownloadTaskId;

const MIB: u64 = 1024 * 1024;
const MINIMUM_RESERVE_BYTES: u64 = 64 * MIB;
const MAXIMUM_RESERVE_BYTES: u64 = 512 * MIB;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadStorageRequirement {
    remaining_bytes: u64,
    reserve_bytes: u64,
    required_bytes: u64,
}

impl DownloadStorageRequirement {
    pub fn for_transfer(
        total_bytes: u64,
        durable_downloaded_bytes: u64,
    ) -> Result<Self, DownloadStorageCapacityError> {
        let remaining_bytes = total_bytes.saturating_sub(durable_downloaded_bytes);
        let reserve_bytes = if remaining_bytes == 0 {
            0
        } else {
            volume_reserve_bytes(total_bytes)
        };
        let required_bytes = remaining_bytes
            .checked_add(reserve_bytes)
            .ok_or(DownloadStorageCapacityError::RequirementOverflow)?;
        Ok(Self {
            remaining_bytes,
            reserve_bytes,
            required_bytes,
        })
    }

    pub fn ensure_available(
        self,
        available_bytes: u64,
    ) -> Result<(), DownloadStorageCapacityError> {
        if available_bytes < self.required_bytes {
            return Err(DownloadStorageCapacityError::Insufficient {
                available_bytes,
                required_bytes: self.required_bytes,
            });
        }
        Ok(())
    }

    pub const fn remaining_bytes(self) -> u64 {
        self.remaining_bytes
    }

    pub const fn reserve_bytes(self) -> u64 {
        self.reserve_bytes
    }

    pub const fn required_bytes(self) -> u64 {
        self.required_bytes
    }
}

fn volume_reserve_bytes(demand_basis_bytes: u64) -> u64 {
    (demand_basis_bytes / 20).clamp(MINIMUM_RESERVE_BYTES, MAXIMUM_RESERVE_BYTES)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DownloadStorageCapacityError {
    #[error("download storage requirement overflowed")]
    RequirementOverflow,
    #[error(
        "insufficient disk space: {available_bytes} bytes available, {required_bytes} bytes required"
    )]
    Insufficient {
        available_bytes: u64,
        required_bytes: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StorageVolumeCapacity {
    pub(crate) volume_key: String,
    pub(crate) available_bytes: u64,
}

pub(crate) type StorageVolumeLookup<'a> =
    Box<dyn Fn(&Path) -> Option<StorageVolumeCapacity> + 'a>;

pub(crate) trait StorageCapacityProbe: Send + Sync {
    fn available_space(&self, path: &Path) -> Option<u64>;

    fn volume_capacity(&self, path: &Path) -> Option<StorageVolumeCapacity> {
        let available_bytes = self.available_space(path)?;
        Some(StorageVolumeCapacity {
            volume_key: fallback_volume_key(path),
            available_bytes,
        })
    }

    /// Resolves any number of paths against one enumeration of the mounted volumes.
    fn volume_lookup(&self) -> StorageVolumeLookup<'_> {
        Box::new(move |path: &Path| self.volume_capacity(path))
    }
}

#[derive(Debug, Default)]
pub(crate) struct SystemStorageCapacityProbe;

impl StorageCapacityProbe for SystemStorageCapacityProbe {
    fn available_space(&self, path: &Path) -> Option<u64> {
        self.volume_capacity(path)
            .map(|volume| volume.available_bytes)
    }

    fn volume_capacity(&self, path: &Path) -> Option<StorageVolumeCapacity> {
        let lookup = self.volume_lookup();
        lookup(path)
    }

    fn volume_lookup(&self) -> StorageVolumeLookup<'_> {
        let disks = Disks::new_with_refreshed_list();
        Box::new(move |path: &Path| {
            disks
                .list()
                .iter()
                .filter(|disk| path_starts_with(path, disk.mount_point()))
                .max_by_key(|disk| disk.mount_point().as_os_str().len())
                .map(|disk| StorageVolumeCapacity {
                    volume_key: normalize_volume_key(disk.mount_point()),
                    available_bytes: disk.available_space(),
                })
        })
    }
}

pub fn available_storage_bytes(path: &Path) -> Option<u64> {
    if path.as_os_str().is_empty() {
        return None;
    }
    SystemStorageCapacityProbe.available_space(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VolumeSpaceReservation {
    volume_key: String,
    total_bytes: u64,
    written_bytes: u64,
    preallocated_full: bool,
}

impl VolumeSpaceReservation {
    fn unallocated_remaining(&self) -> u64 {
        if self.preallocated_full {
            0
        } else {
            self.total_bytes.saturating_sub(self.written_bytes)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VolumeSpaceAssessment {
    pub(crate) remaining_bytes: u64,
    pub(crate) other_reserved_bytes: u64,
    pub(crate) reserve_bytes: u64,
    pub(crate) required_bytes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum VolumeSpaceDecision {
    Acquired {
        assessment: VolumeSpaceAssessment,
    },
    WaitingForSpace {
        assessment: VolumeSpaceAssessment,
        shortfall_bytes: u64,
    },
    Insufficient {
        assessment: VolumeSpaceAssessment,
    },
}

#[derive(Debug, Default)]
pub(crate) struct VolumeSpaceCoordinator {
    reservations: Mutex<HashMap<DownloadTaskId, VolumeSpaceReservation>>,
}

#[derive(Debug)]
pub(crate) struct VolumeSpaceLease {
    coordinator: Arc<VolumeSpaceCoordinator>,
    task_id: DownloadTaskId,
}

impl Drop for VolumeSpaceLease {
    fn drop(&mut self) {
        self.coordinator.release(self.task_id);
    }
}

impl VolumeSpaceCoordinator {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn try_reserve(
        self: &Arc<Self>,
        task_id: DownloadTaskId,
        volume_key: String,
        available_bytes: u64,
        total_bytes: u64,
        durable_downloaded_bytes: u64,
        preallocated_full: bool,
    ) -> Result<(VolumeSpaceDecision, Option<VolumeSpaceLease>), DownloadStorageCapacityError> {
        let mut guard = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let assessment = assess_volume_locked(
            &guard,
            task_id,
            &volume_key,
            total_bytes,
            durable_downloaded_bytes,
            preallocated_full,
        )?;
        if assessment.remaining_bytes > 0 && available_bytes < assessment.required_bytes {
            let shortfall_bytes = assessment.required_bytes.saturating_sub(available_bytes);
            let decision = if assessment.other_reserved_bytes > 0 {
                VolumeSpaceDecision::WaitingForSpace {
                    assessment,
                    shortfall_bytes,
                }
            } else {
                VolumeSpaceDecision::Insufficient { assessment }
            };
            return Ok((decision, None));
        }

        guard.insert(
            task_id,
            VolumeSpaceReservation {
                volume_key,
                total_bytes,
                written_bytes: durable_downloaded_bytes.min(total_bytes),
                preallocated_full,
            },
        );
        let lease = VolumeSpaceLease {
            coordinator: Arc::clone(self),
            task_id,
        };
        Ok((VolumeSpaceDecision::Acquired { assessment }, Some(lease)))
    }

    pub(crate) fn assess_candidate(
        &self,
        task_id: DownloadTaskId,
        volume_key: &str,
        available_bytes: u64,
        total_bytes: u64,
        durable_downloaded_bytes: u64,
        preallocated_full: bool,
    ) -> Result<VolumeSpaceDecision, DownloadStorageCapacityError> {
        let guard = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let assessment = assess_volume_locked(
            &guard,
            task_id,
            volume_key,
            total_bytes,
            durable_downloaded_bytes,
            preallocated_full,
        )?;
        if assessment.remaining_bytes > 0 && available_bytes < assessment.required_bytes {
            let shortfall_bytes = assessment.required_bytes.saturating_sub(available_bytes);
            if assessment.other_reserved_bytes > 0 {
                return Ok(VolumeSpaceDecision::WaitingForSpace {
                    assessment,
                    shortfall_bytes,
                });
            }
            return Ok(VolumeSpaceDecision::Insufficient { assessment });
        }
        Ok(VolumeSpaceDecision::Acquired { assessment })
    }

    pub(crate) fn update_written(&self, task_id: DownloadTaskId, written_bytes: u64) {
        let mut guard = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(reservation) = guard.get_mut(&task_id) {
            reservation.written_bytes = reservation
                .written_bytes
                .max(written_bytes.min(reservation.total_bytes));
        }
    }

    pub(crate) fn mark_preallocated_full(&self, task_id: DownloadTaskId) {
        let mut guard = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(reservation) = guard.get_mut(&task_id) {
            reservation.preallocated_full = true;
        }
    }

    pub(crate) fn release(&self, task_id: DownloadTaskId) {
        let mut guard = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(&task_id);
    }

    #[cfg(test)]
    pub(crate) fn reserved_bytes_for_volume(&self, volume_key: &str) -> u64 {
        let guard = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .values()
            .filter(|entry| entry.volume_key == volume_key)
            .map(VolumeSpaceReservation::unallocated_remaining)
            .fold(0_u64, u64::saturating_add)
    }
}

fn assess_volume_locked(
    reservations: &HashMap<DownloadTaskId, VolumeSpaceReservation>,
    task_id: DownloadTaskId,
    volume_key: &str,
    total_bytes: u64,
    durable_downloaded_bytes: u64,
    preallocated_full: bool,
) -> Result<VolumeSpaceAssessment, DownloadStorageCapacityError> {
    let remaining_bytes = if preallocated_full {
        0
    } else {
        total_bytes.saturating_sub(durable_downloaded_bytes)
    };
    let mut other_reserved_bytes = 0_u64;
    for (existing_id, reservation) in reservations {
        if *existing_id != task_id && reservation.volume_key == volume_key {
            other_reserved_bytes = other_reserved_bytes
                .checked_add(reservation.unallocated_remaining())
                .ok_or(DownloadStorageCapacityError::RequirementOverflow)?;
        }
    }
    if remaining_bytes == 0 {
        return Ok(VolumeSpaceAssessment {
            remaining_bytes: 0,
            other_reserved_bytes,
            reserve_bytes: 0,
            required_bytes: 0,
        });
    }
    let combined_remaining = other_reserved_bytes
        .checked_add(remaining_bytes)
        .ok_or(DownloadStorageCapacityError::RequirementOverflow)?;
    let reserve_basis = other_reserved_bytes
        .checked_add(total_bytes)
        .ok_or(DownloadStorageCapacityError::RequirementOverflow)?;
    let reserve_bytes = volume_reserve_bytes(reserve_basis);
    let required_bytes = combined_remaining
        .checked_add(reserve_bytes)
        .ok_or(DownloadStorageCapacityError::RequirementOverflow)?;
    Ok(VolumeSpaceAssessment {
        remaining_bytes,
        other_reserved_bytes,
        reserve_bytes,
        required_bytes,
    })
}

fn normalize_volume_key(mount_point: &Path) -> String {
    #[cfg(windows)]
    {
        let mut text = mount_point
            .to_string_lossy()
            .replace('/', "\\")
            .to_lowercase();
        if !text.ends_with('\\') {
            text.push('\\');
        }
        text
    }
    #[cfg(not(windows))]
    {
        mount_point.to_string_lossy().into_owned()
    }
}

pub(crate) fn fallback_volume_key(path: &Path) -> String {
    #[cfg(windows)]
    {
        let normalized = path.to_string_lossy().replace('/', "\\");
        let trimmed = normalized.strip_prefix(r"\\?\").unwrap_or(&normalized);
        if let Some(unc) = trimmed.strip_prefix(r"\\") {
            let mut parts = unc.split('\\').filter(|part| !part.is_empty());
            if let (Some(server), Some(share)) = (parts.next(), parts.next()) {
                return format!(r"\\{server}\{share}\").to_lowercase();
            }
        }
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return format!("{}:\\", (bytes[0] as char).to_ascii_lowercase());
        }
        "default\\".to_owned()
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        "/".to_owned()
    }
}

#[cfg(windows)]
fn path_starts_with(path: &Path, mount_point: &Path) -> bool {
    let normalized_path = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let normalized_mount = mount_point
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase();
    if normalized_path.starts_with(&normalized_mount) {
        return true;
    }
    normalized_mount
        .strip_suffix('\\')
        .is_some_and(|drive| normalized_path == drive)
}

#[cfg(not(windows))]
fn path_starts_with(path: &Path, mount_point: &Path) -> bool {
    path.starts_with(mount_point)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * MIB;

    #[test]
    fn overflow_is_rejected_instead_of_wrapping_required_space() {
        assert_eq!(
            DownloadStorageRequirement::for_transfer(u64::MAX, 0),
            Err(DownloadStorageCapacityError::RequirementOverflow)
        );
    }

    #[test]
    fn volume_coordinator_admits_fitting_tasks_and_defers_conflicting_task_on_same_volume() {
        let coordinator = VolumeSpaceCoordinator::new();
        let task_a = DownloadTaskId::new();
        let task_b = DownloadTaskId::new();
        let task_c = DownloadTaskId::new();
        let volume = "d:\\".to_owned();
        let available = 10 * GIB;

        // Task A (6 GB) fits on a 10 GB volume.
        let (decision_a, lease_a) = coordinator
            .try_reserve(task_a, volume.clone(), available, 6 * GIB, 0, false)
            .expect("reserve A");
        assert!(matches!(decision_a, VolumeSpaceDecision::Acquired { .. }));
        assert!(lease_a.is_some());

        // Task B (5 GB) exceeds remaining coordinated capacity (6 + 5 + reserve > 10) -> WaitingForSpace.
        let (decision_b, lease_b) = coordinator
            .try_reserve(task_b, volume.clone(), available, 5 * GIB, 0, false)
            .expect("reserve B");
        assert!(lease_b.is_none());
        match decision_b {
            VolumeSpaceDecision::WaitingForSpace {
                shortfall_bytes,
                assessment,
            } => {
                assert_eq!(assessment.other_reserved_bytes, 6 * GIB);
                assert!(shortfall_bytes > GIB);
            }
            other => panic!("expected WaitingForSpace for task B, got {other:?}"),
        }

        // Task C (2 GB) fits alongside A (6 + 2 + reserve <= 10).
        let (decision_c, lease_c) = coordinator
            .try_reserve(task_c, volume.clone(), available, 2 * GIB, 0, false)
            .expect("reserve C");
        assert!(matches!(decision_c, VolumeSpaceDecision::Acquired { .. }));
        assert!(lease_c.is_some());

        // Releasing A (e.g. pause/cancel/move) frees 6 GB so B can now run alongside C.
        drop(lease_a);
        let (decision_b_retry, lease_b_retry) = coordinator
            .try_reserve(task_b, volume.clone(), available, 5 * GIB, 0, false)
            .expect("retry reserve B");
        assert!(matches!(
            decision_b_retry,
            VolumeSpaceDecision::Acquired { .. }
        ));
        assert!(lease_b_retry.is_some());
        drop(lease_c);
        drop(lease_b_retry);
        assert_eq!(coordinator.reserved_bytes_for_volume(&volume), 0);
    }

    #[test]
    fn normal_preallocated_and_sparse_written_bytes_are_never_double_counted() {
        let coordinator = VolumeSpaceCoordinator::new();
        let task_sparse = DownloadTaskId::new();
        let task_normal = DownloadTaskId::new();
        let volume = "e:\\".to_owned();

        let (_, _lease_sparse) = coordinator
            .try_reserve(task_sparse, volume.clone(), 10 * GIB, 4 * GIB, 0, false)
            .expect("reserve sparse");
        assert_eq!(coordinator.reserved_bytes_for_volume(&volume), 4 * GIB);
        // As sparse blocks are actually written to NTFS, unallocated reservation decreases.
        coordinator.update_written(task_sparse, GIB);
        assert_eq!(coordinator.reserved_bytes_for_volume(&volume), 3 * GIB);

        let (_, _lease_normal) = coordinator
            .try_reserve(task_normal, volume.clone(), 10 * GIB, 2 * GIB, 0, false)
            .expect("reserve normal");
        assert_eq!(coordinator.reserved_bytes_for_volume(&volume), 5 * GIB);
        // Once a non-sparse file is preallocated via set_len, OS free space already reflects it.
        coordinator.mark_preallocated_full(task_normal);
        assert_eq!(coordinator.reserved_bytes_for_volume(&volume), 3 * GIB);
    }

    #[test]
    fn different_volumes_reserve_independently() {
        let coordinator = VolumeSpaceCoordinator::new();
        let task_d = DownloadTaskId::new();
        let task_e = DownloadTaskId::new();

        let (dec_d, _lease_d) = coordinator
            .try_reserve(task_d, "d:\\".into(), 8 * GIB, 6 * GIB, 0, false)
            .expect("reserve D");
        assert!(matches!(dec_d, VolumeSpaceDecision::Acquired { .. }));

        let (dec_e, _lease_e) = coordinator
            .try_reserve(task_e, "e:\\".into(), 8 * GIB, 6 * GIB, 0, false)
            .expect("reserve E");
        assert!(matches!(dec_e, VolumeSpaceDecision::Acquired { .. }));
    }
}
