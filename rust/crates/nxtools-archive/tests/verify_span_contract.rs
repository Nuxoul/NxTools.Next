use nxtools_archive::{
    ArchiveCorruptSpan, ArchiveEngine, ArchiveError, ArchiveFormat, ArchiveVerifyResult,
    OperationControl, ResourceLimits,
};
use std::{
    io::{Cursor, Write},
    path::PathBuf,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn u16_le(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_le(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
}

struct ZipLayoutEntry {
    header_offset: u64,
    end_exclusive: u64,
    data_offset: u64,
    compressed_size: u64,
}

struct ZipLayout {
    entries: Vec<ZipLayoutEntry>,
    central_offset: u64,
    central_end: u64,
    eocd_offset: u64,
}

fn parse_zip_layout(bytes: &[u8]) -> ZipLayout {
    let eocd_offset = bytes
        .windows(4)
        .rposition(|window| window == b"PK\x05\x06")
        .expect("EOCD present");
    let count = u16_le(bytes, eocd_offset + 10) as usize;
    let central_size = u64::from(u32_le(bytes, eocd_offset + 12));
    let central_offset = u64::from(u32_le(bytes, eocd_offset + 16));
    let central_end = central_offset + central_size;

    let mut entries = Vec::with_capacity(count);
    let mut cursor = central_offset as usize;
    for _ in 0..count {
        assert_eq!(&bytes[cursor..cursor + 4], b"PK\x01\x02");
        let flags = u16_le(bytes, cursor + 8);
        let packed = u64::from(u32_le(bytes, cursor + 20));
        let name_len = usize::from(u16_le(bytes, cursor + 28));
        let extra_len = usize::from(u16_le(bytes, cursor + 30));
        let comment_len = usize::from(u16_le(bytes, cursor + 32));
        let header_offset = u64::from(u32_le(bytes, cursor + 42));

        let local = header_offset as usize;
        assert_eq!(&bytes[local..local + 4], b"PK\x03\x04");
        let local_name_len = usize::from(u16_le(bytes, local + 26));
        let local_extra_len = usize::from(u16_le(bytes, local + 28));
        let data_offset = header_offset + 30 + local_name_len as u64 + local_extra_len as u64;
        let payload_end = data_offset + packed;
        let end_exclusive = if flags & 8 != 0 {
            let dd = payload_end as usize;
            if bytes.get(dd..dd + 4) == Some(b"PK\x07\x08".as_slice()) {
                payload_end + 16
            } else {
                payload_end + 12
            }
        } else {
            payload_end
        };

        entries.push(ZipLayoutEntry {
            header_offset,
            end_exclusive,
            data_offset,
            compressed_size: packed,
        });
        cursor += 46 + name_len + extra_len + comment_len;
    }
    assert_eq!(cursor as u64, central_end);

    ZipLayout {
        entries,
        central_offset,
        central_end,
        eocd_offset: eocd_offset as u64,
    }
}

fn build_multi_entry_zip(streamed: bool) -> Vec<u8> {
    let entries: [(&str, zip::CompressionMethod, Vec<u8>); 3] = [
        (
            "first.bin",
            zip::CompressionMethod::Deflated,
            (0u8..=255).cycle().take(4096).collect(),
        ),
        (
            "second.bin",
            zip::CompressionMethod::Stored,
            b"second-entry-payload-with-distinct-bytes-0123456789abcdef".repeat(64),
        ),
        (
            "third.bin",
            zip::CompressionMethod::Deflated,
            (0u8..=250).rev().cycle().take(3072).collect(),
        ),
    ];

    if streamed {
        let mut raw = Vec::new();
        {
            let mut writer = zip::ZipWriter::new_stream(Cursor::new(&mut raw));
            for (name, method, payload) in &entries {
                writer
                    .start_file(
                        *name,
                        zip::write::SimpleFileOptions::default().compression_method(*method),
                    )
                    .expect("start streamed file");
                writer.write_all(payload).expect("write streamed payload");
            }
            writer.finish().expect("finish streamed zip");
        }
        raw
    } else {
        let mut buffer = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            for (name, method, payload) in &entries {
                writer
                    .start_file(
                        *name,
                        zip::write::SimpleFileOptions::default().compression_method(*method),
                    )
                    .expect("start file");
                writer.write_all(payload).expect("write payload");
            }
            writer.finish().expect("finish zip");
        }
        buffer.into_inner()
    }
}

#[test]
fn clean_zip_verifies_files_and_bytes_and_handles_empty_zip() {
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();

    for name in ["stored.zip", "deflated.zip"] {
        let result = engine
            .verify_archive(&fixture(name), &control)
            .expect("verify clean fixture");
        match result {
            ArchiveVerifyResult::Verified(outcome) => {
                assert_eq!(outcome.files_verified(), 3);
                assert_eq!(outcome.bytes_verified(), 275);
            }
            other => panic!("expected Verified for {name}, got {other:?}"),
        }
    }

    let empty = engine
        .verify_archive(&fixture("empty.zip"), &control)
        .expect("verify empty fixture");
    match empty {
        ArchiveVerifyResult::Verified(outcome) => {
            assert_eq!(outcome.files_verified(), 0);
            assert_eq!(outcome.bytes_verified(), 0);
        }
        other => panic!("expected Verified for empty.zip, got {other:?}"),
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let streamed_path = dir.path().join("streamed.zip");
    std::fs::write(&streamed_path, build_multi_entry_zip(true)).expect("write streamed zip");
    let streamed = engine
        .verify_archive(&streamed_path, &control)
        .expect("verify streamed zip");
    match streamed {
        ArchiveVerifyResult::Verified(outcome) => {
            assert_eq!(outcome.files_verified(), 3);
            assert_eq!(outcome.bytes_verified(), 4096 + 57 * 64 + 3072);
        }
        other => panic!("expected Verified for streamed.zip, got {other:?}"),
    }
}

#[test]
fn corrupt_entry_payload_or_crc_pinpoints_exact_entry_span() {
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();
    let dir = tempfile::tempdir().expect("tempdir");

    for streamed in [false, true] {
        let original = build_multi_entry_zip(streamed);
        let layout = parse_zip_layout(&original);
        assert_eq!(layout.entries.len(), 3);

        for ordinal in 0..3 {
            let mut mutated = original.clone();
            let entry = &layout.entries[ordinal];
            let corrupt_at = (entry.data_offset + entry.compressed_size / 2) as usize;
            mutated[corrupt_at] ^= 0x5a;

            let path = dir.path().join(format!("payload-{streamed}-{ordinal}.zip"));
            std::fs::write(&path, &mutated).expect("write mutated zip");

            let result = engine
                .verify_archive(&path, &control)
                .expect("verify corrupt payload");
            assert_eq!(
                result,
                ArchiveVerifyResult::Corrupt {
                    span: Some(ArchiveCorruptSpan {
                        format: ArchiveFormat::Zip,
                        start_byte: entry.header_offset,
                        end_byte_inclusive: entry.end_exclusive - 1,
                        entry_ordinal: Some(ordinal as u64),
                    }),
                    error: ArchiveError::CorruptArchive,
                },
                "streamed={streamed} ordinal={ordinal}"
            );
        }
    }

    for (name, expected_ordinal) in [("bad-crc.zip", 3u64), ("truncated-deflate.zip", 0u64)] {
        let len = std::fs::metadata(fixture(name)).expect("len").len();
        let result = engine
            .verify_archive(&fixture(name), &control)
            .expect("verify bad fixture");
        match result {
            ArchiveVerifyResult::Corrupt {
                span: Some(span),
                error: ArchiveError::CorruptArchive,
            } => {
                assert_eq!(span.format, ArchiveFormat::Zip);
                assert_eq!(span.entry_ordinal, Some(expected_ordinal));
                assert!(span.start_byte <= span.end_byte_inclusive);
                assert!(span.end_byte_inclusive < len);
            }
            other => panic!("expected Corrupt with span for {name}, got {other:?}"),
        }
    }
}

#[test]
fn corrupt_local_header_descriptor_and_overlapping_extents_pinpoint_entry_span() {
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();
    let dir = tempfile::tempdir().expect("tempdir");

    // 1. Existing local-mismatch fixture.
    let mismatch_len = std::fs::metadata(fixture("local-mismatch.zip"))
        .expect("len")
        .len();
    match engine
        .verify_archive(&fixture("local-mismatch.zip"), &control)
        .expect("verify local-mismatch.zip")
    {
        ArchiveVerifyResult::Corrupt {
            span: Some(span),
            error: ArchiveError::CorruptArchive,
        } => {
            assert_eq!(span.format, ArchiveFormat::Zip);
            assert_eq!(span.entry_ordinal, Some(0));
            assert_eq!(span.start_byte, 0);
            assert!(span.end_byte_inclusive < mismatch_len);
        }
        other => panic!("expected Corrupt for local-mismatch.zip, got {other:?}"),
    }

    // 2. Corrupt local header signature on entry 1 (leaves entry 0 intact at offset 0).
    let original = build_multi_entry_zip(false);
    let layout = parse_zip_layout(&original);
    let mut bad_local = original.clone();
    bad_local[layout.entries[1].header_offset as usize + 2] ^= 0xff;
    let bad_local_path = dir.path().join("bad-local-entry1.zip");
    std::fs::write(&bad_local_path, &bad_local).expect("write bad local");
    assert_eq!(
        engine
            .verify_archive(&bad_local_path, &control)
            .expect("verify bad local"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: layout.entries[1].header_offset,
                end_byte_inclusive: layout.entries[1].end_exclusive - 1,
                entry_ordinal: Some(1),
            }),
            error: ArchiveError::CorruptArchive,
        }
    );

    // 3. Corrupt data descriptor on streamed entry 0.
    let streamed = build_multi_entry_zip(true);
    let streamed_layout = parse_zip_layout(&streamed);
    let mut bad_dd = streamed.clone();
    let dd_byte = (streamed_layout.entries[0].end_exclusive - 2) as usize;
    bad_dd[dd_byte] ^= 0x01;
    let bad_dd_path = dir.path().join("bad-dd-entry0.zip");
    std::fs::write(&bad_dd_path, &bad_dd).expect("write bad descriptor");
    assert_eq!(
        engine
            .verify_archive(&bad_dd_path, &control)
            .expect("verify bad descriptor"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: streamed_layout.entries[0].header_offset,
                end_byte_inclusive: streamed_layout.entries[0].end_exclusive - 1,
                entry_ordinal: Some(0),
            }),
            error: ArchiveError::CorruptArchive,
        }
    );

    // 4. Overlapping extents in ValidatedZip::new_from_directory: rewrite CD record 1 to point
    //    to entry 0's local header offset 0 with matching name/metadata.
    let mut overlap = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut overlap));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("aaaa.bin", opts).expect("start 0");
        writer.write_all(b"overlap-test-bytes").expect("write 0");
        writer.start_file("bbbb.bin", opts).expect("start 1");
        writer.write_all(b"overlap-test-bytes").expect("write 1");
        writer.finish().expect("finish overlap");
    }
    let overlap_layout = parse_zip_layout(&overlap);
    let rec0_offset = overlap_layout.central_offset as usize;
    let rec0_len = 46
        + usize::from(u16_le(&overlap, rec0_offset + 28))
        + usize::from(u16_le(&overlap, rec0_offset + 30))
        + usize::from(u16_le(&overlap, rec0_offset + 32));
    let rec1_offset = rec0_offset + rec0_len;
    let rec0_time = [
        overlap[rec0_offset + 12],
        overlap[rec0_offset + 13],
        overlap[rec0_offset + 14],
        overlap[rec0_offset + 15],
    ];
    overlap[rec1_offset + 12..rec1_offset + 16].copy_from_slice(&rec0_time);
    overlap[rec1_offset + 42..rec1_offset + 46].copy_from_slice(&0u32.to_le_bytes());
    overlap[rec1_offset + 46..rec1_offset + 54].copy_from_slice(b"aaaa.bin");
    let overlap_path = dir.path().join("overlap.zip");
    std::fs::write(&overlap_path, &overlap).expect("write overlap");
    assert_eq!(
        engine
            .verify_archive(&overlap_path, &control)
            .expect("verify overlapping extents"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: 0,
                end_byte_inclusive: overlap_layout.entries[0].end_exclusive - 1,
                entry_ordinal: Some(1),
            }),
            error: ArchiveError::CorruptArchive,
        }
    );
}

#[test]
fn corrupt_offset_zero_zip_magic_with_intact_eocd_pinpoints_entry_zero_span() {
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();
    let dir = tempfile::tempdir().expect("tempdir");

    // 1. Multi-entry ZIP with offset 0..4 overwritten with zeros.
    let original = build_multi_entry_zip(false);
    let layout = parse_zip_layout(&original);
    let mut zero_magic = original.clone();
    zero_magic[..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    let zero_path = dir.path().join("corrupt-offset0.zip");
    std::fs::write(&zero_path, &zero_magic).expect("write zero magic zip");
    assert_eq!(
        engine
            .verify_archive(&zero_path, &control)
            .expect("verify ZIP with corrupted offset 0..4"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: 0,
                end_byte_inclusive: layout.entries[0].end_exclusive - 1,
                entry_ordinal: Some(0),
            }),
            error: ArchiveError::CorruptArchive,
        }
    );

    // 2. ZIP with EOCD comment and offset 0..4 overwritten.
    let mut with_comment = std::fs::read(fixture("stored.zip")).expect("read stored.zip");
    let comment_layout = parse_zip_layout(&with_comment);
    with_comment[..4].copy_from_slice(b"BAD!");
    let comment_path = dir.path().join("corrupt-offset0-comment.zip");
    std::fs::write(&comment_path, &with_comment).expect("write commented zip");
    assert_eq!(
        engine
            .verify_archive(&comment_path, &control)
            .expect("verify commented ZIP with corrupted offset 0..4"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: 0,
                end_byte_inclusive: comment_layout.entries[0].end_exclusive - 1,
                entry_ordinal: Some(0),
            }),
            error: ArchiveError::CorruptArchive,
        }
    );
}

#[test]
fn corrupt_central_directory_pinpoints_central_directory_span() {
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();
    let dir = tempfile::tempdir().expect("tempdir");

    let mut bytes = build_multi_entry_zip(false);
    let layout = parse_zip_layout(&bytes);
    // Corrupt second Central Directory record signature while leaving EOCD intact.
    let rec0_len = 46
        + usize::from(u16_le(&bytes, layout.central_offset as usize + 28))
        + usize::from(u16_le(&bytes, layout.central_offset as usize + 30))
        + usize::from(u16_le(&bytes, layout.central_offset as usize + 32));
    bytes[layout.central_offset as usize + rec0_len + 3] ^= 0xff;

    let path = dir.path().join("bad-cd.zip");
    std::fs::write(&path, &bytes).expect("write bad cd");
    assert_eq!(
        engine
            .verify_archive(&path, &control)
            .expect("verify bad central directory"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: layout.central_offset,
                end_byte_inclusive: layout.central_end - 1,
                entry_ordinal: None,
            }),
            error: ArchiveError::CorruptArchive,
        }
    );
}

#[test]
fn corrupt_eocd_pinpoints_tail_eocd_span() {
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();
    let dir = tempfile::tempdir().expect("tempdir");

    // 1. Small ZIP (L < 65536 + 22): span covers [0, L - 1].
    let mut small = build_multi_entry_zip(false);
    let small_layout = parse_zip_layout(&small);
    small[small_layout.eocd_offset as usize + 2] ^= 0xff;
    let small_len = small.len() as u64;
    let small_path = dir.path().join("bad-eocd-small.zip");
    std::fs::write(&small_path, &small).expect("write small bad eocd");
    assert_eq!(
        engine
            .verify_archive(&small_path, &control)
            .expect("verify small bad eocd"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: 0,
                end_byte_inclusive: small_len - 1,
                entry_ordinal: None,
            }),
            error: ArchiveError::CorruptArchive,
        }
    );

    // 2. Large ZIP (L > 65536 + 22): span covers [L - (65536 + 22), L - 1].
    let mut large = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut large));
        writer
            .start_file(
                "incompressible.bin",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .expect("start large");
        writer.write_all(&vec![0xAB; 80 * 1024]).expect("write 80K");
        writer.finish().expect("finish large");
    }
    let large_layout = parse_zip_layout(&large);
    large[large_layout.eocd_offset as usize + 1] ^= 0xff;
    let large_len = large.len() as u64;
    assert!(large_len > 65_536 + 22);
    let large_path = dir.path().join("bad-eocd-large.zip");
    std::fs::write(&large_path, &large).expect("write large bad eocd");
    assert_eq!(
        engine
            .verify_archive(&large_path, &control)
            .expect("verify large bad eocd"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: large_len - (65_536 + 22),
                end_byte_inclusive: large_len - 1,
                entry_ordinal: None,
            }),
            error: ArchiveError::CorruptArchive,
        }
    );

    // 3. Truncated ZIP header starting with PK\x03\x04.
    let truncated_path = dir.path().join("truncated.zip");
    std::fs::write(&truncated_path, b"PK\x03\x04truncated").expect("write truncated");
    assert_eq!(
        engine
            .verify_archive(&truncated_path, &control)
            .expect("verify truncated"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: 0,
                end_byte_inclusive: 12,
                entry_ordinal: None,
            }),
            error: ArchiveError::CorruptArchive,
        }
    );
}

#[test]
fn encrypted_zip_entries_skip_decoding_and_still_validate_headers() {
    let default_engine = ArchiveEngine::default();
    let low_work_engine = ArchiveEngine::with_limits(ResourceLimits {
        max_working_bytes: 512 * 1024,
        ..Default::default()
    });
    let control = OperationControl::default();

    // 1. All-encrypted fixtures skip payload decoding cleanly (no PasswordRequired / ResourceLimit).
    for name in [
        "independent-zipcrypto.zip",
        "independent-zipcrypto-dd.zip",
        "independent-ae1-256.zip",
        "independent-ae2-256.zip",
    ] {
        for engine in [&default_engine, &low_work_engine] {
            assert_eq!(
                engine
                    .verify_archive(&fixture(name), &control)
                    .expect("encrypted ZIP skips decoding"),
                ArchiveVerifyResult::SkippedEncrypted,
                "fixture {name}"
            );
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");

    // 2. Mixed encrypted + unencrypted valid -> SkippedEncrypted.
    let mut mixed = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut mixed));
        writer
            .start_file(
                "secret.txt",
                zip::write::SimpleFileOptions::default()
                    .with_aes_encryption(zip::AesMode::Aes256, "synthetic-secret"),
            )
            .expect("start encrypted");
        writer
            .write_all(b"classified-payload")
            .expect("write encrypted");
        writer
            .start_file(
                "plain.txt",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .expect("start plain");
        writer
            .write_all(b"public-payload-verified-crc")
            .expect("write plain");
        writer.finish().expect("finish mixed");
    }
    let mixed_path = dir.path().join("mixed-valid.zip");
    std::fs::write(&mixed_path, &mixed).expect("write mixed valid");
    assert_eq!(
        low_work_engine
            .verify_archive(&mixed_path, &control)
            .expect("verify mixed valid"),
        ArchiveVerifyResult::SkippedEncrypted
    );

    // 3. Mixed encrypted + unencrypted corrupt -> Corrupt on unencrypted entry (ordinal 1).
    let mixed_layout = parse_zip_layout(&mixed);
    let mut mixed_bad_plain = mixed.clone();
    let plain_entry = &mixed_layout.entries[1];
    mixed_bad_plain[(plain_entry.data_offset + plain_entry.compressed_size / 2) as usize] ^= 0x33;
    let mixed_bad_path = dir.path().join("mixed-bad-plain.zip");
    std::fs::write(&mixed_bad_path, &mixed_bad_plain).expect("write mixed bad");
    assert_eq!(
        default_engine
            .verify_archive(&mixed_bad_path, &control)
            .expect("verify mixed bad plain"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: plain_entry.header_offset,
                end_byte_inclusive: plain_entry.end_exclusive - 1,
                entry_ordinal: Some(1),
            }),
            error: ArchiveError::CorruptArchive,
        }
    );

    // 4. Encrypted entry with corrupted local header / descriptor still fails structurally.
    let mut enc_bad_dd = std::fs::read(fixture("independent-zipcrypto-dd.zip")).expect("read dd");
    let enc_layout = parse_zip_layout(&enc_bad_dd);
    enc_bad_dd[(enc_layout.entries[0].end_exclusive - 1) as usize] ^= 0xff;
    let enc_bad_dd_path = dir.path().join("enc-bad-dd.zip");
    std::fs::write(&enc_bad_dd_path, &enc_bad_dd).expect("write enc bad dd");
    assert_eq!(
        default_engine
            .verify_archive(&enc_bad_dd_path, &control)
            .expect("verify encrypted bad descriptor"),
        ArchiveVerifyResult::Corrupt {
            span: Some(ArchiveCorruptSpan {
                format: ArchiveFormat::Zip,
                start_byte: enc_layout.entries[0].header_offset,
                end_byte_inclusive: enc_layout.entries[0].end_exclusive - 1,
                entry_ordinal: Some(0),
            }),
            error: ArchiveError::CorruptArchive,
        }
    );
}

#[test]
fn non_zip_formats_return_unsupported_format_in_default_build() {
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();
    let dir = tempfile::tempdir().expect("tempdir");

    for path in [
        fixture("upstream/lzma.7z"),
        fixture("upstream/rar4.rar"),
        fixture("upstream/rar5.rar"),
        fixture("independent.tar"),
        fixture("independent.gz"),
    ] {
        assert_eq!(
            engine.verify_archive(&path, &control),
            Err(ArchiveError::UnsupportedFormat),
            "expected UnsupportedFormat for {}",
            path.display()
        );
    }

    // Even with a .zip extension, non-ZIP magic returns UnsupportedFormat.
    let disguised = dir.path().join("disguised.zip");
    std::fs::copy(fixture("upstream/lzma.7z"), &disguised).expect("copy 7z");
    assert_eq!(
        engine.verify_archive(&disguised, &control),
        Err(ArchiveError::UnsupportedFormat)
    );
}

#[cfg(feature = "isolated-codecs")]
mod isolated_codecs_test_contract {
    use super::*;
    use nxtools_archive::worker::{WorkerRequest, read_frame, write_frame};
    use serde_json::{Value, json};
    use std::{
        path::Path,
        process::{Command, Stdio},
    };
    use uuid::Uuid;

    fn run_worker_test(path: &Path) -> Value {
        let id = Uuid::new_v4();
        let mut request = WorkerRequest::open(id, path.to_string_lossy().into_owned());
        request.version = 2;
        request.operation = "test".into();

        let mut child = Command::new(env!("CARGO_BIN_EXE_nxtools-archive-worker"))
            .arg("--archive-worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn nxtools-archive-worker");
        write_frame(child.stdin.as_mut().expect("stdin"), &request).expect("write start frame");

        let terminal = loop {
            let frame: Value = read_frame(child.stdout.as_mut().expect("stdout"))
                .expect("read worker frame")
                .expect("terminal frame before EOF");
            assert_eq!(frame["operation_id"], id.to_string());
            if frame["op"] == "native_call" {
                let call = &frame["native"];
                assert_eq!(call["action"], "source_acquire");
                let reply = json!({
                    "version": 1,
                    "operation_id": id,
                    "op": "native_result",
                    "call_id": call["call_id"],
                    "success": true,
                });
                write_frame(child.stdin.as_mut().expect("stdin"), &reply)
                    .expect("write native_result");
            }
            if matches!(frame["op"].as_str(), Some("complete" | "failure")) {
                break frame;
            }
        };

        drop(child.stdin.take());
        let output = child.wait_with_output().expect("wait worker");
        assert!(output.status.success() && output.stderr.is_empty());
        terminal
    }

    #[test]
    fn worker_codecs_test_verifies_7z_and_detects_corruption_and_encryption() {
        let ok = run_worker_test(&fixture("upstream/lzma.7z"));
        assert_eq!(ok["op"], "complete");
        assert!(ok["files_verified"].as_u64().is_some_and(|n| n >= 1));

        let encrypted = run_worker_test(&fixture("upstream/encrypted.7z"));
        assert_eq!(encrypted["op"], "failure");
        assert_eq!(encrypted["error_code"], "PasswordRequired");

        let dir = tempfile::tempdir().expect("tempdir");
        let corrupt_path = dir.path().join("corrupt.7z");
        let mut bytes = std::fs::read(fixture("upstream/lzma.7z")).expect("read 7z");
        let mid = bytes.len() / 2;
        bytes[mid] ^= 0xff;
        std::fs::write(&corrupt_path, bytes).expect("write corrupt 7z");
        let corrupt = run_worker_test(&corrupt_path);
        assert_eq!(corrupt["op"], "failure");
        assert_eq!(corrupt["error_code"], "CorruptArchive");
    }

    #[cfg(windows)]
    #[test]
    fn worker_codecs_test_verifies_rar_and_detects_corruption_and_encryption() {
        for name in ["upstream/rar4.rar", "upstream/rar5.rar"] {
            let ok = run_worker_test(&fixture(name));
            assert_eq!(ok["op"], "complete", "fixture {name}");
            assert!(ok["files_verified"].as_u64().is_some_and(|n| n >= 1));
        }

        let encrypted = run_worker_test(&fixture("upstream/rar4-encrypted.rar"));
        assert_eq!(encrypted["op"], "failure");
        assert_eq!(encrypted["error_code"], "PasswordRequired");

        let dir = tempfile::tempdir().expect("tempdir");
        let corrupt_path = dir.path().join("corrupt.rar");
        let mut bytes = std::fs::read(fixture("upstream/rar5.rar")).expect("read rar5");
        let target = bytes.len() - 12;
        bytes[target] ^= 0xff;
        std::fs::write(&corrupt_path, bytes).expect("write corrupt rar5");
        let corrupt = run_worker_test(&corrupt_path);
        assert_eq!(corrupt["op"], "failure");
        assert_eq!(corrupt["error_code"], "CorruptArchive");
    }
}
