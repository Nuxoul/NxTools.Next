use nxtools_archive::output::{ArchiveOutput, ExtractRequest};
use nxtools_archive::planning::{ExtractionPlan, ExtractionSelection, TargetStrategy};
use nxtools_archive::{
    ArchiveEngine, ArchiveError, ArchiveRequest, OpenRequest, OperationControl, Result,
};
use std::path::PathBuf;
use uuid::Uuid;
fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}
#[derive(Default)]
struct Output {
    directories: Vec<String>,
    files: usize,
}
impl ArchiveOutput for Output {
    fn ensure_directory(&mut self, path: &str) -> Result<()> {
        self.directories.push(path.into());
        Ok(())
    }
    fn begin_file(&mut self, _: &str) -> Result<Uuid> {
        self.files += 1;
        Ok(Uuid::new_v4())
    }
    fn write_file(&mut self, _: Uuid, _: &[u8]) -> Result<()> {
        Ok(())
    }
    fn finalize_directory_metadata(
        &mut self,
        _: &str,
        metadata: nxtools_archive::metadata::OutputMetadata,
    ) -> Result<()> {
        metadata.validate()
    }
    fn set_file_metadata(
        &mut self,
        _: Uuid,
        metadata: nxtools_archive::metadata::OutputMetadata,
    ) -> Result<()> {
        metadata.validate()
    }
    fn commit_file(&mut self, _: Uuid) -> Result<()> {
        Ok(())
    }
    fn abort_file(&mut self, _: Uuid) {}
}
#[test]
fn explicit_directory_payload_test_and_extract_agree_before_directory_creation() {
    let owned = tempfile::tempdir().expect("owned directories");
    for mode in ["normal", "corrupt", "truncated", "unsupported"] {
        let mut bytes =
            std::fs::read(fixture("independent-directory.zip")).expect("CPython directory");
        let central = bytes
            .windows(4)
            .position(|b| b == b"PK\x01\x02")
            .expect("central");
        let offset = 30 + u16::from_le_bytes([bytes[26], bytes[27]]) as usize;
        match mode {
            "corrupt" => bytes[offset] = 0xff,
            "truncated" => {
                bytes[18..22].copy_from_slice(&1u32.to_le_bytes());
                bytes[central + 20..central + 24].copy_from_slice(&1u32.to_le_bytes());
            }
            "unsupported" => {
                bytes[8] = 222;
                bytes[central + 10] = 222;
            }
            _ => {}
        }
        let path = owned.path().join("directory.zip");
        std::fs::write(&path, bytes).expect("owned mutation");
        let engine = ArchiveEngine::default();
        let control = OperationControl::default();
        let snapshot = engine
            .open(OpenRequest::new(path), &control)
            .expect("directory metadata");
        let result = engine.execute(ArchiveRequest::test(snapshot.clone()), &control);
        let expected = if mode == "unsupported" {
            ArchiveError::UnsupportedMethod
        } else {
            ArchiveError::CorruptArchive
        };
        if mode == "normal" {
            assert_eq!(
                result
                    .expect("valid compressed empty directory")
                    .files_verified(),
                1
            );
        } else {
            assert_eq!(result, Err(expected));
        }
        let plan = ExtractionPlan::build(&snapshot, ExtractionSelection::All, TargetStrategy::Here)
            .expect("plan");
        let mut output = Output::default();
        let result = engine.extract(
            ExtractRequest::new(snapshot.clone(), plan),
            &control,
            &mut output,
        );
        if mode == "normal" {
            assert_eq!(result.expect("valid directory output").files_committed, 1);
            assert_eq!(output.directories, ["folder"]);
        } else {
            assert_eq!(result, Err(expected), "{mode}");
            assert!(output.directories.is_empty());
            assert_eq!(output.files, 0);
        }
        // An unrelated unselected explicit directory is not decoded or materialized.
        let plan = ExtractionPlan::build(
            &snapshot,
            ExtractionSelection::Entries(vec![snapshot.entries()[1].id()]),
            TargetStrategy::Here,
        )
        .expect("selected file plan");
        let mut output = Output::default();
        assert_eq!(
            engine
                .extract(ExtractRequest::new(snapshot, plan), &control, &mut output)
                .expect("selected file only")
                .files_committed,
            1
        );
        assert!(output.directories.is_empty());
    }
}

fn with_comment(mut bytes: Vec<u8>, comment: &[u8]) -> Vec<u8> {
    let end = bytes.len() - 22;
    bytes[end + 20..end + 22].copy_from_slice(&(comment.len() as u16).to_le_bytes());
    bytes.extend(comment);
    bytes
}
#[test]
fn eocd_comment_raw_lossy_and_central_share_one_metadata_reservation() {
    use nxtools_archive::ResourceLimits;
    let owned = tempfile::tempdir().expect("owned comments");
    for (mode, source, comment, budget, success) in [
        ("empty", "empty.zip", Vec::new(), 1, true),
        ("ascii_under", "empty.zip", vec![b'a'; 65535], 1, false),
        (
            "ascii_fit",
            "empty.zip",
            vec![b'a'; 65535],
            65535 * 4 + 64,
            true,
        ),
        ("lossy_under", "empty.zip", vec![0xff; 1000], 3000, false),
        ("lossy_fit", "empty.zip", vec![0xff; 1000], 4064, true),
        (
            "combined_under",
            "independent-directory.zip",
            vec![b'a'; 1000],
            5000,
            false,
        ),
        (
            "combined_fit",
            "independent-directory.zip",
            vec![b'a'; 1000],
            16384,
            true,
        ),
    ] {
        let path = owned.path().join(format!("{mode}.zip"));
        std::fs::write(
            &path,
            with_comment(
                std::fs::read(fixture(source)).expect("independent ZIP"),
                &comment,
            ),
        )
        .expect("owned comment");
        let control = OperationControl::default();
        let baseline = ArchiveEngine::default()
            .open(OpenRequest::new(&path), &control)
            .expect("valid comment structure");
        let engine = ArchiveEngine::with_limits(ResourceLimits {
            max_metadata_bytes: budget,
            ..Default::default()
        });
        let opened = engine.open(OpenRequest::new(path), &control);
        if success {
            assert_eq!(
                opened.expect("admitted combined comment").comment(),
                String::from_utf8_lossy(&comment)
            );
            assert!(
                engine
                    .execute(ArchiveRequest::test(baseline), &control)
                    .is_ok()
            );
        } else {
            assert_eq!(
                opened.err(),
                Some(ArchiveError::ResourceLimit),
                "open {mode}"
            );
            assert_eq!(
                engine.execute(ArchiveRequest::test(baseline.clone()), &control),
                Err(ArchiveError::ResourceLimit),
                "execute {mode}"
            );
            let plan =
                ExtractionPlan::build(&baseline, ExtractionSelection::All, TargetStrategy::Here)
                    .expect("plan");
            let mut output = Output::default();
            assert_eq!(
                engine.extract(ExtractRequest::new(baseline, plan), &control, &mut output),
                Err(ArchiveError::ResourceLimit),
                "extract {mode}"
            );
            assert!(output.directories.is_empty());
            assert_eq!(output.files, 0);
        }
    }
}

#[test]
fn large_zip_central_directory_metadata_admitted_under_v2_budget() {
    use nxtools_archive::ResourceLimits;
    use std::io::{BufWriter, Write};

    let owned = tempfile::tempdir().expect("owned large zip");
    let path = owned.path().join("many-entries-v2.zip");
    let entry_count: u64 = 120_000;
    {
        let file = std::fs::File::create(&path).expect("create zip");
        let mut out = BufWriter::with_capacity(1 << 20, file);
        let mut cd = Vec::with_capacity(entry_count as usize * 150);
        let mut local_offset: u64 = 0;
        // 36-byte NTFS timestamp extra field (header 0x000a, len 32, reserved 4, tag 1, size 24, 3x filetime).
        let mut ntfs = [0u8; 36];
        ntfs[0..2].copy_from_slice(&0x000au16.to_le_bytes());
        ntfs[2..4].copy_from_slice(&32u16.to_le_bytes());
        ntfs[8..10].copy_from_slice(&1u16.to_le_bytes());
        ntfs[10..12].copy_from_slice(&24u16.to_le_bytes());
        ntfs[12..20].copy_from_slice(&133_500_000_000_000_000u64.to_le_bytes());

        for i in 0..entry_count {
            let name = format!(
                "assets/bundles/chunk_{:03}/sub_{:03}/resource_item_{:06}.dat",
                i / 1000,
                (i / 50) % 20,
                i
            );
            let name_bytes = name.as_bytes();
            let mut lfh = [0u8; 30];
            lfh[0..4].copy_from_slice(b"PK\x03\x04");
            lfh[4..6].copy_from_slice(&45u16.to_le_bytes());
            lfh[6..8].copy_from_slice(&0x0800u16.to_le_bytes());
            lfh[26..28].copy_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.write_all(&lfh).expect("lfh");
            out.write_all(name_bytes).expect("lfh name");

            let mut cdh = [0u8; 46];
            cdh[0..4].copy_from_slice(b"PK\x01\x02");
            cdh[4..6].copy_from_slice(&45u16.to_le_bytes());
            cdh[6..8].copy_from_slice(&45u16.to_le_bytes());
            cdh[8..10].copy_from_slice(&0x0800u16.to_le_bytes());
            cdh[28..30].copy_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cdh[30..32].copy_from_slice(&(ntfs.len() as u16).to_le_bytes());
            cdh[42..46].copy_from_slice(&(local_offset as u32).to_le_bytes());
            cd.extend_from_slice(&cdh);
            cd.extend_from_slice(name_bytes);
            cd.extend_from_slice(&ntfs);

            local_offset += 30 + name_bytes.len() as u64;
        }
        let cd_offset = local_offset;
        let cd_size = cd.len() as u64;
        out.write_all(&cd).expect("central directory");

        // ZIP64 EOCD (56 bytes) because entry_count > 0xFFFF
        let zip64_eocd_offset = cd_offset + cd_size;
        let mut z64 = [0u8; 56];
        z64[0..4].copy_from_slice(b"PK\x06\x06");
        z64[4..12].copy_from_slice(&44u64.to_le_bytes());
        z64[12..14].copy_from_slice(&45u16.to_le_bytes());
        z64[14..16].copy_from_slice(&45u16.to_le_bytes());
        z64[24..32].copy_from_slice(&entry_count.to_le_bytes());
        z64[32..40].copy_from_slice(&entry_count.to_le_bytes());
        z64[40..48].copy_from_slice(&cd_size.to_le_bytes());
        z64[48..56].copy_from_slice(&cd_offset.to_le_bytes());
        out.write_all(&z64).expect("zip64 eocd");

        let mut loc = [0u8; 20];
        loc[0..4].copy_from_slice(b"PK\x06\x07");
        loc[8..16].copy_from_slice(&zip64_eocd_offset.to_le_bytes());
        loc[16..20].copy_from_slice(&1u32.to_le_bytes());
        out.write_all(&loc).expect("zip64 locator");

        let mut eocd = [0u8; 22];
        eocd[0..4].copy_from_slice(b"PK\x05\x06");
        eocd[8..10].copy_from_slice(&0xffffu16.to_le_bytes());
        eocd[10..12].copy_from_slice(&0xffffu16.to_le_bytes());
        eocd[12..16].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
        eocd[16..20].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
        out.write_all(&eocd).expect("eocd");
        out.flush().expect("flush");
    }

    let control = OperationControl::default();
    let engine = ArchiveEngine::with_limits(ResourceLimits {
        max_entries: 1_000_000,
        max_metadata_bytes: 256 << 20,
        max_working_bytes: 512 << 20,
        ..Default::default()
    });
    let snapshot = engine
        .open(OpenRequest::new(&path), &control)
        .expect("120k-entry ZIP with NTFS extra fields must open under v2 budget");
    assert_eq!(snapshot.entries().len() as u64, entry_count);
}
