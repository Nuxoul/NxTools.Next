pub(crate) mod parallel;
mod plan;
pub(crate) use plan::{ValidatedRecord, ValidatedZip};

use crate::{
    ArchiveCorruptSpan, ArchiveEntry, ArchiveError, ArchiveFormat, ArchiveOutcome, ArchiveProgress,
    ArchiveSnapshot, ArchiveVerifyResult, EntryId, EntryKind, EntryWarning, NameEncoding,
    NameProvenance, OperationControl, ResourceLimits, Result, encoding,
    keyring::{Keyring, Proof, Refusal},
};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
};
use uuid::Uuid;

pub(super) struct Directory {
    pub(super) offset: u64,
    pub(super) size: u64,
    pub(super) count: u64,
    pub(super) comment: Vec<u8>,
    pub(super) retained: u64,
    pub(super) file_len: u64,
}
type Listed = (Vec<ArchiveEntry>, String, bool);

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("fixed header field"),
    )
}
fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("fixed ZIP64 field"),
    )
}
fn read_exact(file: &mut impl Read, bytes: &mut [u8]) -> Result<()> {
    file.read_exact(bytes).map_err(|failure| {
        if failure.kind() == std::io::ErrorKind::UnexpectedEof {
            ArchiveError::CorruptArchive
        } else {
            ArchiveError::IoFailure
        }
    })
}

/// Never call the backend's allocator-heavy constructor before this independent preflight.
fn directory(file: &mut File, limits: &ResourceLimits) -> Result<Directory> {
    let length = file.metadata()?.len();
    let tail_size = usize::try_from(length.min(65_557)).map_err(|_| ArchiveError::ResourceLimit)?;
    if tail_size < 22 {
        return Err(ArchiveError::CorruptArchive);
    }
    if tail_size as u64 > limits.max_working_bytes {
        return Err(ArchiveError::ResourceLimit);
    }
    file.seek(SeekFrom::End(-(tail_size as i64)))?;
    let mut tail = vec![0u8; tail_size];
    read_exact(file, &mut tail)?;
    let mut last_failure = ArchiveError::CorruptArchive;
    for position in (0..=tail.len() - 22).rev() {
        if &tail[position..position + 4] != b"PK\x05\x06"
            || position + 22 + usize::from(u16_at(&tail, position + 20)) != tail.len()
        {
            continue;
        }
        let eocd_offset = length - tail_size as u64 + position as u64;
        match directory_candidate(file, limits, &tail[position..], eocd_offset, length) {
            Ok(directory) => return Ok(directory),
            Err(failure) => last_failure = failure,
        }
    }
    Err(last_failure)
}

fn directory_candidate(
    file: &mut File,
    limits: &ResourceLimits,
    eocd: &[u8],
    eocd_offset: u64,
    file_len: u64,
) -> Result<Directory> {
    if u16_at(eocd, 4) != 0 || u16_at(eocd, 6) != 0 || u16_at(eocd, 8) != u16_at(eocd, 10) {
        return Err(ArchiveError::MissingVolume);
    }
    let mut count = u64::from(u16_at(eocd, 10));
    let mut size = u64::from(u32_at(eocd, 12));
    let mut offset = u64::from(u32_at(eocd, 16));
    let mut directory_end = eocd_offset;
    if count == 0xffff || size == 0xffff_ffff || offset == 0xffff_ffff {
        if eocd_offset < 20 {
            return Err(ArchiveError::CorruptArchive);
        }
        file.seek(SeekFrom::Start(eocd_offset - 20))?;
        let mut locator = [0u8; 20];
        read_exact(file, &mut locator)?;
        if &locator[..4] != b"PK\x06\x07" {
            return Err(ArchiveError::CorruptArchive);
        }
        if u32_at(&locator, 4) != 0 || u32_at(&locator, 16) != 1 {
            return Err(ArchiveError::MissingVolume);
        }
        let zip64_offset = u64_at(&locator, 8);
        if zip64_offset
            .checked_add(56)
            .is_none_or(|end| end > eocd_offset - 20)
        {
            return Err(ArchiveError::CorruptArchive);
        }
        file.seek(SeekFrom::Start(zip64_offset))?;
        let mut header = [0u8; 56];
        read_exact(file, &mut header)?;
        if &header[..4] != b"PK\x06\x06" || u64_at(&header, 4) < 44 {
            return Err(ArchiveError::CorruptArchive);
        }
        if u64_at(&header, 4) > limits.max_metadata_bytes {
            return Err(ArchiveError::ResourceLimit);
        }
        if zip64_offset
            .checked_add(12)
            .and_then(|start| start.checked_add(u64_at(&header, 4)))
            != Some(eocd_offset - 20)
        {
            return Err(ArchiveError::CorruptArchive);
        }
        if u32_at(&header, 16) != 0
            || u32_at(&header, 20) != 0
            || u64_at(&header, 24) != u64_at(&header, 32)
        {
            return Err(ArchiveError::MissingVolume);
        }
        count = u64_at(&header, 32);
        size = u64_at(&header, 40);
        offset = u64_at(&header, 48);
        directory_end = zip64_offset;
    }
    if offset.checked_add(size) != Some(directory_end) || count > size / 46 {
        return Err(ArchiveError::CorruptArchive);
    }
    // Retained entry/map capacities and variable name/extra bytes (excluding the 46-byte fixed
    // central header already covered by the per-entry cost); projection nodes are charged later.
    let variable_bytes = size.saturating_sub(count.saturating_mul(46));
    let estimate = count
        .checked_mul(384)
        .and_then(|fixed| {
            variable_bytes
                .checked_mul(4)
                .and_then(|variable| fixed.checked_add(variable))
        })
        .and_then(|estimate| estimate.checked_add((eocd.len() as u64 - 22).saturating_mul(4)))
        .and_then(|estimate| estimate.checked_add(if eocd.len() > 22 { 64 } else { 0 }))
        .ok_or(ArchiveError::ResourceLimit)?;
    if count > limits.max_entries || estimate > limits.max_metadata_bytes {
        return Err(ArchiveError::ResourceLimit);
    }
    Ok(Directory {
        offset,
        size,
        count,
        comment: eocd[22..].to_vec(),
        retained: estimate,
        file_len,
    })
}

pub(crate) fn list(
    file: &mut File,
    selected: NameEncoding,
    limits: &ResourceLimits,
    control: &OperationControl,
) -> Result<Listed> {
    list_with_directory(file, selected, limits, control, None)
}

pub(crate) fn list_with_directory(
    file: &mut File,
    selected: NameEncoding,
    limits: &ResourceLimits,
    control: &OperationControl,
    captured: Option<&mut Option<crate::zip_container::Directory>>,
) -> Result<Listed> {
    control.record_work(|work| work.catalog_loads += 1);
    let mut central = directory(file, limits)?;
    list_from_directory(file, &mut central, selected, limits, control, captured)
}

fn list_from_directory(
    file: &mut File,
    central: &mut Directory,
    selected: NameEncoding,
    limits: &ResourceLimits,
    control: &OperationControl,
    mut captured: Option<&mut Option<crate::zip_container::Directory>>,
) -> Result<Listed> {
    let mut records = Vec::new();
    if captured.is_some() {
        central.retained = central
            .retained
            .checked_add(central.size)
            .and_then(|value| value.checked_add(central.count.checked_mul(128)?))
            .ok_or(ArchiveError::ResourceLimit)?;
        if central.retained > limits.max_metadata_bytes {
            return Err(ArchiveError::ResourceLimit);
        }
    }
    file.seek(SeekFrom::Start(central.offset))?;
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, &mut *file);
    let mut position = central.offset;
    let central_end = central.offset + central.size;
    let session = Uuid::new_v4();
    let mut entries: Vec<ArchiveEntry> = Vec::new();
    let mut names: HashMap<Vec<u8>, usize> = HashMap::new();
    let mut backend_safe = true;
    for ordinal in 0..central.count {
        control.checkpoint()?;
        let mut header = [0u8; 46];
        read_exact(&mut reader, &mut header)?;
        if &header[..4] != b"PK\x01\x02" {
            return Err(ArchiveError::CorruptArchive);
        }
        let name_length = usize::from(u16_at(&header, 28));
        let extra_length = usize::from(u16_at(&header, 30));
        let comment_length = usize::from(u16_at(&header, 32));
        let end = position
            .checked_add(46)
            .and_then(|after_header| {
                after_header.checked_add((name_length + extra_length + comment_length) as u64)
            })
            .ok_or(ArchiveError::CorruptArchive)?;
        if end > central_end {
            return Err(ArchiveError::CorruptArchive);
        }
        let mut raw_name = vec![0; name_length];
        let mut extra = vec![0; extra_length];
        read_exact(&mut reader, &mut raw_name)?;
        read_exact(&mut reader, &mut extra)?;
        let mut raw_comment = Vec::new();
        if captured.is_some() {
            raw_comment.resize(comment_length, 0);
            read_exact(&mut reader, &mut raw_comment)?;
        } else if comment_length > 0 {
            reader.seek_relative(comment_length as i64)?;
        }
        position = end;
        let disk = u16_at(&header, 34);
        let (display_path, provenance) = encoding::decode_zip(
            &raw_name,
            u16_at(&header, 8) & 0x800 != 0,
            &extra,
            selected,
            limits
                .max_working_bytes
                .min(limits.max_metadata_bytes - central.retained),
        )?;
        let kind = match u32_at(&header, 38) >> 28 {
            0xa => EntryKind::Link,
            0x4 => EntryKind::Directory,
            0 | 0x8 => {
                if display_path.ends_with(['/', '\\']) {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                }
            }
            _ => EntryKind::Special,
        };
        let mut warnings = Vec::new();
        if matches!(
            provenance,
            NameProvenance::UncertainCp437 | NameProvenance::Heuristic(_)
        ) && !raw_name.is_ascii()
        {
            warnings.push(EntryWarning::UncertainEncoding);
        }
        if matches!(kind, EntryKind::Link | EntryKind::Special) {
            warnings.push(EntryWarning::LinkNotExtracted);
        }
        if let Some(&previous) = names.get(&raw_name) {
            entries[previous]
                .warnings
                .push(EntryWarning::OutputCollision);
            warnings.push(EntryWarning::OutputCollision);
            backend_safe = false;
        } else {
            names.insert(raw_name.clone(), entries.len());
        }
        let mut size = u64::from(u32_at(&header, 24));
        let mut packed = u64::from(u32_at(&header, 20));
        let mut header_offset = u64::from(u32_at(&header, 42));
        if size == 0xffff_ffff
            || packed == 0xffff_ffff
            || header_offset == 0xffff_ffff
            || disk == 0xffff
        {
            let field = extra_field(&extra, 1)?.ok_or(ArchiveError::CorruptArchive)?;
            let mut cursor = 0;
            for value in [&mut size, &mut packed, &mut header_offset] {
                if *value == 0xffff_ffff {
                    let bytes = field
                        .get(cursor..cursor + 8)
                        .ok_or(ArchiveError::CorruptArchive)?;
                    *value = u64_at(bytes, 0);
                    cursor += 8;
                }
            }
            if disk == 0xffff {
                let bytes = field
                    .get(cursor..cursor + 4)
                    .ok_or(ArchiveError::CorruptArchive)?;
                if u32_at(bytes, 0) != 0 {
                    return Err(ArchiveError::MissingVolume);
                }
            }
        }
        if disk != 0 && disk != 0xffff {
            return Err(ArchiveError::MissingVolume);
        }
        if header_offset >= central.offset {
            return Err(ArchiveError::CorruptArchive);
        }
        if captured.is_some() {
            let mut raw = Vec::with_capacity(46 + name_length + extra_length + comment_length);
            raw.extend_from_slice(&header);
            raw.extend_from_slice(&raw_name);
            raw.extend_from_slice(&extra);
            raw.extend_from_slice(&raw_comment);
            records.push(crate::zip_container::Record {
                central: raw,
                local: header_offset,
                packed,
                size,
                disk: 0,
            });
        }
        entries.push(ArchiveEntry {
            id: EntryId { session, ordinal },
            raw_name,
            display_path,
            provenance,
            kind,
            size: Some(size),
            compressed_size: Some(packed),
            method: u16_at(&header, 10),
            encrypted: u16_at(&header, 8) & 1 != 0,
            crc32: Some(u32_at(&header, 16)),
            dos_modified: Some((u16_at(&header, 14), u16_at(&header, 12))),
            metadata: zip_metadata(
                &extra,
                u16_at(&header, 14),
                u16_at(&header, 12),
                header[5],
                u32_at(&header, 38),
            )?,
            zip: Some(crate::model::ZipLocation {
                header_offset,
                directory_offset: central.offset,
                flags: u16_at(&header, 8),
                zip64_sizes: u32_at(&header, 20) == u32::MAX || u32_at(&header, 24) == u32::MAX,
                aes: super::zip_aes::descriptor(
                    &extra,
                    u16_at(&header, 8),
                    u16_at(&header, 10),
                    packed,
                )?,
            }),
            warnings,
        });
    }
    drop(reader);
    if position != central_end {
        return Err(ArchiveError::CorruptArchive);
    }
    let retained = central.retained;
    crate::path_policy::annotate(&mut entries, control, retained, limits.max_metadata_bytes)?;
    if let Some(captured) = captured.as_mut() {
        **captured = Some(crate::zip_container::Directory {
            records,
            offset: central.offset,
            comment: central.comment.clone(),
        });
    }
    Ok((
        entries,
        String::from_utf8_lossy(&central.comment).into_owned(),
        backend_safe,
    ))
}

fn zip_metadata(
    extra: &[u8],
    date: u16,
    time: u16,
    host: u8,
    attributes: u32,
) -> Result<crate::metadata::OutputMetadata> {
    use crate::metadata::{ModifiedTime, OutputMetadata};
    let ntfs = extra_field(extra, 10)?;
    let unix = extra_field(extra, 0x5455)?;
    let modified = if let Some(bytes) = ntfs {
        if bytes.len() != 32 || u16_at(bytes, 4) != 1 || u16_at(bytes, 6) != 24 {
            Some(ModifiedTime::Invalid)
        } else {
            Some(ModifiedTime::FiletimeUtc {
                ticks: u64_at(bytes, 8),
            })
        }
    } else if let Some(bytes) = unix {
        // Central UT may carry only mtime while flags describe the local header's other times.
        if bytes.is_empty()
            || bytes[0] & !7 != 0
            || !(bytes.len() == 5 && bytes[0] & 1 != 0
                || bytes.len() == 1 + (bytes[0] & 7).count_ones() as usize * 4)
        {
            Some(ModifiedTime::Invalid)
        } else if bytes[0] & 1 != 0 {
            Some(ModifiedTime::UnixUtc {
                seconds: i64::from(u32_at(bytes, 1)),
                nanoseconds: 0,
                precision_ns: 1_000_000_000,
            })
        } else {
            (date != 0 || time != 0).then_some(ModifiedTime::DosLocal { date, time })
        }
    } else {
        (date != 0 || time != 0).then_some(ModifiedTime::DosLocal { date, time })
    };
    Ok(OutputMetadata {
        modified,
        attributes: matches!(host, 0 | 10 | 14).then_some(crate::metadata::WindowsAttributes {
            read_only: attributes & 1 != 0,
            hidden: attributes & 2 != 0,
        }),
    })
}

fn extra_field(extra: &[u8], tag: u16) -> Result<Option<&[u8]>> {
    let mut cursor = 0;
    let mut found = None;
    while cursor < extra.len() {
        let header = extra
            .get(cursor..cursor + 4)
            .ok_or(ArchiveError::CorruptArchive)?;
        let size = usize::from(u16_at(header, 2));
        let field = extra
            .get(cursor + 4..cursor + 4 + size)
            .ok_or(ArchiveError::CorruptArchive)?;
        if u16_at(header, 0) == tag && found.replace(field).is_some() {
            return Err(ArchiveError::CorruptArchive);
        }
        cursor += 4 + size;
    }
    Ok(found)
}

fn compression_method(entry: &ArchiveEntry) -> u16 {
    entry
        .zip
        .as_ref()
        .and_then(|location| location.aes)
        .map_or(entry.method, |aes| aes.method)
}

pub(crate) fn test(
    mut file: File,
    snapshot: &ArchiveSnapshot,
    limits: &ResourceLimits,
    control: &OperationControl,
    context: ReadContext<'_>,
    wanted: Option<&HashSet<u64>>,
) -> Result<ArchiveOutcome> {
    let mut records = ValidatedZip::new(&mut file, &snapshot.entries, limits, control, false)?;
    let mut outcome = ArchiveOutcome {
        files_verified: 0,
        bytes_verified: 0,
    };
    for entry in snapshot.entries.iter() {
        let ordinal = entry.id.ordinal;
        if wanted.is_some_and(|wanted| !wanted.contains(&ordinal)) {
            continue;
        }
        let total = &mut outcome.bytes_verified;
        // A member verified by an earlier attempt is not decoded again for the next password.
        let known = match context.keyring {
            Some(keyring) => keyring.proof(ordinal)?,
            None => None,
        };
        if let Some(proof) = known {
            *total = total
                .checked_add(proof.bytes)
                .ok_or(ArchiveError::ResourceLimit)?;
        } else if let Some(keyring) = context.keyring.filter(|_| entry.encrypted) {
            prove(&mut records, entry, limits, control, keyring, total)?;
        } else {
            let bytes = records.stream(
                ordinal,
                limits,
                control,
                context.password,
                total,
                |_| Ok(()),
            )?;
            if let Some(keyring) = context.keyring {
                keyring.record_plain(ordinal, bytes)?;
            }
        }
        if entry.kind != EntryKind::Directory {
            outcome.files_verified += 1;
        }
    }
    Ok(outcome)
}

/// Find the password of one encrypted member by decoding all of it without output.
/// ZipCrypto checks a single byte before decoding, so only the complete CRC settles a candidate.
fn prove(
    records: &mut ValidatedZip<'_>,
    entry: &ArchiveEntry,
    limits: &ResourceLimits,
    control: &OperationControl,
    keyring: &Keyring,
    total: &mut u64,
) -> Result<Proof> {
    let authenticated = entry
        .zip
        .as_ref()
        .is_some_and(|location| location.aes.is_some());
    keyring.resolve(entry.id.ordinal, Some(&entry.display_path), |password| {
        let before = *total;
        let mut produced = 0u64;
        records
            .stream(
                entry.id.ordinal,
                limits,
                control,
                password,
                total,
                |chunk| {
                    // A wrong key can inflate garbage far beyond the declared member.
                    produced = produced.saturating_add(chunk.len() as u64);
                    if entry.size.is_some_and(|size| produced > size) {
                        return Err(ArchiveError::AuthenticationOrDataError);
                    }
                    Ok(())
                },
            )
            .map_err(|error| {
                *total = before;
                Refusal::member(error, authenticated)
            })
    })
}

pub(crate) fn verify(
    file: &mut File,
    limits: &ResourceLimits,
    control: &OperationControl,
) -> Result<ArchiveVerifyResult> {
    control.checkpoint()?;
    control.record_work(|work| work.catalog_loads += 1);
    let file_len = file.metadata()?.len();
    let mut central = match directory(file, limits) {
        Ok(central) => central,
        Err(error @ ArchiveError::CorruptArchive) => {
            let span = (file_len > 0).then(|| ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: file_len.saturating_sub(65_536 + 22),
                end_byte_inclusive: file_len - 1,
                entry_ordinal: None,
            });
            return Ok(ArchiveVerifyResult::Corrupt { span, error });
        }
        Err(error) => return Err(error),
    };
    let (entries, _, _) = match list_from_directory(
        file,
        &mut central,
        NameEncoding::Auto,
        limits,
        control,
        None,
    ) {
        Ok(listed) => listed,
        Err(error @ ArchiveError::CorruptArchive) => {
            let central_end = central.offset.saturating_add(central.size);
            let span = (file_len > 0 && central.offset < file_len).then(|| {
                let end_byte_inclusive = if central.size > 0 {
                    central_end.saturating_sub(1).min(file_len - 1)
                } else {
                    file_len - 1
                };
                ArchiveCorruptSpan {
                    format: ArchiveFormat::Zip,
                    start_byte: central.offset,
                    end_byte_inclusive,
                    entry_ordinal: None,
                }
            });
            return Ok(ArchiveVerifyResult::Corrupt { span, error });
        }
        Err(error) => return Err(error),
    };
    let mut total = 0u64;
    for entry in entries.iter() {
        control.checkpoint()?;
        let Some(size) = entry.size else {
            let span = entry.zip.as_ref().and_then(|location| {
                (file_len > 0 && location.header_offset < file_len).then(|| ArchiveCorruptSpan {
                    format: ArchiveFormat::Zip,
                    start_byte: location.header_offset,
                    end_byte_inclusive: central
                        .offset
                        .saturating_sub(1)
                        .min(file_len - 1)
                        .max(location.header_offset),
                    entry_ordinal: Some(entry.id.ordinal),
                })
            });
            return Ok(ArchiveVerifyResult::Corrupt {
                span,
                error: ArchiveError::CorruptArchive,
            });
        };
        if !entry.encrypted {
            if size > limits.max_entry_bytes {
                return Err(ArchiveError::ResourceLimit);
            }
            total = total.checked_add(size).ok_or(ArchiveError::ResourceLimit)?;
            if total > limits.max_output_bytes {
                return Err(ArchiveError::ResourceLimit);
            }
        }
    }
    let operation_memory = (entries.len() as u64)
        .checked_mul(128)
        .and_then(|bytes| bytes.checked_add(256 * 1024))
        .ok_or(ArchiveError::ResourceLimit)?;
    if operation_memory > limits.max_working_bytes {
        return Err(ArchiveError::ResourceLimit);
    }
    let mut records =
        match ValidatedZip::new_from_directory(file, &central, &entries, limits, control, false) {
            Ok(records) => records,
            Err(plan::ZipVerifyFailure::Corrupt { span, error }) => {
                return Ok(ArchiveVerifyResult::Corrupt { span, error });
            }
            Err(plan::ZipVerifyFailure::Error(error)) => return Err(error),
        };
    let mut outcome = ArchiveOutcome {
        files_verified: 0,
        bytes_verified: 0,
    };
    let mut any_encrypted = false;
    for entry in entries.iter() {
        control.checkpoint()?;
        if entry.encrypted {
            any_encrypted = true;
            continue;
        }
        let record_end = records.record(entry.id.ordinal)?.end;
        let location = entry.zip.as_ref().ok_or(ArchiveError::CorruptArchive)?;
        let start_byte = location.header_offset;
        match records.stream(
            entry.id.ordinal,
            limits,
            control,
            None,
            &mut outcome.bytes_verified,
            |_| Ok(()),
        ) {
            Ok(_) => {
                if entry.kind != EntryKind::Directory {
                    outcome.files_verified += 1;
                }
            }
            Err(
                error @ (ArchiveError::CorruptArchive | ArchiveError::AuthenticationOrDataError),
            ) => {
                let span = (file_len > 0 && start_byte < file_len).then(|| ArchiveCorruptSpan {
                    format: ArchiveFormat::Zip,
                    start_byte,
                    end_byte_inclusive: record_end
                        .saturating_sub(1)
                        .min(file_len - 1)
                        .max(start_byte),
                    entry_ordinal: Some(entry.id.ordinal),
                });
                return Ok(ArchiveVerifyResult::Corrupt { span, error });
            }
            Err(error) => return Err(error),
        }
    }
    if any_encrypted {
        Ok(ArchiveVerifyResult::SkippedEncrypted)
    } else {
        control.finish_progress(ArchiveProgress {
            bytes: outcome.bytes_verified,
            files: outcome.files_verified,
            total_bytes: Some(total),
        });
        Ok(ArchiveVerifyResult::Verified(outcome))
    }
}

pub(crate) fn preflight_created(
    file: &mut File,
    entries: &[ArchiveEntry],
    limits: &ResourceLimits,
    control: &OperationControl,
) -> Result<()> {
    ValidatedZip::new(file, entries, limits, control, false).map(|_| ())
}

pub(crate) fn validate_descriptor(
    file: &mut File,
    entry: &ArchiveEntry,
    offset: u64,
    control: &OperationControl,
) -> Result<u64> {
    control.record_work(|work| work.zip_descriptor_checks += 1);
    let location = entry.zip.as_ref().ok_or(ArchiveError::CorruptArchive)?;
    let end = offset
        .checked_add(entry.compressed_size.ok_or(ArchiveError::CorruptArchive)?)
        .ok_or(ArchiveError::CorruptArchive)?;
    if location.flags & 8 == 0 {
        return Ok(end);
    }
    let mut bytes = [0; 24];
    let available = location
        .directory_offset
        .checked_sub(end)
        .ok_or(ArchiveError::CorruptArchive)?
        .min(24) as usize;
    control.record_work(|work| work.zip_record_seeks += 1);
    file.seek(SeekFrom::Start(end))?;
    read_exact(file, &mut bytes[..available])?;
    let size64 = location.zip64_sizes
        || entry.size.is_some_and(|size| size > u64::from(u32::MAX))
        || entry
            .compressed_size
            .is_some_and(|size| size > u64::from(u32::MAX));
    for prefix in [4, 0] {
        let length = prefix + if size64 { 20 } else { 12 };
        if available < length || prefix == 4 && &bytes[..4] != b"PK\x07\x08" {
            continue;
        }
        let crc = u32_at(&bytes, prefix);
        let packed = if size64 {
            u64_at(&bytes, prefix + 4)
        } else {
            u64::from(u32_at(&bytes, prefix + 4))
        };
        let size = if size64 {
            u64_at(&bytes, prefix + 12)
        } else {
            u64::from(u32_at(&bytes, prefix + 8))
        };
        if Some(crc) == entry.crc32
            && Some(packed) == entry.compressed_size
            && Some(size) == entry.size
        {
            return Ok(end + length as u64);
        }
    }
    Err(ArchiveError::CorruptArchive)
}

pub(crate) fn stream_entry(
    file: &mut File,
    entry: &ArchiveEntry,
    limits: &ResourceLimits,
    control: &OperationControl,
    password: Option<&str>,
    total: &mut u64,
    on_chunk: impl FnMut(&[u8]) -> Result<()>,
) -> Result<u64> {
    stream_at(
        file,
        (entry, None),
        limits,
        control,
        password,
        total,
        on_chunk,
    )
}

fn stream_at(
    file: &mut File,
    (entry, validated_offset): (&ArchiveEntry, Option<u64>),
    limits: &ResourceLimits,
    control: &OperationControl,
    password: Option<&str>,
    total: &mut u64,
    mut on_chunk: impl FnMut(&[u8]) -> Result<()>,
) -> Result<u64> {
    control.checkpoint()?;
    control.record_work(|work| work.zip_member_decodes += 1);
    let method = compression_method(entry);
    if !matches!(method, 0 | 8 | 9 | 12 | 14 | 93 | 95) {
        return Err(ArchiveError::UnsupportedMethod);
    }
    if method == 12 && limits.max_working_bytes < 8 * 1024 * 1024 {
        return Err(ArchiveError::ResourceLimit);
    }
    if entry.encrypted && limits.max_working_bytes < 1 << 20 {
        return Err(ArchiveError::ResourceLimit);
    }
    let offset = match validated_offset {
        Some(offset) => offset,
        None => validate_local(file, entry, control)?,
    };
    let packed = entry.compressed_size.ok_or(ArchiveError::CorruptArchive)?;
    let mut input =
        super::zip_crypto::Reader::new(&mut *file, offset, packed, entry, password, control)?;
    let payload_length = input.length();
    let authentication = |failure| {
        if entry.encrypted && failure == ArchiveError::CorruptArchive {
            ArchiveError::AuthenticationOrDataError
        } else {
            failure
        }
    };
    let mut checksum = crc32fast::Hasher::new();
    let mut bytes = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    let mut consume = |chunk: &[u8]| {
        bytes = bytes
            .checked_add(chunk.len() as u64)
            .ok_or(ArchiveError::ResourceLimit)?;
        *total = total
            .checked_add(chunk.len() as u64)
            .ok_or(ArchiveError::ResourceLimit)?;
        if bytes > limits.max_entry_bytes || *total > limits.max_output_bytes {
            return Err(ArchiveError::ResourceLimit);
        }
        checksum.update(chunk);
        on_chunk(chunk)?;
        control.publish(ArchiveProgress {
            bytes: *total,
            files: 0,
            total_bytes: None,
        });
        Ok(())
    };
    let consumed = if matches!(method, 93 | 95) {
        if method == 95 {
            super::xz::stream(&mut input, limits, control, &mut consume).map_err(authentication)?;
        } else {
            super::zstd::stream(&mut input, limits, control, &mut consume)
                .map_err(authentication)?;
        }
        // The adapter requires complete frames AND EOF of this exact bounded view.
        input.stream_position()?
    } else {
        let mut stream = Payload::new(
            (&mut input).take(payload_length),
            entry,
            limits,
            control.clone(),
        )
        .map_err(authentication)?;
        let mut read_us = 0u64;
        let streamed = (|| -> Result<u64> {
            loop {
                control.checkpoint()?;
                let started = std::time::Instant::now();
                let read = stream.read(&mut buffer);
                read_us = read_us
                    .saturating_add(started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64);
                let count = read.map_err(payload_error).map_err(authentication)?;
                control.checkpoint()?;
                if count == 0 {
                    break;
                }
                consume(&buffer[..count])?;
            }
            Ok(stream.compressed_consumed(payload_length))
        })();
        control.record_work(|work| {
            work.zip_payload_read_us = work.zip_payload_read_us.saturating_add(read_us)
        });
        streamed?
    };
    if Some(bytes) != entry.size
        || (entry
            .zip
            .as_ref()
            .and_then(|location| location.aes)
            .is_none_or(|aes| aes.version != 2)
            && Some(checksum.finalize()) != entry.crc32)
        || consumed != payload_length
    {
        return Err(authentication(ArchiveError::CorruptArchive));
    }
    Ok(bytes)
}

pub(crate) fn payload_error(failure: std::io::Error) -> ArchiveError {
    if let Some(typed) = failure
        .get_ref()
        .and_then(|value| value.downcast_ref::<ArchiveError>())
    {
        return *typed;
    }
    match failure.kind() {
        std::io::ErrorKind::OutOfMemory => ArchiveError::ResourceLimit,
        std::io::ErrorKind::InvalidData
        | std::io::ErrorKind::UnexpectedEof
        | std::io::ErrorKind::InvalidInput => ArchiveError::CorruptArchive,
        _ => ArchiveError::IoFailure,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ReadContext<'a> {
    pub password: Option<&'a str>,
    /// Members may use different passwords; takes the place of `password` when present.
    pub keyring: Option<&'a Keyring>,
    pub source_lease: Option<&'a crate::worker::NativeReadLease>,
}

pub(crate) fn extract(
    mut file: File,
    snapshot: &ArchiveSnapshot,
    plan: &crate::planning::ExtractionPlan,
    limits: &ResourceLimits,
    control: &OperationControl,
    context: ReadContext<'_>,
    output: &mut dyn crate::output::ArchiveOutput,
) -> Result<crate::output::ExtractOutcome> {
    let mut records = ValidatedZip::new(&mut file, &snapshot.entries, limits, control, false)?;
    extract_validated(
        &mut records,
        snapshot,
        plan,
        limits,
        control,
        context,
        output,
    )
}
pub(crate) fn extract_validated(
    records: &mut ValidatedZip<'_>,
    snapshot: &ArchiveSnapshot,
    plan: &crate::planning::ExtractionPlan,
    limits: &ResourceLimits,
    control: &OperationControl,
    context: ReadContext<'_>,
    output: &mut dyn crate::output::ArchiveOutput,
) -> Result<crate::output::ExtractOutcome> {
    if !records.matches(&snapshot.entries) {
        return Err(ArchiveError::SourceChanged);
    }
    let protected = context
        .source_lease
        .is_some_and(|lease| lease.protects(snapshot));
    prepare(records, snapshot, plan, limits, control, context, output)?;
    let relative = |name: &str| {
        plan.subfolder()
            .map_or_else(|| name.to_owned(), |root| format!("{root}/{name}"))
    };
    let mut result = crate::output::ExtractOutcome {
        files_committed: 0,
        bytes_committed: 0,
        skipped_special: plan.skipped_special(),
    };
    let mut decoded = 0u64;
    for planned in plan.files() {
        control.checkpoint()?;
        let entry = snapshot
            .entries
            .get(usize::try_from(planned.id().ordinal).map_err(|_| ArchiveError::ResourceLimit)?)
            .filter(|entry| entry.id == planned.id())
            .ok_or(ArchiveError::SourceChanged)?;
        if entry.kind != EntryKind::File {
            return Err(ArchiveError::UnsafePath);
        }
        output.confirm_zip_entry(entry, limits)?;
        let proof = match context.keyring.filter(|_| entry.encrypted) {
            Some(keyring) => Some(prove(records, entry, limits, control, keyring, &mut 0)?),
            None => None,
        };
        let password = proof.as_ref().map_or(context.password, Proof::password);
        let Some(token) =
            output.begin_extracted_file(&relative(planned.relative_path()), entry.size)?
        else {
            continue;
        };
        let operation = (|| {
            let bytes = records.stream(
                entry.id.ordinal,
                limits,
                control,
                password,
                &mut decoded,
                |chunk| output.write_file(token, chunk),
            )?;
            if !protected {
                crate::engine::ensure_revision(records.file(), &snapshot.revision, control)?;
            }
            control.checkpoint()?;
            entry.metadata.validate()?;
            output.set_file_metadata(token, entry.metadata)?;
            output.commit_file(token)?;
            Ok(bytes)
        })();
        match operation {
            Ok(bytes) => {
                result.files_committed += 1;
                result.bytes_committed += bytes;
            }
            Err(error) => {
                output.abort_file(token);
                return Err(error);
            }
        }
    }
    control.finish_progress(ArchiveProgress {
        bytes: result.bytes_committed,
        files: result.files_committed,
        total_bytes: plan.total_bytes(),
    });
    Ok(result)
}

fn prepare(
    records: &mut ValidatedZip<'_>,
    snapshot: &ArchiveSnapshot,
    plan: &crate::planning::ExtractionPlan,
    limits: &ResourceLimits,
    control: &OperationControl,
    context: ReadContext<'_>,
    output: &mut dyn crate::output::ArchiveOutput,
) -> Result<()> {
    let mut directory_bytes = 0;
    for id in &plan.explicit_directories {
        control.checkpoint()?;
        let entry = snapshot
            .entries
            .get(usize::try_from(id.ordinal).map_err(|_| ArchiveError::ResourceLimit)?)
            .filter(|entry| entry.id == *id && entry.kind == EntryKind::Directory)
            .ok_or(ArchiveError::SourceChanged)?;
        if let Some(keyring) = context.keyring.filter(|_| entry.encrypted) {
            prove(
                records,
                entry,
                limits,
                control,
                keyring,
                &mut directory_bytes,
            )?;
            continue;
        }
        records.stream(
            entry.id.ordinal,
            limits,
            control,
            context.password,
            &mut directory_bytes,
            |_| Ok(()),
        )?;
    }
    if !context
        .source_lease
        .is_some_and(|lease| lease.protects(snapshot))
    {
        crate::engine::ensure_revision(records.file(), &snapshot.revision, control)?;
    }
    if let Some(root) = plan.subfolder() {
        control.checkpoint()?;
        output.ensure_directory(root)?;
    }
    for directory in plan.directories() {
        control.checkpoint()?;
        let relative = plan.subfolder().map_or_else(
            || directory.to_owned(),
            |root| format!("{root}/{directory}"),
        );
        output.ensure_directory(&relative)?;
    }
    Ok(())
}

enum Payload<R: Read> {
    Stored(std::io::Take<R>),
    Deflated(Box<Deflated<R>>),
    Bzip2(Box<super::zip_bzip2::Bzip2<R>>),
    Deflate64(Box<super::zip_deflate64::Deflate64<R>>),
    Lzma(Box<super::zip_lzma::Lzma<R>>),
}
impl<R: Read> Payload<R> {
    fn new(
        input: std::io::Take<R>,
        entry: &ArchiveEntry,
        limits: &ResourceLimits,
        control: OperationControl,
    ) -> Result<Self> {
        let method = compression_method(entry);
        Ok(if method == 0 {
            Self::Stored(input)
        } else if method == 9 {
            if limits.max_working_bytes < 1 << 20 {
                return Err(ArchiveError::ResourceLimit);
            }
            Self::Deflate64(Box::new(super::zip_deflate64::Deflate64::new(
                input, control,
            )))
        } else if method == 12 {
            Self::Bzip2(Box::new(super::zip_bzip2::Bzip2::new(input, control)))
        } else if method == 14 {
            Self::Lzma(Box::new(super::zip_lzma::Lzma::new(
                input,
                entry.size.ok_or(ArchiveError::CorruptArchive)?,
                entry
                    .zip
                    .as_ref()
                    .ok_or(ArchiveError::CorruptArchive)?
                    .flags,
                limits,
                control,
            )?))
        } else {
            Self::Deflated(Box::new(Deflated::new(input, control, true)))
        })
    }
    fn compressed_consumed(&self, packed: u64) -> u64 {
        match self {
            Self::Stored(input) => packed - input.limit(),
            Self::Deflated(input) => input.decoder.total_in(),
            Self::Bzip2(input) => input.consumed(),
            Self::Deflate64(input) => input.consumed(),
            Self::Lzma(input) => input.consumed(),
        }
    }
}
impl<R: Read> Read for Payload<R> {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Stored(input) => input.read(output),
            Self::Deflated(input) => input.read(output),
            Self::Bzip2(input) => input.read(output),
            Self::Deflate64(input) => input.read(output),
            Self::Lzma(input) => input.read(output),
        }
    }
}

pub(crate) struct Deflated<R: Read> {
    input: std::io::Take<R>,
    decoder: flate2::Decompress,
    buffer: [u8; 8192],
    start: usize,
    end: usize,
    inflate_us: u64,
    inflate_calls: u64,
    finished: bool,
    control: OperationControl,
    track_zip_work: bool,
}
impl<R: Read> Deflated<R> {
    pub(crate) fn new(
        input: std::io::Take<R>,
        control: OperationControl,
        track_zip_work: bool,
    ) -> Self {
        Self {
            input,
            decoder: flate2::Decompress::new(false),
            buffer: [0; 8192],
            start: 0,
            end: 0,
            inflate_us: 0,
            inflate_calls: 0,
            finished: false,
            control,
            track_zip_work,
        }
    }
    #[cfg(feature = "isolated-codecs")]
    pub(crate) fn consumed(&self) -> u64 {
        self.decoder.total_in()
    }
}
impl<R: Read> Drop for Deflated<R> {
    fn drop(&mut self) {
        if !self.track_zip_work {
            return;
        }
        self.control.record_work(|work| {
            work.zip_inflate_us = work.zip_inflate_us.saturating_add(self.inflate_us);
            work.zip_inflate_calls = work.zip_inflate_calls.saturating_add(self.inflate_calls);
        });
    }
}
impl<R: Read> Read for Deflated<R> {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        if output.is_empty() || self.finished {
            return Ok(0);
        }
        loop {
            self.control.checkpoint().map_err(std::io::Error::other)?;
            if self.start == self.end {
                self.end = self.input.read(&mut self.buffer)?;
                self.start = 0;
            }
            let before_in = self.decoder.total_in();
            let before_out = self.decoder.total_out();
            let flush = if self.start == self.end {
                flate2::FlushDecompress::Finish
            } else {
                flate2::FlushDecompress::None
            };
            let started = std::time::Instant::now();
            let decoded =
                self.decoder
                    .decompress(&self.buffer[self.start..self.end], output, flush);
            self.inflate_us = self
                .inflate_us
                .saturating_add(started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64);
            self.inflate_calls += 1;
            let status =
                decoded.map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
            let consumed = (self.decoder.total_in() - before_in) as usize;
            let produced = (self.decoder.total_out() - before_out) as usize;
            self.start += consumed;
            if status == flate2::Status::StreamEnd {
                self.finished = true;
            }
            if produced > 0 || self.finished {
                return Ok(produced);
            }
            if consumed == 0 {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
        }
    }
}

pub(crate) fn validate_local(
    file: &mut File,
    entry: &ArchiveEntry,
    control: &OperationControl,
) -> Result<u64> {
    local_record(file, entry, control, None).map(|(offset, _)| offset)
}

fn local_record(
    file: &mut File,
    entry: &ArchiveEntry,
    control: &OperationControl,
    header_credit: Option<(u64, bool)>,
) -> Result<(u64, Vec<u8>)> {
    control.record_work(|work| {
        work.zip_local_checks += 1;
        work.zip_record_seeks += 1;
    });
    let location = entry.zip.as_ref().ok_or(ArchiveError::CorruptArchive)?;
    file.seek(SeekFrom::Start(location.header_offset))?;
    let mut local = [0u8; 30];
    read_exact(file, &mut local)?;
    if &local[..4] != b"PK\x03\x04"
        || u16_at(&local, 6) != location.flags
        || u16_at(&local, 8) != entry.method
        || entry.dos_modified != Some((u16_at(&local, 12), u16_at(&local, 10)))
    {
        return Err(ArchiveError::CorruptArchive);
    }
    let name_size = usize::from(u16_at(&local, 26));
    let extra_size = usize::from(u16_at(&local, 28));
    let header_size = 30 + name_size + extra_size;
    if header_credit
        .is_some_and(|(credit, retain)| (header_size as u64) * if retain { 2 } else { 1 } > credit)
    {
        return Err(ArchiveError::ResourceLimit);
    }
    let data_offset = location
        .header_offset
        .checked_add(30 + name_size as u64 + extra_size as u64)
        .ok_or(ArchiveError::CorruptArchive)?;
    if data_offset
        .checked_add(entry.compressed_size.ok_or(ArchiveError::CorruptArchive)?)
        .is_none_or(|end| end > location.directory_offset)
    {
        return Err(ArchiveError::CorruptArchive);
    }
    let mut name = vec![0u8; name_size];
    let mut extra = vec![0u8; extra_size];
    read_exact(file, &mut name)?;
    read_exact(file, &mut extra)?;
    if name != entry.raw_name
        || super::zip_aes::descriptor(
            &extra,
            location.flags,
            entry.method,
            entry.compressed_size.ok_or(ArchiveError::CorruptArchive)?,
        )? != location.aes
    {
        return Err(ArchiveError::CorruptArchive);
    }
    let mut size = u64::from(u32_at(&local, 22));
    let mut packed = u64::from(u32_at(&local, 18));
    if size == 0xffff_ffff || packed == 0xffff_ffff {
        let value = extra_field(&extra, 1)?.ok_or(ArchiveError::CorruptArchive)?;
        let mut cursor = 0;
        for field in [&mut size, &mut packed] {
            if *field == 0xffff_ffff {
                *field = u64_at(
                    value
                        .get(cursor..cursor + 8)
                        .ok_or(ArchiveError::CorruptArchive)?,
                    0,
                );
                cursor += 8;
            }
        }
    }
    let descriptor = location.flags & 8 != 0;
    if (!descriptor || size != 0) && Some(size) != entry.size
        || (!descriptor || packed != 0) && Some(packed) != entry.compressed_size
        || (!descriptor || u32_at(&local, 14) != 0) && Some(u32_at(&local, 14)) != entry.crc32
    {
        return Err(ArchiveError::CorruptArchive);
    }
    let header = if header_credit.is_some_and(|(_, retain)| retain) {
        let mut bytes = Vec::with_capacity(header_size);
        bytes.extend_from_slice(&local);
        bytes.extend_from_slice(&name);
        bytes.extend_from_slice(&extra);
        bytes
    } else {
        Vec::new()
    };
    Ok((data_offset, header))
}

pub(crate) struct ReclamationLayout {
    pub extents: Vec<(u64, u64, u64)>,
    pub structure: Vec<u8>,
}

/// Qualify a complete ordinary ZIP layout without reading any file payload. The returned
/// retained structure is compared byte-for-byte on fresh-process reclamation continuation.
pub(crate) fn reclamation_layout(
    file: &mut File,
    entries: &[ArchiveEntry],
    limits: &ResourceLimits,
    control: &OperationControl,
) -> Result<ReclamationLayout> {
    preflight_created(file, entries, limits, control)?;
    let central = directory(file, limits)?;
    let length = file.metadata()?.len();
    // Classic EOCD follows the central directory directly; ZIP64 and application trailers
    // cannot enter the destructive adapter, even when the ordinary reader supports them.
    file.seek(SeekFrom::Start(central.offset + central.size))?;
    let mut eocd = [0u8; 22];
    read_exact(file, &mut eocd)?;
    if &eocd[..4] != b"PK\x05\x06"
        || u16_at(&eocd, 10) == u16::MAX
        || u32_at(&eocd, 12) == u32::MAX
        || u32_at(&eocd, 16) == u32::MAX
        || central.offset + central.size + 22 + u64::from(u16_at(&eocd, 20)) != length
        || entries.is_empty()
    {
        return Err(ArchiveError::ReclamationUnsupported);
    }
    let mut records = Vec::with_capacity(entries.len());
    let mut ordered = Vec::with_capacity(entries.len());
    for entry in entries {
        control.checkpoint()?;
        let location = entry.zip.as_ref().ok_or(ArchiveError::CorruptArchive)?;
        if entry.encrypted
            || entry.method != 0
            || location.zip64_sizes
            || location.aes.is_some()
            || location.flags & !(8 | 0x800) != 0
            || !matches!(entry.kind, EntryKind::File | EntryKind::Directory)
            || entry.size != entry.compressed_size
            || !entry.warnings.is_empty()
        {
            return Err(ArchiveError::ReclamationUnsupported);
        }
        entry.metadata.validate()?;
        let payload = validate_local(file, entry, control)?;
        let payload_end = payload
            .checked_add(entry.size.ok_or(ArchiveError::CorruptArchive)?)
            .ok_or(ArchiveError::CorruptArchive)?;
        let end = validate_descriptor(file, entry, payload, control)?;
        file.seek(SeekFrom::Start(location.header_offset))?;
        let mut local = [0u8; 30];
        read_exact(file, &mut local)?;
        if u16_at(&local, 4) > 20
            || u32_at(&local, 18) == u32::MAX
            || u32_at(&local, 22) == u32::MAX
        {
            return Err(ArchiveError::ReclamationUnsupported);
        }
        records.push((payload, payload_end, end));
        ordered.push((location.header_offset, payload, payload_end, end));
    }
    ordered.sort_unstable();
    let mut cursor = 0;
    for &(header, _, _, end) in &ordered {
        if header != cursor {
            return Err(ArchiveError::ReclamationUnsupported);
        }
        cursor = end;
    }
    if cursor != central.offset {
        return Err(ArchiveError::ReclamationUnsupported);
    }
    let retained = ordered
        .iter()
        .try_fold(
            length - central.offset,
            |sum, (header, start, end, record_end)| {
                sum.checked_add(start - header)?
                    .checked_add(record_end - end)
            },
        )
        .ok_or(ArchiveError::ResourceLimit)?;
    // The sealed base64 structure and envelope must fit one acknowledged private call.
    if retained > 44 * 1024 || retained > limits.max_metadata_bytes {
        return Err(ArchiveError::ResourceLimit);
    }
    let mut structure = Vec::with_capacity(retained as usize);
    for &(header, start, end, record_end) in &ordered {
        for (offset, count) in [(header, start - header), (end, record_end - end)] {
            file.seek(SeekFrom::Start(offset))?;
            let before = structure.len();
            structure.resize(before + count as usize, 0);
            read_exact(file, &mut structure[before..])?;
        }
    }
    file.seek(SeekFrom::Start(central.offset))?;
    let before = structure.len();
    structure.resize(retained as usize, 0);
    read_exact(file, &mut structure[before..])?;
    Ok(ReclamationLayout {
        extents: records,
        structure,
    })
}
