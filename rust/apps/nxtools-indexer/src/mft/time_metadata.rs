//! True NTFS last-write and file-size metadata. Journal event time is deliberately never an input.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct FileMetadata {
    pub(crate) modified_at_unix_ms: Option<i64>,
    pub(crate) size_bytes: Option<u64>,
}

#[cfg(any(windows, test))]
pub(super) fn filetime_to_unix_ms(ticks: i64) -> Option<i64> {
    const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
    // Zero/negative NTFS times and dates before the Unix epoch are unknown to this view.
    let elapsed = ticks.checked_sub(UNIX_EPOCH_TICKS)?;
    (elapsed > 0)
        .then_some(elapsed / 10_000)
        .filter(|ms| *ms > 0)
}

#[cfg(all(test, windows))]
thread_local! {
    static ATTRIBUTE_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(all(test, windows))]
pub(super) fn attribute_read_count() -> u64 {
    ATTRIBUTE_READS.with(std::cell::Cell::get)
}

#[cfg(windows)]
pub(crate) use native::read_metadata_by_id;

#[cfg(windows)]
#[allow(unsafe_code)]
mod native {
    use std::{ffi::c_void, mem::size_of, ptr::null};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileBasicInfo, FileIdType,
        FileStandardInfo, GetFileInformationByHandleEx, OpenFileById,
    };

    use super::FileMetadata;

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn read_last_write_by_id(volume: HANDLE, reference: u64) -> Option<i64> {
        read_metadata_by_id(volume, reference).modified_at_unix_ms
    }

    pub(crate) fn read_metadata_by_id(volume: HANDLE, reference: u64) -> FileMetadata {
        #[cfg(test)]
        super::ATTRIBUTE_READS.with(|count| count.set(count.get() + 1));
        let descriptor = FILE_ID_DESCRIPTOR {
            dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
            Type: FileIdType,
            // Retain sequence bits: a reused MFT slot must not supply another file's metadata.
            Anonymous: FILE_ID_DESCRIPTOR_0 {
                FileId: reference as i64,
            },
        };
        // SAFETY: descriptor is initialized, volume remains owned by the caller. Attribute-only
        // access and sharing do not open file contents. Do not follow a reparse target.
        let file = unsafe {
            OpenFileById(
                volume,
                &descriptor,
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            )
        };
        if file == INVALID_HANDLE_VALUE {
            return FileMetadata::default();
        }
        let mut basic = FILE_BASIC_INFO::default();
        let mut standard = FILE_STANDARD_INFO::default();
        // SAFETY: both output pointers refer to live aligned structures; close exactly this handle.
        let (basic_ok, standard_ok) = unsafe {
            let basic_ok = GetFileInformationByHandleEx(
                file,
                FileBasicInfo,
                (&raw mut basic).cast::<c_void>(),
                size_of::<FILE_BASIC_INFO>() as u32,
            ) != 0;
            let standard_ok = GetFileInformationByHandleEx(
                file,
                FileStandardInfo,
                (&raw mut standard).cast::<c_void>(),
                size_of::<FILE_STANDARD_INFO>() as u32,
            ) != 0;
            let _ = CloseHandle(file);
            (basic_ok, standard_ok)
        };
        FileMetadata {
            modified_at_unix_ms: basic_ok
                .then(|| super::filetime_to_unix_ms(basic.LastWriteTime))
                .flatten(),
            size_bytes: (standard_ok && !standard.Directory && standard.EndOfFile >= 0)
                .then_some(standard.EndOfFile as u64),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn w4_filetime_conversion_preserves_true_last_write_and_rejects_unknown() {
        const EPOCH: i64 = 116_444_736_000_000_000;
        assert_eq!(filetime_to_unix_ms(EPOCH + 12_345 * 10_000), Some(12_345));
        assert_eq!(filetime_to_unix_ms(EPOCH + 1), None);
        assert_eq!(filetime_to_unix_ms(EPOCH), None);
        assert_eq!(filetime_to_unix_ms(0), None);
        assert_eq!(filetime_to_unix_ms(i64::MIN), None);
        // A deliberately restored older last-write stays older (no monotonic max with event time).
        assert!(filetime_to_unix_ms(EPOCH + 100_000) < filetime_to_unix_ms(EPOCH + 200_000));
    }
}
