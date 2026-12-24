use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use flate2::write::DeflateDecoder;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::http::{TransferDirective, move_final_no_replace};
use crate::{
    DownloadProbe, DownloadRequest, DownloadTaskId, DownloadTransferControl, HttpDownloadClient,
    HttpDownloadError, ResourceValidator, is_safe_windows_file_name,
};

pub const REMOTE_ZIP_EOCD_WINDOW_BYTES: u64 = 66 * 1024;
pub const REMOTE_ZIP_MAX_CENTRAL_DIRECTORY_BYTES: u64 = 16 * 1024 * 1024;
pub const REMOTE_ZIP_MAX_ENTRIES: usize = 10_000;

const REMOTE_ZIP_MAX_PATH_BYTES: usize = 512;
const REMOTE_ZIP_MAX_PATH_DEPTH: usize = 64;

const ZIP_EOCD_MIN_BYTES: usize = 22;
const ZIP64_EOCD_LOCATOR_BYTES: usize = 20;
const ZIP64_EOCD_RECORD_MIN_BYTES: usize = 56;
const ZIP_CD_HEADER_MIN_BYTES: usize = 46;
const ZIP_LFH_FIXED_BYTES: usize = 30;

const ZIP_EOCD_SIGNATURE: u32 = 0x0605_4b50;
const ZIP64_EOCD_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const ZIP64_EOCD_SIGNATURE: u32 = 0x0606_4b50;
const ZIP_CD_HEADER_SIGNATURE: u32 = 0x0201_4b50;
const ZIP_LFH_SIGNATURE: u32 = 0x0403_4b50;
const ZIP64_EXTRA_HEADER_ID: u16 = 0x0001;

const ZIP_METHOD_STORED: u16 = 0;
const ZIP_METHOD_DEFLATE: u16 = 8;
const ZIP_METHOD_AES: u16 = 99;
const ZIP_FLAG_ENCRYPTED: u16 = 0x0001;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteZipEntry {
    pub path: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub compression_method: u16,
    pub crc32: u32,
    pub local_header_offset: u64,
    pub encrypted: bool,
    pub is_directory: bool,
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteZipPreview {
    pub final_url: String,
    pub total_archive_bytes: u64,
    pub validator: ResourceValidator,
    pub entries: Vec<RemoteZipEntry>,
    pub zip64: bool,
    pub bytes_fetched: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedRemoteZipFile {
    pub entry_path: String,
    pub temporary_path: PathBuf,
    pub final_path: PathBuf,
    pub uncompressed_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteZipExtractionOutcome {
    pub files: Vec<PreparedRemoteZipFile>,
    pub compressed_bytes_transferred: u64,
    pub uncompressed_bytes_written: u64,
}

#[derive(Debug, Error)]
pub enum RemoteZipError {
    #[error("远端服务器不支持 HTTP Range 或未提供文件总大小，无法局部预览 ZIP")]
    RangeUnsupported,
    #[error("远端文件不是受支持的 ZIP 结构: {0}")]
    InvalidZip(&'static str),
    #[error("ZIP 中央目录体积 ({size} 字节) 超出安全上限 ({max} 字节)")]
    CentralDirectoryTooLarge { size: u64, max: u64 },
    #[error("ZIP 条目数 ({count}) 超出安全上限 ({max})")]
    TooManyEntries { count: usize, max: usize },
    #[error("ZIP 条目包含不安全的路径或文件名，已拒绝提取")]
    UnsafeEntryPath,
    #[error("暂不支持从远端 ZIP 局部提取加密成员")]
    EncryptedEntry,
    #[error("暂不支持的 ZIP 压缩算法 ({0})，仅支持 Stored 与 Deflate")]
    UnsupportedCompression(u16),
    #[error("所选 ZIP 成员不存在或不是可提取的文件")]
    EntryNotFound,
    #[error("远端 ZIP 文件在预览或提取期间已发生变化")]
    ResourceChanged,
    #[error("ZIP 成员 CRC-32 校验失败（期望 {expected:#010x}，实际 {actual:#010x}）")]
    CrcMismatch { expected: u32, actual: u32 },
    #[error("ZIP 成员解压输出超过声明大小 ({expected} 字节)，已中止提取")]
    SizeOverflow { expected: u64 },
    #[error("ZIP 成员解压后大小不匹配（期望 {expected} 字节，实际 {actual} 字节）")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("目标文件已存在: {}", .0.display())]
    DestinationExists(PathBuf),
    #[error(transparent)]
    Http(#[from] HttpDownloadError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("远端 ZIP 提取已暂停")]
    Paused,
    #[error("远端 ZIP 提取已取消")]
    Cancelled,
}

impl RemoteZipError {
    pub(crate) fn io_error(&self) -> Option<&io::Error> {
        match self {
            Self::Io(error) => Some(error),
            Self::Http(error) => error.io_error(),
            _ => None,
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::RangeUnsupported => "range_unsupported",
            Self::InvalidZip(_) => "invalid_zip",
            Self::CentralDirectoryTooLarge { .. } => "central_directory_too_large",
            Self::TooManyEntries { .. } => "too_many_entries",
            Self::UnsafeEntryPath => "unsafe_entry_path",
            Self::EncryptedEntry => "encrypted_entry",
            Self::UnsupportedCompression(_) => "unsupported_compression",
            Self::EntryNotFound => "entry_not_found",
            Self::ResourceChanged => "resource_changed",
            Self::CrcMismatch { .. } => "crc_mismatch",
            Self::SizeOverflow { .. } => "size_overflow",
            Self::SizeMismatch { .. } => "size_mismatch",
            Self::DestinationExists(_) => "destination_exists",
            Self::Http(error) => error.kind(),
            Self::Io(_) => "io",
            Self::Paused => "paused",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Validates and converts a ZIP entry path into a safe relative `PathBuf`.
/// Rejects Zip-Slip (`..`), leading slashes, drive prefixes, ADS colons,
/// control characters, excessive depth/length, and unsafe Windows names.
pub fn sanitize_remote_zip_relative_path(raw: &str) -> Result<PathBuf, RemoteZipError> {
    if raw.is_empty() || raw.len() > REMOTE_ZIP_MAX_PATH_BYTES {
        return Err(RemoteZipError::UnsafeEntryPath);
    }
    if raw.starts_with('/') || raw.starts_with('\\') || raw.contains('\0') {
        return Err(RemoteZipError::UnsafeEntryPath);
    }
    if raw.ends_with('/') || raw.ends_with('\\') {
        return Err(RemoteZipError::UnsafeEntryPath);
    }
    let mut relative = PathBuf::new();
    let mut depth = 0usize;
    for segment in raw.split(['/', '\\']) {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains(':')
            || !is_safe_windows_file_name(segment)
        {
            return Err(RemoteZipError::UnsafeEntryPath);
        }
        depth += 1;
        if depth > REMOTE_ZIP_MAX_PATH_DEPTH {
            return Err(RemoteZipError::UnsafeEntryPath);
        }
        relative.push(segment);
    }
    if depth == 0 {
        return Err(RemoteZipError::UnsafeEntryPath);
    }
    Ok(relative)
}

fn sanitize_directory_entry_path(raw: &str) -> Result<PathBuf, RemoteZipError> {
    let trimmed = raw.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return Err(RemoteZipError::UnsafeEntryPath);
    }
    sanitize_remote_zip_relative_path(trimmed)
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, RemoteZipError> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or(RemoteZipError::InvalidZip("unexpected EOF reading u16"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, RemoteZipError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or(RemoteZipError::InvalidZip("unexpected EOF reading u32"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(bytes: &[u8], offset: usize) -> Result<u64, RemoteZipError> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or(RemoteZipError::InvalidZip("unexpected EOF reading u64"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EocdLocation {
    eocd_tail_offset: usize,
    entries_16: u16,
    cd_size_32: u32,
    cd_offset_32: u32,
    zip64_eocd_offset: Option<u64>,
}

fn locate_eocd(tail: &[u8]) -> Result<EocdLocation, RemoteZipError> {
    if tail.len() < ZIP_EOCD_MIN_BYTES {
        return Err(RemoteZipError::InvalidZip(
            "archive is smaller than minimum EOCD size",
        ));
    }
    let max_start = tail.len() - ZIP_EOCD_MIN_BYTES;
    for pos in (0..=max_start).rev() {
        if read_u32_le(tail, pos)? != ZIP_EOCD_SIGNATURE {
            continue;
        }
        let comment_len = usize::from(read_u16_le(tail, pos + 20)?);
        if pos + ZIP_EOCD_MIN_BYTES + comment_len != tail.len() {
            continue;
        }
        let disk_number = read_u16_le(tail, pos + 4)?;
        let cd_start_disk = read_u16_le(tail, pos + 6)?;
        if (disk_number != 0 && disk_number != u16::MAX)
            || (cd_start_disk != 0 && cd_start_disk != u16::MAX)
        {
            return Err(RemoteZipError::InvalidZip(
                "multi-disk ZIP archives are not supported",
            ));
        }
        let entries_16 = read_u16_le(tail, pos + 10)?;
        let cd_size_32 = read_u32_le(tail, pos + 12)?;
        let cd_offset_32 = read_u32_le(tail, pos + 16)?;

        let zip64_eocd_offset = if pos >= ZIP64_EOCD_LOCATOR_BYTES {
            let loc_pos = pos - ZIP64_EOCD_LOCATOR_BYTES;
            if read_u32_le(tail, loc_pos)? == ZIP64_EOCD_LOCATOR_SIGNATURE {
                let zip64_disk = read_u32_le(tail, loc_pos + 4)?;
                let total_disks = read_u32_le(tail, loc_pos + 16)?;
                if zip64_disk != 0 || total_disks > 1 {
                    return Err(RemoteZipError::InvalidZip(
                        "multi-disk ZIP64 archives are not supported",
                    ));
                }
                Some(read_u64_le(tail, loc_pos + 8)?)
            } else {
                None
            }
        } else {
            None
        };

        return Ok(EocdLocation {
            eocd_tail_offset: pos,
            entries_16,
            cd_size_32,
            cd_offset_32,
            zip64_eocd_offset,
        });
    }
    Err(RemoteZipError::InvalidZip(
        "end of central directory signature not found",
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResolvedCentralDirectory {
    entry_count: u64,
    cd_size: u64,
    cd_offset: u64,
    zip64: bool,
}

fn parse_zip64_eocd_record(record: &[u8]) -> Result<ResolvedCentralDirectory, RemoteZipError> {
    if record.len() < ZIP64_EOCD_RECORD_MIN_BYTES {
        return Err(RemoteZipError::InvalidZip("ZIP64 EOCD record truncated"));
    }
    if read_u32_le(record, 0)? != ZIP64_EOCD_SIGNATURE {
        return Err(RemoteZipError::InvalidZip(
            "invalid ZIP64 EOCD record signature",
        ));
    }
    let record_size = read_u64_le(record, 4)?;
    if record_size < 44 {
        return Err(RemoteZipError::InvalidZip("invalid ZIP64 EOCD record size"));
    }
    let disk_number = read_u32_le(record, 16)?;
    let cd_start_disk = read_u32_le(record, 20)?;
    if disk_number != 0 || cd_start_disk != 0 {
        return Err(RemoteZipError::InvalidZip(
            "multi-disk ZIP64 archives are not supported",
        ));
    }
    let entry_count = read_u64_le(record, 32)?;
    let cd_size = read_u64_le(record, 40)?;
    let cd_offset = read_u64_le(record, 48)?;
    Ok(ResolvedCentralDirectory {
        entry_count,
        cd_size,
        cd_offset,
        zip64: true,
    })
}

type Zip64ExtraFields = (Option<u64>, Option<u64>, Option<u64>);

fn parse_zip64_extra_field(
    extra: &[u8],
    need_uncompressed: bool,
    need_compressed: bool,
    need_offset: bool,
) -> Result<Zip64ExtraFields, RemoteZipError> {
    let mut cursor = 0usize;
    while cursor + 4 <= extra.len() {
        let header_id = read_u16_le(extra, cursor)?;
        let data_size = usize::from(read_u16_le(extra, cursor + 2)?);
        let data_start = cursor + 4;
        let Some(data_end) = data_start.checked_add(data_size) else {
            return Err(RemoteZipError::InvalidZip("ZIP extra field overflow"));
        };
        let Some(field) = extra.get(data_start..data_end) else {
            return Err(RemoteZipError::InvalidZip("ZIP extra field truncated"));
        };
        if header_id == ZIP64_EXTRA_HEADER_ID {
            let mut pos = 0usize;
            let uncompressed = if need_uncompressed {
                let value = read_u64_le(field, pos)?;
                pos += 8;
                Some(value)
            } else {
                None
            };
            let compressed = if need_compressed {
                let value = read_u64_le(field, pos)?;
                pos += 8;
                Some(value)
            } else {
                None
            };
            let offset = if need_offset {
                let value = read_u64_le(field, pos)?;
                Some(value)
            } else {
                None
            };
            return Ok((uncompressed, compressed, offset));
        }
        cursor = data_end;
    }
    Ok((None, None, None))
}

pub(crate) fn parse_central_directory(
    cd_bytes: &[u8],
    expected_entries: u64,
    total_archive_bytes: u64,
) -> Result<Vec<RemoteZipEntry>, RemoteZipError> {
    if expected_entries > REMOTE_ZIP_MAX_ENTRIES as u64 {
        return Err(RemoteZipError::TooManyEntries {
            count: usize::try_from(expected_entries).unwrap_or(usize::MAX),
            max: REMOTE_ZIP_MAX_ENTRIES,
        });
    }
    let mut entries = Vec::with_capacity(usize::try_from(expected_entries).unwrap_or(0).min(1024));
    let mut cursor = 0usize;

    while cursor < cd_bytes.len() {
        if entries.len() >= REMOTE_ZIP_MAX_ENTRIES {
            return Err(RemoteZipError::TooManyEntries {
                count: entries.len() + 1,
                max: REMOTE_ZIP_MAX_ENTRIES,
            });
        }
        if cursor + ZIP_CD_HEADER_MIN_BYTES > cd_bytes.len() {
            return Err(RemoteZipError::InvalidZip(
                "truncated central directory header",
            ));
        }
        if read_u32_le(cd_bytes, cursor)? != ZIP_CD_HEADER_SIGNATURE {
            return Err(RemoteZipError::InvalidZip(
                "invalid central directory entry signature",
            ));
        }
        let flags = read_u16_le(cd_bytes, cursor + 8)?;
        let method = read_u16_le(cd_bytes, cursor + 10)?;
        let crc32 = read_u32_le(cd_bytes, cursor + 16)?;
        let comp_32 = read_u32_le(cd_bytes, cursor + 20)?;
        let uncomp_32 = read_u32_le(cd_bytes, cursor + 24)?;
        let name_len = usize::from(read_u16_le(cd_bytes, cursor + 28)?);
        let extra_len = usize::from(read_u16_le(cd_bytes, cursor + 30)?);
        let comment_len = usize::from(read_u16_le(cd_bytes, cursor + 32)?);
        let local_offset_32 = read_u32_le(cd_bytes, cursor + 42)?;

        let name_start = cursor + ZIP_CD_HEADER_MIN_BYTES;
        let extra_start = name_start
            .checked_add(name_len)
            .ok_or(RemoteZipError::InvalidZip("entry name length overflow"))?;
        let comment_start = extra_start
            .checked_add(extra_len)
            .ok_or(RemoteZipError::InvalidZip("entry extra length overflow"))?;
        let next_cursor = comment_start
            .checked_add(comment_len)
            .ok_or(RemoteZipError::InvalidZip("entry comment length overflow"))?;
        if next_cursor > cd_bytes.len() {
            return Err(RemoteZipError::InvalidZip(
                "central directory entry exceeds directory bounds",
            ));
        }

        let name_bytes = &cd_bytes[name_start..extra_start];
        let extra_bytes = &cd_bytes[extra_start..comment_start];
        let raw_path = String::from_utf8_lossy(name_bytes).into_owned();

        let need_uncomp = uncomp_32 == u32::MAX;
        let need_comp = comp_32 == u32::MAX;
        let need_offset = local_offset_32 == u32::MAX;
        let (extra_uncomp, extra_comp, extra_offset) = if need_uncomp || need_comp || need_offset {
            parse_zip64_extra_field(extra_bytes, need_uncomp, need_comp, need_offset)?
        } else {
            (None, None, None)
        };

        let uncompressed_size = if need_uncomp {
            extra_uncomp.ok_or(RemoteZipError::InvalidZip(
                "missing ZIP64 uncompressed size",
            ))?
        } else {
            u64::from(uncomp_32)
        };
        let compressed_size = if need_comp {
            extra_comp.ok_or(RemoteZipError::InvalidZip("missing ZIP64 compressed size"))?
        } else {
            u64::from(comp_32)
        };
        let local_header_offset = if need_offset {
            extra_offset.ok_or(RemoteZipError::InvalidZip(
                "missing ZIP64 local header offset",
            ))?
        } else {
            u64::from(local_offset_32)
        };

        let is_directory = raw_path.ends_with('/') || raw_path.ends_with('\\');
        let encrypted = (flags & ZIP_FLAG_ENCRYPTED) != 0 || method == ZIP_METHOD_AES;
        let safe_path = if is_directory {
            sanitize_directory_entry_path(&raw_path).is_ok()
        } else {
            sanitize_remote_zip_relative_path(&raw_path).is_ok()
        };

        let (supported, unsupported_reason) = if is_directory {
            (false, Some("目录条目".to_owned()))
        } else if !safe_path {
            (false, Some("包含不安全路径".to_owned()))
        } else if encrypted {
            (false, Some("暂不支持加密文件".to_owned()))
        } else if !matches!(method, ZIP_METHOD_STORED | ZIP_METHOD_DEFLATE) {
            (false, Some(format!("不支持压缩方式 ({method})")))
        } else if local_header_offset
            .checked_add(ZIP_LFH_FIXED_BYTES as u64)
            .is_none_or(|end| end > total_archive_bytes)
        {
            (false, Some("条目偏移量超出压缩包范围".to_owned()))
        } else {
            (true, None)
        };

        entries.push(RemoteZipEntry {
            path: raw_path,
            compressed_size,
            uncompressed_size,
            compression_method: method,
            crc32,
            local_header_offset,
            encrypted,
            is_directory,
            supported,
            unsupported_reason,
        });
        cursor = next_cursor;
    }

    Ok(entries)
}

#[derive(Debug, Clone, Copy)]
struct ParsedLocalFileHeader {
    flags: u16,
    method: u16,
    name_len: u16,
    extra_len: u16,
}

fn parse_local_file_header(bytes: &[u8]) -> Result<ParsedLocalFileHeader, RemoteZipError> {
    if bytes.len() < ZIP_LFH_FIXED_BYTES {
        return Err(RemoteZipError::InvalidZip("local file header truncated"));
    }
    if read_u32_le(bytes, 0)? != ZIP_LFH_SIGNATURE {
        return Err(RemoteZipError::InvalidZip(
            "invalid local file header signature",
        ));
    }
    Ok(ParsedLocalFileHeader {
        flags: read_u16_le(bytes, 6)?,
        method: read_u16_le(bytes, 8)?,
        name_len: read_u16_le(bytes, 26)?,
        extra_len: read_u16_le(bytes, 28)?,
    })
}

struct CrcBoundedWriter<W: Write> {
    inner: W,
    hasher: crc32fast::Hasher,
    expected_bytes: u64,
    written_bytes: u64,
    overflowed: bool,
}

impl<W: Write> CrcBoundedWriter<W> {
    fn new(inner: W, expected_bytes: u64) -> Self {
        Self {
            inner,
            hasher: crc32fast::Hasher::new(),
            expected_bytes,
            written_bytes: 0,
            overflowed: false,
        }
    }

    fn finish(mut self) -> Result<(W, u64, u32), RemoteZipError> {
        self.inner.flush()?;
        Ok((self.inner, self.written_bytes, self.hasher.finalize()))
    }
}

impl<W: Write> Write for CrcBoundedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let next = self
            .written_bytes
            .checked_add(buf.len() as u64)
            .ok_or_else(|| {
                self.overflowed = true;
                io::Error::new(io::ErrorKind::InvalidData, "uncompressed size overflow")
            })?;
        if next > self.expected_bytes {
            self.overflowed = true;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "uncompressed stream exceeded declared ZIP entry size",
            ));
        }
        self.inner.write_all(buf)?;
        self.hasher.update(buf);
        self.written_bytes = next;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

enum EntryPayloadSink {
    Stored(CrcBoundedWriter<BufWriter<File>>),
    Deflate(DeflateDecoder<CrcBoundedWriter<BufWriter<File>>>),
}

impl EntryPayloadSink {
    fn create(file: File, method: u16, expected_uncompressed: u64) -> Result<Self, RemoteZipError> {
        let writer = CrcBoundedWriter::new(BufWriter::new(file), expected_uncompressed);
        match method {
            ZIP_METHOD_STORED => Ok(Self::Stored(writer)),
            ZIP_METHOD_DEFLATE => Ok(Self::Deflate(DeflateDecoder::new(writer))),
            other => Err(RemoteZipError::UnsupportedCompression(other)),
        }
    }

    fn write_compressed_chunk(&mut self, chunk: &[u8]) -> Result<(), RemoteZipError> {
        let write_result = match self {
            Self::Stored(writer) => writer.write_all(chunk),
            Self::Deflate(decoder) => decoder.write_all(chunk),
        };
        match write_result {
            Ok(()) => Ok(()),
            Err(error) => {
                let (overflowed, expected) = match self {
                    Self::Stored(writer) => (writer.overflowed, writer.expected_bytes),
                    Self::Deflate(decoder) => {
                        let inner = decoder.get_ref();
                        (inner.overflowed, inner.expected_bytes)
                    }
                };
                if overflowed {
                    Err(RemoteZipError::SizeOverflow { expected })
                } else if error.kind() == io::ErrorKind::InvalidInput
                    || error.kind() == io::ErrorKind::InvalidData
                {
                    Err(RemoteZipError::InvalidZip("corrupt compressed ZIP stream"))
                } else {
                    Err(RemoteZipError::Io(error))
                }
            }
        }
    }

    fn finish_and_verify(
        self,
        expected_uncompressed: u64,
        expected_crc32: u32,
    ) -> Result<(), RemoteZipError> {
        let bounded = match self {
            Self::Stored(writer) => writer,
            Self::Deflate(decoder) => {
                let expected = decoder.get_ref().expected_bytes;
                match decoder.finish() {
                    Ok(writer) => writer,
                    Err(error) => {
                        if error.kind() == io::ErrorKind::InvalidData
                            && error
                                .to_string()
                                .contains("exceeded declared ZIP entry size")
                        {
                            return Err(RemoteZipError::SizeOverflow { expected });
                        }
                        return Err(RemoteZipError::InvalidZip(
                            "incomplete or corrupt deflate stream",
                        ));
                    }
                }
            }
        };
        let (buf_writer, actual_written, actual_crc32) = bounded.finish()?;
        let file = buf_writer
            .into_inner()
            .map_err(|error| RemoteZipError::Io(error.into_error()))?;
        file.sync_all()?;
        if actual_written != expected_uncompressed {
            return Err(RemoteZipError::SizeMismatch {
                expected: expected_uncompressed,
                actual: actual_written,
            });
        }
        if actual_crc32 != expected_crc32 {
            return Err(RemoteZipError::CrcMismatch {
                expected: expected_crc32,
                actual: actual_crc32,
            });
        }
        Ok(())
    }
}

fn map_range_http_error(error: HttpDownloadError) -> RemoteZipError {
    match error {
        HttpDownloadError::RangeNotHonored { .. }
        | HttpDownloadError::ResourceValidatorMismatch { .. }
        | HttpDownloadError::ContentRangeMismatch { .. } => RemoteZipError::ResourceChanged,
        HttpDownloadError::Status(412) => RemoteZipError::ResourceChanged,
        other => RemoteZipError::Http(other),
    }
}

impl HttpDownloadClient {
    /// Inspects a Range-capable remote `.zip` using only 1–2 tail Range requests
    /// (EOCD + optional ZIP64 EOCD + Central Directory).
    pub async fn probe_remote_zip(
        &self,
        request: &DownloadRequest,
        probe: &DownloadProbe,
    ) -> Result<RemoteZipPreview, RemoteZipError> {
        let total_archive_bytes = probe
            .total_bytes
            .filter(|&size| probe.supports_ranges && size >= ZIP_EOCD_MIN_BYTES as u64)
            .ok_or(RemoteZipError::RangeUnsupported)?;

        let tail_start = total_archive_bytes.saturating_sub(REMOTE_ZIP_EOCD_WINDOW_BYTES);
        let tail_end = total_archive_bytes - 1;
        let tail = self
            .fetch_validated_range_bytes(
                request,
                &probe.final_url,
                tail_start,
                tail_end,
                total_archive_bytes,
                &probe.validator,
            )
            .await
            .map_err(map_range_http_error)?;
        let mut bytes_fetched = tail.len() as u64;

        let eocd = locate_eocd(&tail)?;
        let _ = eocd.eocd_tail_offset;
        let needs_zip64 = eocd.zip64_eocd_offset.is_some()
            || eocd.entries_16 == u16::MAX
            || eocd.cd_size_32 == u32::MAX
            || eocd.cd_offset_32 == u32::MAX;

        let resolved = if needs_zip64 {
            let zip64_offset = eocd.zip64_eocd_offset.ok_or(RemoteZipError::InvalidZip(
                "ZIP64 marker present without ZIP64 EOCD locator",
            ))?;
            let zip64_end = zip64_offset
                .checked_add(ZIP64_EOCD_RECORD_MIN_BYTES as u64 - 1)
                .filter(|&end| end < total_archive_bytes)
                .ok_or(RemoteZipError::InvalidZip(
                    "ZIP64 EOCD offset exceeds archive bounds",
                ))?;
            let record_bytes = if zip64_offset >= tail_start {
                let rel_start = usize::try_from(zip64_offset - tail_start)
                    .map_err(|_| RemoteZipError::InvalidZip("ZIP64 EOCD slice overflow"))?;
                let rel_end = rel_start + ZIP64_EOCD_RECORD_MIN_BYTES;
                tail.get(rel_start..rel_end)
                    .ok_or(RemoteZipError::InvalidZip(
                        "ZIP64 EOCD record outside tail buffer",
                    ))?
                    .to_vec()
            } else {
                let fetched = self
                    .fetch_validated_range_bytes(
                        request,
                        &probe.final_url,
                        zip64_offset,
                        zip64_end,
                        total_archive_bytes,
                        &probe.validator,
                    )
                    .await
                    .map_err(map_range_http_error)?;
                bytes_fetched = bytes_fetched.saturating_add(fetched.len() as u64);
                fetched
            };
            parse_zip64_eocd_record(&record_bytes)?
        } else {
            ResolvedCentralDirectory {
                entry_count: u64::from(eocd.entries_16),
                cd_size: u64::from(eocd.cd_size_32),
                cd_offset: u64::from(eocd.cd_offset_32),
                zip64: false,
            }
        };

        if resolved.cd_size > REMOTE_ZIP_MAX_CENTRAL_DIRECTORY_BYTES {
            return Err(RemoteZipError::CentralDirectoryTooLarge {
                size: resolved.cd_size,
                max: REMOTE_ZIP_MAX_CENTRAL_DIRECTORY_BYTES,
            });
        }
        if resolved.entry_count > REMOTE_ZIP_MAX_ENTRIES as u64 {
            return Err(RemoteZipError::TooManyEntries {
                count: usize::try_from(resolved.entry_count).unwrap_or(usize::MAX),
                max: REMOTE_ZIP_MAX_ENTRIES,
            });
        }
        let cd_end_exclusive = resolved
            .cd_offset
            .checked_add(resolved.cd_size)
            .filter(|&end| end <= total_archive_bytes)
            .ok_or(RemoteZipError::InvalidZip(
                "central directory exceeds archive length",
            ))?;

        let entries = if resolved.cd_size == 0 {
            Vec::new()
        } else if resolved.cd_offset >= tail_start {
            let rel_start = usize::try_from(resolved.cd_offset - tail_start)
                .map_err(|_| RemoteZipError::InvalidZip("central directory slice overflow"))?;
            let rel_end = usize::try_from(cd_end_exclusive - tail_start)
                .map_err(|_| RemoteZipError::InvalidZip("central directory slice overflow"))?;
            let slice = tail
                .get(rel_start..rel_end)
                .ok_or(RemoteZipError::InvalidZip(
                    "central directory slice out of range",
                ))?;
            parse_central_directory(slice, resolved.entry_count, total_archive_bytes)?
        } else {
            let cd_bytes = self
                .fetch_validated_range_bytes(
                    request,
                    &probe.final_url,
                    resolved.cd_offset,
                    cd_end_exclusive - 1,
                    total_archive_bytes,
                    &probe.validator,
                )
                .await
                .map_err(map_range_http_error)?;
            bytes_fetched = bytes_fetched.saturating_add(cd_bytes.len() as u64);
            parse_central_directory(&cd_bytes, resolved.entry_count, total_archive_bytes)?
        };

        Ok(RemoteZipPreview {
            final_url: probe.final_url.clone(),
            total_archive_bytes,
            validator: probe.validator.clone(),
            entries,
            zip64: resolved.zip64,
            bytes_fetched,
        })
    }

    /// Streams, decompresses, and CRC-32-verifies the selected remote ZIP entries into
    /// `.nxtools-part` temporary files ready for atomic commit. Cleans up all temporary
    /// files on any error, pause, or cancellation.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn extract_remote_zip_entries<F>(
        &self,
        request: &DownloadRequest,
        preview: &RemoteZipPreview,
        selected_paths: &[String],
        task_id: DownloadTaskId,
        control: &DownloadTransferControl,
        mut on_progress: F,
    ) -> Result<RemoteZipExtractionOutcome, RemoteZipError>
    where
        F: FnMut(u64),
    {
        if selected_paths.is_empty() {
            return Err(RemoteZipError::EntryNotFound);
        }
        let mut seen = HashSet::new();
        let mut planned: Vec<(&RemoteZipEntry, PathBuf)> = Vec::with_capacity(selected_paths.len());
        for requested_path in selected_paths {
            if !seen.insert(requested_path.as_str()) {
                continue;
            }
            let relative = sanitize_remote_zip_relative_path(requested_path)?;
            let entry = preview
                .entries
                .iter()
                .find(|candidate| candidate.path == *requested_path)
                .ok_or(RemoteZipError::EntryNotFound)?;
            if entry.is_directory {
                return Err(RemoteZipError::EntryNotFound);
            }
            if entry.encrypted {
                return Err(RemoteZipError::EncryptedEntry);
            }
            if !matches!(
                entry.compression_method,
                ZIP_METHOD_STORED | ZIP_METHOD_DEFLATE
            ) {
                return Err(RemoteZipError::UnsupportedCompression(
                    entry.compression_method,
                ));
            }
            let final_path = request.save_directory.join(relative);
            if tokio::fs::try_exists(&final_path).await? {
                return Err(RemoteZipError::DestinationExists(final_path));
            }
            planned.push((entry, final_path));
        }

        let mut prepared = Vec::with_capacity(planned.len());
        let mut compressed_transferred = 0u64;
        let mut uncompressed_written = 0u64;

        let extraction = async {
            let _active_worker = control.statistics.worker();
            for (index, (entry, final_path)) in planned.into_iter().enumerate() {
                match control.current_directive() {
                    TransferDirective::Running => {}
                    TransferDirective::Pause => return Err(RemoteZipError::Paused),
                    TransferDirective::Cancel => return Err(RemoteZipError::Cancelled),
                }

                let lfh_start = entry.local_header_offset;
                let lfh_end = lfh_start
                    .checked_add(ZIP_LFH_FIXED_BYTES as u64 - 1)
                    .filter(|&end| end < preview.total_archive_bytes)
                    .ok_or(RemoteZipError::InvalidZip(
                        "local file header exceeds archive bounds",
                    ))?;
                let lfh_bytes = self
                    .fetch_validated_range_bytes(
                        request,
                        &preview.final_url,
                        lfh_start,
                        lfh_end,
                        preview.total_archive_bytes,
                        &preview.validator,
                    )
                    .await
                    .map_err(map_range_http_error)?;
                let lfh = parse_local_file_header(&lfh_bytes)?;
                if (lfh.flags & ZIP_FLAG_ENCRYPTED) != 0 || lfh.method == ZIP_METHOD_AES {
                    return Err(RemoteZipError::EncryptedEntry);
                }
                if lfh.method != entry.compression_method {
                    return Err(RemoteZipError::InvalidZip(
                        "local file header compression method mismatch",
                    ));
                }

                let data_start = lfh_start
                    .checked_add(ZIP_LFH_FIXED_BYTES as u64)
                    .and_then(|value| value.checked_add(u64::from(lfh.name_len)))
                    .and_then(|value| value.checked_add(u64::from(lfh.extra_len)))
                    .ok_or(RemoteZipError::InvalidZip("entry data offset overflow"))?;
                let data_end_exclusive = data_start
                    .checked_add(entry.compressed_size)
                    .filter(|&end| end <= preview.total_archive_bytes)
                    .ok_or(RemoteZipError::InvalidZip(
                        "entry compressed payload exceeds archive bounds",
                    ))?;

                if let Some(parent) = final_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let temporary_path =
                    remote_zip_temporary_path(&final_path, task_id, index)?;
                let file = OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(&temporary_path)?;
                prepared.push(PreparedRemoteZipFile {
                    entry_path: entry.path.clone(),
                    temporary_path: temporary_path.clone(),
                    final_path,
                    uncompressed_bytes: entry.uncompressed_size,
                });

                let mut sink = EntryPayloadSink::create(
                    file,
                    entry.compression_method,
                    entry.uncompressed_size,
                )?;

                if entry.compressed_size > 0 {
                    let mut response = self
                        .send_validated_range_stream(
                            request,
                            &preview.final_url,
                            data_start,
                            data_end_exclusive - 1,
                            preview.total_archive_bytes,
                            &preview.validator,
                        )
                        .await
                        .map_err(map_range_http_error)?;

                    let mut directives = control.subscribe();
                    let mut entry_compressed_received = 0u64;
                    loop {
                        match *directives.borrow() {
                            TransferDirective::Running => {}
                            TransferDirective::Pause => return Err(RemoteZipError::Paused),
                            TransferDirective::Cancel => return Err(RemoteZipError::Cancelled),
                        }
                        let next_chunk = tokio::select! {
                            biased;
                            changed = directives.changed() => {
                                if changed.is_ok() {
                                    continue;
                                }
                                response.chunk().await.map_err(|error| map_range_http_error(self.client_error_pub(error)))?
                            }
                            _ = tokio::time::sleep(self.stall_timeout_duration()) => {
                                return Err(RemoteZipError::Http(HttpDownloadError::Stalled {
                                    timeout_ms: u64::try_from(self.stall_timeout_duration().as_millis()).unwrap_or(u64::MAX),
                                }));
                            }
                            chunk = response.chunk() => {
                                chunk.map_err(|error| map_range_http_error(self.client_error_pub(error)))?
                            }
                        };
                        let Some(chunk) = next_chunk else {
                            break;
                        };
                        let chunk_len = chunk.len() as u64;
                        entry_compressed_received = entry_compressed_received
                            .checked_add(chunk_len)
                            .ok_or(RemoteZipError::InvalidZip("compressed length overflow"))?;
                        if entry_compressed_received > entry.compressed_size {
                            return Err(RemoteZipError::InvalidZip(
                                "remote server returned more compressed bytes than requested",
                            ));
                        }
                        control.acquire_bandwidth_pub(chunk_len).await;
                        sink = tokio::task::spawn_blocking(move || {
                            sink.write_compressed_chunk(&chunk).map(|()| sink)
                        })
                        .await
                        .map_err(|error| RemoteZipError::Io(io::Error::other(error)))??;
                        compressed_transferred = compressed_transferred.saturating_add(chunk_len);
                        on_progress(compressed_transferred);
                    }

                    if entry_compressed_received != entry.compressed_size {
                        return Err(RemoteZipError::InvalidZip(
                            "remote compressed stream ended prematurely",
                        ));
                    }
                }

                let (expected_bytes, expected_crc32) = (entry.uncompressed_size, entry.crc32);
                tokio::task::spawn_blocking(move || {
                    sink.finish_and_verify(expected_bytes, expected_crc32)
                })
                .await
                .map_err(|error| RemoteZipError::Io(io::Error::other(error)))??;
                uncompressed_written = uncompressed_written.saturating_add(entry.uncompressed_size);
                on_progress(compressed_transferred);
            }
            // The last entry's flush and sync can take long enough for a cancellation to arrive.
            if control.current_directive() == TransferDirective::Cancel {
                return Err(RemoteZipError::Cancelled);
            }
            Ok(())
        }
        .await;

        if let Err(error) = extraction {
            let _ = tokio::task::spawn_blocking(move || {
                cleanup_prepared_remote_zip_files(&prepared);
            })
            .await;
            return Err(error);
        }

        Ok(RemoteZipExtractionOutcome {
            files: prepared,
            compressed_bytes_transferred: compressed_transferred,
            uncompressed_bytes_written: uncompressed_written,
        })
    }
}

pub(crate) fn commit_prepared_remote_zip_files(
    files: &[PreparedRemoteZipFile],
) -> Result<(), RemoteZipError> {
    let mut committed: Vec<&Path> = Vec::with_capacity(files.len());
    for file in files {
        if let Err(error) = move_final_no_replace(&file.temporary_path, &file.final_path) {
            for published in committed {
                let _ = std::fs::remove_file(published);
            }
            cleanup_prepared_remote_zip_files(files);
            return Err(match error {
                HttpDownloadError::DestinationExists(path) => {
                    RemoteZipError::DestinationExists(path)
                }
                HttpDownloadError::Io(io_error) => RemoteZipError::Io(io_error),
                other => RemoteZipError::Http(other),
            });
        }
        committed.push(file.final_path.as_path());
    }
    Ok(())
}

fn cleanup_prepared_remote_zip_files(files: &[PreparedRemoteZipFile]) {
    for file in files {
        let _ = std::fs::remove_file(&file.temporary_path);
    }
}

fn remote_zip_temporary_path(
    final_path: &Path,
    task_id: DownloadTaskId,
    index: usize,
) -> Result<PathBuf, RemoteZipError> {
    let parent = final_path.parent().ok_or(RemoteZipError::UnsafeEntryPath)?;
    Ok(parent.join(format!(
        ".nxtools-rz-{}-{index}.nxtools-part",
        task_id.as_uuid()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_remote_zip_relative_path_allows_nested_and_rejects_zip_slip() {
        assert_eq!(
            sanitize_remote_zip_relative_path("docs/readme.txt").expect("valid relative path"),
            PathBuf::from("docs").join("readme.txt")
        );
        assert_eq!(
            sanitize_remote_zip_relative_path("a\\b\\中文文件.pdf")
                .expect("valid unicode relative path"),
            PathBuf::from("a").join("b").join("中文文件.pdf")
        );

        for unsafe_path in [
            "",
            "/etc/passwd",
            "\\windows\\system32\\cmd.exe",
            "../evil.txt",
            "docs/../../evil.txt",
            "C:/evil.txt",
            "C:evil.txt",
            "docs/file.txt:stream",
            "docs/CON.txt",
            "docs/./a.txt",
            "docs/",
            "docs/trailing ",
        ] {
            assert!(
                sanitize_remote_zip_relative_path(unsafe_path).is_err(),
                "path `{unsafe_path}` must be rejected"
            );
        }
    }

    #[test]
    fn crc_bounded_writer_aborts_zip_bomb_overflow_before_writing_excess() {
        let mut sink = Vec::new();
        {
            let mut writer = CrcBoundedWriter::new(&mut sink, 8);
            writer.write_all(b"12345").expect("write within crc budget");
            let err = writer
                .write_all(b"67890")
                .expect_err("overflow past crc budget must fail");
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert!(writer.overflowed);
            assert_eq!(writer.written_bytes, 5);
        }
        assert_eq!(sink, b"12345");
    }
}
