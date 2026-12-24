//! Bounded source revision fingerprinting shared across all archive readers and editors.
//!
//! Small sources (`<= FULL_DIGEST_LIMIT`) hash every byte with plain SHA-256 to preserve
//! exact byte-level contract fixtures. Large sources (`> FULL_DIGEST_LIMIT`, e.g. multi-GB
//! archives) hash a domain-separated fingerprint covering the file length, 1 MiB head,
//! three 64 KiB interior windows (25%/50%/75%), and 1 MiB tail (covering ZIP EOCD/CD and
//! 7z End Header) in O(1) I/O (~2.2 MiB) instead of scanning gigabytes on open.
use crate::{ArchiveError, OperationControl, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    time::SystemTime,
};

pub(crate) const FULL_DIGEST_LIMIT: u64 = 4 * 1024 * 1024;
const EDGE_SAMPLE_BYTES: u64 = 1024 * 1024;
const INTERIOR_SAMPLE_BYTES: u64 = 64 * 1024;
const SAMPLED_DOMAIN_TAG: &[u8] = b"nxtools-source-sample-v1\0";

fn hash_window(
    file: &mut File,
    offset: u64,
    mut remaining: u64,
    digest: &mut Sha256,
    buffer: &mut [u8],
    bytes_read: &mut u64,
    control: &OperationControl,
) -> Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    while remaining > 0 {
        control.checkpoint()?;
        let want = remaining.min(buffer.len() as u64) as usize;
        let count = file.read(&mut buffer[..want])?;
        if count == 0 {
            return Err(ArchiveError::SourceChanged);
        }
        digest.update(&buffer[..count]);
        *bytes_read += count as u64;
        remaining -= count as u64;
    }
    Ok(())
}

pub(crate) fn compute_file_digest(
    file: &mut File,
    control: &OperationControl,
) -> Result<([u8; 32], u64, SystemTime)> {
    let mut observation = control.observe_revision();
    let before = file.metadata()?;
    if !before.is_file() {
        return Err(ArchiveError::UnsupportedFormat);
    }
    let len = before.len();
    let modified = before.modified()?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    if len <= FULL_DIGEST_LIMIT {
        file.rewind()?;
        loop {
            control.checkpoint()?;
            let count = file.read(&mut buffer)?;
            observation.bytes += count as u64;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
    } else {
        digest.update(SAMPLED_DOMAIN_TAG);
        digest.update(len.to_le_bytes());
        // Head 1 MiB
        hash_window(
            file,
            0,
            EDGE_SAMPLE_BYTES,
            &mut digest,
            &mut buffer,
            &mut observation.bytes,
            control,
        )?;
        // Three 64 KiB interior samples at 25%, 50%, 75%
        for quarter in [1u64, 2, 3] {
            let start = (len / 4)
                .saturating_mul(quarter)
                .min(len.saturating_sub(INTERIOR_SAMPLE_BYTES));
            hash_window(
                file,
                start,
                INTERIOR_SAMPLE_BYTES,
                &mut digest,
                &mut buffer,
                &mut observation.bytes,
                control,
            )?;
        }
        // Tail 1 MiB
        hash_window(
            file,
            len - EDGE_SAMPLE_BYTES,
            EDGE_SAMPLE_BYTES,
            &mut digest,
            &mut buffer,
            &mut observation.bytes,
            control,
        )?;
    }
    let after = file.metadata()?;
    if len != after.len() || modified != after.modified()? {
        return Err(ArchiveError::SourceChanged);
    }
    file.seek(SeekFrom::Start(0))?;
    Ok((digest.finalize().into(), len, modified))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn small_files_keep_exact_full_sha256() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("small.bin");
        let payload = vec![0x5a; 128 * 1024];
        std::fs::write(&path, &payload).expect("write");

        let control = OperationControl::default();
        let mut file = File::open(&path).expect("open");
        let (digest, len, _) = compute_file_digest(&mut file, &control).expect("digest");
        assert_eq!(len, payload.len() as u64);
        assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(&payload)));
        assert_eq!(control.work_observation().revision_bytes, len);
    }

    #[test]
    fn large_files_use_bounded_sample_and_detect_head_middle_tail_mutations() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("large.bin");
        let total = 12 * 1024 * 1024u64;
        {
            let mut file = File::create(&path).expect("create");
            file.set_len(total).expect("set_len");
            file.seek(SeekFrom::Start(0)).expect("seek");
            file.write_all(b"HEAD").expect("head");
            file.seek(SeekFrom::Start(total - 4)).expect("seek tail");
            file.write_all(b"TAIL").expect("tail");
        }

        let control = OperationControl::default();
        let mut file = File::open(&path).expect("open");
        let (baseline, len, _) = compute_file_digest(&mut file, &control).expect("baseline");
        assert_eq!(len, total);
        let expected_sample_bytes = EDGE_SAMPLE_BYTES * 2 + INTERIOR_SAMPLE_BYTES * 3;
        assert_eq!(
            control.work_observation().revision_bytes,
            expected_sample_bytes,
            "large source fingerprint must stay O(1) instead of reading the whole archive"
        );

        // Mutate tail byte -> digest must change
        {
            let mut rw = File::options().write(true).open(&path).expect("rw");
            rw.seek(SeekFrom::Start(total - 1)).expect("seek");
            rw.write_all(&[0xff]).expect("write");
        }
        let mut file = File::open(&path).expect("reopen");
        let (tail_changed, _, _) =
            compute_file_digest(&mut file, &OperationControl::default()).expect("tail changed");
        assert_ne!(baseline, tail_changed);

        // Mutate 50% interior byte -> digest must change
        {
            let mut rw = File::options().write(true).open(&path).expect("rw");
            rw.seek(SeekFrom::Start(total / 2)).expect("seek");
            rw.write_all(&[0xab]).expect("write");
        }
        let mut file = File::open(&path).expect("reopen");
        let (mid_changed, _, _) =
            compute_file_digest(&mut file, &OperationControl::default()).expect("mid changed");
        assert_ne!(tail_changed, mid_changed);
    }
}
