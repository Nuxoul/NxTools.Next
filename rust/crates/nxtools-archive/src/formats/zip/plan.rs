use super::{
    ArchiveEntry, ArchiveError, EntryId, EntryKind, OperationControl, ResourceLimits, Result,
};
use crate::{ArchiveCorruptSpan, ArchiveFormat};
use std::{fs::File, mem::size_of};

pub(super) enum ZipVerifyFailure {
    Corrupt {
        span: Option<ArchiveCorruptSpan>,
        error: ArchiveError,
    },
    Error(ArchiveError),
}
impl ZipVerifyFailure {
    pub(super) fn into_archive_error(self) -> ArchiveError {
        match self {
            Self::Corrupt { error, .. } | Self::Error(error) => error,
        }
    }
}

pub(crate) struct ValidatedRecord {
    pub id: EntryId,
    pub data: u64,
    pub packed: u64,
    pub end: u64,
    pub header: Vec<u8>,
}

/// Exclusive reader borrow and immutable original entries keep record facts inside one attempt.
/// No independent file or caller-supplied offset can be substituted at the streaming boundary.
pub(crate) struct ValidatedZip<'a> {
    file: &'a mut File,
    entries: &'a [ArchiveEntry],
    records: Vec<ValidatedRecord>,
    working_bytes: u64,
    contiguous: bool,
}
impl<'a> ValidatedZip<'a> {
    pub(crate) fn new(
        file: &'a mut File,
        entries: &'a [ArchiveEntry],
        limits: &ResourceLimits,
        control: &OperationControl,
        retain_headers: bool,
    ) -> Result<Self> {
        let central = super::directory(file, limits)?;
        Self::new_from_directory(file, &central, entries, limits, control, retain_headers)
            .map_err(ZipVerifyFailure::into_archive_error)
    }
    pub(super) fn new_from_directory(
        file: &'a mut File,
        central: &super::Directory,
        entries: &'a [ArchiveEntry],
        limits: &ResourceLimits,
        control: &OperationControl,
        retain_headers: bool,
    ) -> std::result::Result<Self, ZipVerifyFailure> {
        if central.count != entries.len() as u64 {
            return Err(ZipVerifyFailure::Error(ArchiveError::SourceChanged));
        }
        let record_bytes = (entries.len() as u64)
            .checked_mul(size_of::<ValidatedRecord>() as u64)
            .ok_or(ZipVerifyFailure::Error(ArchiveError::ResourceLimit))?;
        let range_bytes = (entries.len() as u64)
            .checked_mul(size_of::<(u64, u64)>() as u64)
            .ok_or(ZipVerifyFailure::Error(ArchiveError::ResourceLimit))?;
        let mut metadata_bytes = central
            .retained
            .checked_add(record_bytes)
            .ok_or(ZipVerifyFailure::Error(ArchiveError::ResourceLimit))?;
        let mut working_bytes = record_bytes;
        if metadata_bytes
            .checked_add(range_bytes)
            .is_none_or(|bytes| bytes > limits.max_metadata_bytes)
            || record_bytes
                .checked_add(range_bytes)
                .is_none_or(|bytes| bytes > limits.max_working_bytes)
        {
            return Err(ZipVerifyFailure::Error(ArchiveError::ResourceLimit));
        }
        let next_entry_boundary = |start: u64| -> u64 {
            entries
                .iter()
                .filter_map(|other| other.zip.as_ref().map(|z| z.header_offset))
                .filter(|&offset| offset > start)
                .min()
                .unwrap_or(central.offset)
                .min(central.offset)
        };
        let entry_corrupt_span =
            |entry: &ArchiveEntry, end_excl: u64| -> Option<ArchiveCorruptSpan> {
                let start_byte = entry.zip.as_ref()?.header_offset;
                if central.file_len == 0 || start_byte >= central.file_len {
                    return None;
                }
                let end_byte_inclusive = end_excl
                    .saturating_sub(1)
                    .min(central.file_len - 1)
                    .max(start_byte);
                Some(ArchiveCorruptSpan {
                    format: ArchiveFormat::Zip,
                    start_byte,
                    end_byte_inclusive,
                    entry_ordinal: Some(entry.id.ordinal),
                })
            };
        let mut records = Vec::with_capacity(entries.len());
        let mut extents = Vec::with_capacity(entries.len());
        for (ordinal, entry) in entries.iter().enumerate() {
            control.checkpoint().map_err(ZipVerifyFailure::Error)?;
            if entry.id.ordinal != ordinal as u64
                || entries
                    .first()
                    .is_some_and(|first| first.id.session != entry.id.session)
            {
                return Err(ZipVerifyFailure::Error(ArchiveError::SourceChanged));
            }
            let credit = (limits.max_metadata_bytes - metadata_bytes - range_bytes)
                .min(limits.max_working_bytes - working_bytes - range_bytes);
            let (data, header) =
                match super::local_record(file, entry, control, Some((credit, retain_headers))) {
                    Ok(pair) => pair,
                    Err(
                        error @ (ArchiveError::CorruptArchive
                        | ArchiveError::AuthenticationOrDataError),
                    ) => {
                        let start = entry.zip.as_ref().map_or(0, |z| z.header_offset);
                        let end_excl = next_entry_boundary(start);
                        return Err(ZipVerifyFailure::Corrupt {
                            span: entry_corrupt_span(entry, end_excl),
                            error,
                        });
                    }
                    Err(error) => return Err(ZipVerifyFailure::Error(error)),
                };
            let location = entry.zip.as_ref().ok_or(ZipVerifyFailure::Corrupt {
                span: None,
                error: ArchiveError::CorruptArchive,
            })?;
            let packed = entry
                .compressed_size
                .ok_or_else(|| ZipVerifyFailure::Corrupt {
                    span: entry_corrupt_span(entry, next_entry_boundary(location.header_offset)),
                    error: ArchiveError::CorruptArchive,
                })?;
            let end = match super::validate_descriptor(file, entry, data, control) {
                Ok(end) => end,
                Err(
                    error
                    @ (ArchiveError::CorruptArchive | ArchiveError::AuthenticationOrDataError),
                ) => {
                    let descriptor_max = if location.flags & 8 != 0 {
                        let size64 = location.zip64_sizes
                            || entry.size.is_some_and(|size| size > u64::from(u32::MAX))
                            || packed > u64::from(u32::MAX);
                        if size64 { 24 } else { 16 }
                    } else {
                        0
                    };
                    let estimated_end = data
                        .saturating_add(packed)
                        .saturating_add(descriptor_max)
                        .min(central.offset);
                    let end_excl = estimated_end
                        .min(next_entry_boundary(location.header_offset))
                        .max(data.saturating_add(packed).min(central.offset));
                    return Err(ZipVerifyFailure::Corrupt {
                        span: entry_corrupt_span(entry, end_excl),
                        error,
                    });
                }
                Err(error) => return Err(ZipVerifyFailure::Error(error)),
            };
            if end > central.offset || entry.kind == EntryKind::Directory && entry.size != Some(0) {
                let end_excl = end.min(central.offset);
                return Err(ZipVerifyFailure::Corrupt {
                    span: entry_corrupt_span(entry, end_excl),
                    error: ArchiveError::CorruptArchive,
                });
            }
            metadata_bytes = metadata_bytes
                .checked_add(header.len() as u64)
                .ok_or(ZipVerifyFailure::Error(ArchiveError::ResourceLimit))?;
            working_bytes = working_bytes
                .checked_add(header.capacity() as u64)
                .ok_or(ZipVerifyFailure::Error(ArchiveError::ResourceLimit))?;
            extents.push((location.header_offset, end));
            records.push(ValidatedRecord {
                id: entry.id,
                data,
                packed,
                end,
                header,
            });
        }
        extents.sort_unstable();
        let mut previous_end = 0;
        let mut contiguous = true;
        for (start, end) in extents {
            control.checkpoint().map_err(ZipVerifyFailure::Error)?;
            if start < previous_end {
                let offending = entries
                    .iter()
                    .zip(records.iter())
                    .rfind(|(entry, record)| {
                        entry
                            .zip
                            .as_ref()
                            .is_some_and(|location| location.header_offset == start)
                            && record.end == end
                    })
                    .map(|(entry, _)| entry);
                let span = offending.and_then(|entry| entry_corrupt_span(entry, end));
                return Err(ZipVerifyFailure::Corrupt {
                    span,
                    error: ArchiveError::CorruptArchive,
                });
            }
            contiguous &= start == previous_end;
            previous_end = end;
        }
        Ok(Self {
            file,
            entries,
            records,
            working_bytes,
            contiguous: contiguous && previous_end == central.offset,
        })
    }
    pub(super) fn working_bytes(&self) -> u64 {
        self.working_bytes
    }
    pub(super) fn parallel_reader(
        &self,
        snapshot: &crate::ArchiveSnapshot,
        lease: &crate::worker::NativeReadLease,
        limits: &ResourceLimits,
        control: &OperationControl,
    ) -> Result<ParallelReader<'_>> {
        if !self.matches(&snapshot.entries) || !lease.protects(snapshot) {
            return Err(ArchiveError::SourceChanged);
        }
        Ok(ParallelReader {
            file: crate::engine::open_snapshot(snapshot, limits, control)?,
            entries: self.entries,
            records: &self.records,
        })
    }
    pub(crate) fn matches(&self, entries: &[ArchiveEntry]) -> bool {
        std::ptr::eq(self.entries, entries)
    }
    pub(crate) fn records(&self) -> &[ValidatedRecord] {
        &self.records
    }
    pub(crate) fn record(&self, ordinal: u64) -> Result<&ValidatedRecord> {
        let index = usize::try_from(ordinal).map_err(|_| ArchiveError::SourceChanged)?;
        self.records
            .get(index)
            .filter(|record| {
                record.id.ordinal == ordinal
                    && self
                        .entries
                        .get(index)
                        .is_some_and(|entry| entry.id == record.id)
            })
            .ok_or(ArchiveError::SourceChanged)
    }
    pub(crate) fn file(&mut self) -> &mut File {
        self.file
    }
    pub(crate) fn contiguous(&self) -> bool {
        self.contiguous
    }
    pub(crate) fn stream(
        &mut self,
        ordinal: u64,
        limits: &ResourceLimits,
        control: &OperationControl,
        password: Option<&str>,
        total: &mut u64,
        on_chunk: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<u64> {
        let index = usize::try_from(ordinal).map_err(|_| ArchiveError::SourceChanged)?;
        let record = self.record(ordinal)?;
        let offset = record.data;
        let entry = self.entries.get(index).ok_or(ArchiveError::SourceChanged)?;
        if entry.compressed_size != Some(record.packed) {
            return Err(ArchiveError::SourceChanged);
        }
        let limits = ResourceLimits {
            max_working_bytes: limits
                .max_working_bytes
                .checked_sub(self.working_bytes)
                .filter(|bytes| *bytes >= 64 * 1024)
                .ok_or(ArchiveError::ResourceLimit)?,
            ..*limits
        };
        super::stream_at(
            self.file,
            (entry, Some(offset)),
            &limits,
            control,
            password,
            total,
            on_chunk,
        )
    }
}

/// Only the original validated proof can create an independently positioned cursor.
pub(super) struct ParallelReader<'a> {
    file: File,
    entries: &'a [ArchiveEntry],
    records: &'a [ValidatedRecord],
}
impl ParallelReader<'_> {
    pub(super) fn stream(
        &mut self,
        id: EntryId,
        limits: &ResourceLimits,
        control: &OperationControl,
        total: &mut u64,
        on_chunk: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<u64> {
        let index = usize::try_from(id.ordinal).map_err(|_| ArchiveError::SourceChanged)?;
        let entry = self
            .entries
            .get(index)
            .filter(|entry| entry.id == id)
            .ok_or(ArchiveError::SourceChanged)?;
        let record = self
            .records
            .get(index)
            .filter(|record| record.id == id && Some(record.packed) == entry.compressed_size)
            .ok_or(ArchiveError::SourceChanged)?;
        super::stream_at(
            &mut self.file,
            (entry, Some(record.data)),
            limits,
            control,
            None,
            total,
            on_chunk,
        )
    }
}
