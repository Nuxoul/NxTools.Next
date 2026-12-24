use nxtools_archive::{ArchiveEngine, EntryWarning, NameEncoding, OpenRequest, OperationControl};
use std::{path::PathBuf, process::Command};

fn fixtures() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("owned tiny ZIPs");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/zip_encoding.py");
    assert!(
        Command::new("python")
            .arg(script)
            .arg(root.path())
            .status()
            .expect("Python fixture producer")
            .success()
    );
    root
}

#[test]
fn auto_uses_script_evidence_not_decode_success_and_keeps_real_ambiguity_manual() {
    let root = fixtures();
    let engine = ArchiveEngine::default();
    for (fixture, expected) in [
        ("auto-gbk", "中文文件资料.txt"),
        ("auto-sjis", "日本語のファイルｱ.txt"),
        ("auto-utf8", "文件名称测试.txt"),
    ] {
        let snapshot = engine
            .open(
                OpenRequest::new(root.path().join(format!("{fixture}.zip"))),
                &OperationControl::default(),
            )
            .expect("Auto listing");
        assert_eq!(snapshot.entries()[0].display_path(), expected, "{fixture}");
        assert!(
            snapshot.entries()[0]
                .warnings()
                .contains(&EntryWarning::UncertainEncoding),
            "heuristic is not authoritative"
        );
    }
    let mut request = OpenRequest::new(root.path().join("ambiguous.zip"));
    let auto = engine
        .open(request, &OperationControl::default())
        .expect("short GBK Auto");
    assert_eq!(auto.entries()[0].display_path(), "中文.txt");
    assert_eq!(
        auto.entries()[0].name_provenance(),
        nxtools_archive::NameProvenance::Heuristic(NameEncoding::Gbk)
    );
    assert!(
        auto.entries()[0]
            .warnings()
            .contains(&EntryWarning::UncertainEncoding)
    );
    assert_eq!(auto.entries()[0].raw_name(), b"\xd6\xd0\xce\xc4.txt");
    request = OpenRequest::new(root.path().join("ambiguous.zip"));
    request.encoding = NameEncoding::Gbk;
    let manual = engine
        .open(request, &OperationControl::default())
        .expect("manual disambiguation");
    assert_eq!(manual.entries()[0].display_path(), "中文.txt");
    assert_eq!(
        manual.entries()[0].name_provenance(),
        nxtools_archive::NameProvenance::Explicit(NameEncoding::Gbk)
    );
    assert!(
        !manual.entries()[0]
            .warnings()
            .contains(&EntryWarning::UncertainEncoding)
    );
    let sjis_long = engine
        .open(
            OpenRequest::new(root.path().join("ambiguous-long.zip")),
            &OperationControl::default(),
        )
        .expect("Shift-JIS with kana no longer collides with GBK extension");
    assert_eq!(
        sjis_long.entries()[0].display_path(),
        "日本語のファイル.txt"
    );
    assert_eq!(
        sjis_long.entries()[0].name_provenance(),
        nxtools_archive::NameProvenance::Heuristic(NameEncoding::ShiftJis)
    );
}

#[test]
fn reprojection_keeps_identity_and_rechecks_unsafe_case_and_file_prefix() {
    use nxtools_archive::{
        ArchiveError,
        planning::{ExtractionPlan, ExtractionSelection, TargetStrategy},
    };
    let root = fixtures();
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();
    for (name, error) in [
        ("switch-unsafe", ArchiveError::UnsafePath),
        ("switch-case", ArchiveError::OutputCollision),
        ("switch-prefix", ArchiveError::OutputCollision),
    ] {
        let mut request = OpenRequest::new(root.path().join(format!("{name}.zip")));
        request.encoding = NameEncoding::Cp437;
        let original = engine
            .open(request, &control)
            .expect("safe CP437 projection");
        ExtractionPlan::build(&original, ExtractionSelection::All, TargetStrategy::Here)
            .expect("original plan");
        let changed = engine
            .reproject(&original, NameEncoding::Windows1252, &control)
            .expect("names remain visible");
        assert_eq!(changed.session_id(), original.session_id());
        for (before, after) in original.entries().iter().zip(changed.entries()) {
            assert_eq!(before.id(), after.id());
            assert_eq!(before.raw_name(), after.raw_name());
        }
        assert!(
            matches!(ExtractionPlan::build(&changed, ExtractionSelection::All, TargetStrategy::Here), Err(actual) if actual == error)
        );
        let restored = engine
            .reproject(&changed, NameEncoding::Cp437, &control)
            .expect("restore safe projection");
        ExtractionPlan::build(&restored, ExtractionSelection::All, TargetStrategy::Here)
            .expect("no stale collision warnings");
    }
    let auto = engine
        .open(OpenRequest::new(root.path().join("auto-gbk.zip")), &control)
        .expect("Auto source");
    let changed = engine
        .reproject(&auto, NameEncoding::Gbk, &control)
        .expect("manual projection");
    let plan = ExtractionPlan::build(&changed, ExtractionSelection::All, TargetStrategy::Here)
        .expect("fresh manual output plan");
    assert_eq!(plan.files()[0].relative_path(), "中文文件资料.txt");
    assert_eq!(plan.files()[0].id(), auto.entries()[0].id());
}

#[test]
fn unicode_authority_and_other_explicit_pages_use_independent_raw_literals() {
    use nxtools_archive::NameProvenance;
    let root = fixtures();
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();
    for (file, page, raw, expected) in [
        (
            "big5",
            NameEncoding::Big5,
            &b"\xc1\x63\xc5\xe9\xa4\xa4\xa4\xe5.txt"[..],
            "繁體中文.txt",
        ),
        (
            "cp949",
            NameEncoding::Korean,
            &b"\xc7\xd1\xb1\xdb\xc6\xc4\xc0\xcf.txt"[..],
            "한글파일.txt",
        ),
        (
            "cp1250",
            NameEncoding::Windows1250,
            &b"P\xf8\xedli\x9a.txt"[..],
            "Příliš.txt",
        ),
        (
            "cp1251",
            NameEncoding::Windows1251,
            &b"\xcf\xf0\xe8\xe2\xe5\xf2.txt"[..],
            "Привет.txt",
        ),
        (
            "cp1252",
            NameEncoding::Windows1252,
            &b"caf\xe9.txt"[..],
            "café.txt",
        ),
    ] {
        let mut request = OpenRequest::new(root.path().join(format!("{file}.zip")));
        request.encoding = page;
        let snapshot = engine.open(request, &control).expect("explicit page");
        assert_eq!(snapshot.entries()[0].raw_name(), raw);
        assert_eq!(snapshot.entries()[0].display_path(), expected);
        assert_eq!(
            snapshot.entries()[0].name_provenance(),
            NameProvenance::Explicit(page)
        );
    }
    let snapshot = engine
        .open(
            OpenRequest::new(root.path().join("authority.zip")),
            &control,
        )
        .expect("authoritative names");
    let changed = engine
        .reproject(&snapshot, NameEncoding::Windows1252, &control)
        .expect("manual cannot replace Unicode");
    assert_eq!(changed.entries()[0].display_path(), "权威UTF8.txt");
    assert_eq!(
        changed.entries()[0].name_provenance(),
        NameProvenance::Utf8Flag
    );
    assert_eq!(changed.entries()[1].display_path(), "权威名称.txt");
    assert_eq!(
        changed.entries()[1].name_provenance(),
        NameProvenance::UnicodeExtra
    );
}

#[derive(Default)]
struct NoOutput(usize);
impl nxtools_archive::output::ArchiveOutput for NoOutput {
    fn ensure_directory(&mut self, _: &str) -> nxtools_archive::Result<()> {
        self.0 += 1;
        Err(nxtools_archive::ArchiveError::IoFailure)
    }
    fn begin_file(&mut self, _: &str) -> nxtools_archive::Result<uuid::Uuid> {
        self.0 += 1;
        Err(nxtools_archive::ArchiveError::IoFailure)
    }
    fn write_file(&mut self, _: uuid::Uuid, _: &[u8]) -> nxtools_archive::Result<()> {
        self.0 += 1;
        Err(nxtools_archive::ArchiveError::IoFailure)
    }
    fn commit_file(&mut self, _: uuid::Uuid) -> nxtools_archive::Result<()> {
        self.0 += 1;
        Err(nxtools_archive::ArchiveError::IoFailure)
    }
    fn abort_file(&mut self, _: uuid::Uuid) {
        self.0 += 1;
    }
}

#[test]
fn old_safe_plan_cannot_execute_a_changed_projection_and_reprojection_checks_revision() {
    use nxtools_archive::{
        ArchiveError,
        output::ExtractRequest,
        planning::{ExtractionPlan, ExtractionSelection, TargetStrategy},
    };
    let root = fixtures();
    let control = OperationControl::default();
    let engine = ArchiveEngine::default();
    let path = root.path().join("switch-unsafe.zip");
    let original = engine
        .open(OpenRequest::new(&path), &control)
        .expect("safe initial projection");
    let plan = ExtractionPlan::build(&original, ExtractionSelection::All, TargetStrategy::Here)
        .expect("safe plan");
    let changed = engine
        .reproject(&original, NameEncoding::Windows1252, &control)
        .expect("dangerous projection visible");
    let mut output = NoOutput::default();
    assert_eq!(
        engine.extract(ExtractRequest::new(changed, plan), &control, &mut output),
        Err(ArchiveError::SourceChanged)
    );
    assert_eq!(output.0, 0, "old plan must not reach any output capability");
    std::fs::copy(root.path().join("auto-gbk.zip"), &path)
        .expect("replace source after prior operations");
    assert!(matches!(
        engine.reproject(&original, NameEncoding::Gbk, &control),
        Err(ArchiveError::SourceChanged)
    ));
    let cancelled = OperationControl::default();
    cancelled.cancel();
    assert!(matches!(
        engine.reproject(&original, NameEncoding::Gbk, &cancelled),
        Err(ArchiveError::Cancelled)
    ));
}

#[test]
fn auto_gbk_recognizes_short_and_punctuated_chinese_filenames_without_shift_jis_veto() {
    use std::io::Write as _;
    fn raw_zip(raw_name: &[u8]) -> Vec<u8> {
        // Minimal single Stored-entry ZIP without UTF-8 EFS flag (bit 11 = 0).
        let payload = b"ok";
        let crc = 0x572a_7c8au32; // CRC32(b"ok")
        let mut out = Vec::new();
        // Local file header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags (no UTF-8)
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw_name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(raw_name);
        out.extend_from_slice(payload);
        let cd_offset = out.len() as u32;
        // Central directory header
        out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw_name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // local offset
        out.extend_from_slice(raw_name);
        let cd_size = out.len() as u32 - cd_offset;
        // EOCD
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let engine = ArchiveEngine::default();
    let control = OperationControl::default();
    let cases = [
        ("说明.pdf", b"\xcb\xb5\xc3\xf7.pdf".as_slice()),
        (
            "测试文档.txt",
            b"\xb2\xe2\xca\xd4\xce\xc4\xb5\xb5.txt".as_slice(),
        ),
        (
            "【重要】会议纪要.docx",
            b"\xa1\xbe\xd6\xd8\xd2\xaa\xa1\xbf\xbb\xe1\xd2\xe9\xbc\xcd\xd2\xaa.docx".as_slice(),
        ),
        ("新.txt", b"\xd0\xc2.txt".as_slice()),
        ("一.txt", b"\xd2\xbb.txt".as_slice()),
        (
            "报表（终版）—2026.xlsx",
            b"\xb1\xa8\xb1\xed\xa3\xa8\xd6\xd5\xb0\xe6\xa3\xa9\xa1\xaa2026.xlsx".as_slice(),
        ),
    ];
    for (idx, (expected, raw)) in cases.iter().enumerate() {
        let zip_path = dir.path().join(format!("gbk-{idx}.zip"));
        std::fs::File::create(&zip_path)
            .expect("create zip")
            .write_all(&raw_zip(raw))
            .expect("write zip");
        let snapshot = engine
            .open(OpenRequest::new(&zip_path), &control)
            .expect("open gbk zip");
        assert_eq!(
            snapshot.entries()[0].display_path(),
            *expected,
            "case {idx}"
        );
        assert_eq!(
            snapshot.entries()[0].name_provenance(),
            nxtools_archive::NameProvenance::Heuristic(NameEncoding::Gbk),
            "case {idx} provenance"
        );
        assert!(
            snapshot.entries()[0]
                .warnings()
                .contains(&EntryWarning::UncertainEncoding),
            "case {idx} keeps UncertainEncoding warning"
        );
    }

    // Negative cases: CP437 European names, unflagged short UTF-8 European names, and
    // all-Kanji Shift-JIS names MUST NEVER be misclassified as Heuristic(Gbk).
    let negative_cases: &[(&str, &[u8])] = &[
        // CP437 single high byte + ASCII
        ("cp437-uber", b"\x81ber.txt"),
        ("cp437-munchen", b"M\x81nchen.txt"),
        ("cp437-ao", b"\x84\x94.txt"),
        ("cp437-cafe-1", b"caf\x82_1.txt"),
        ("cp437-strasse", b"stra\xe1e.txt"),
        // Unflagged short UTF-8 European names (whose 2-byte UTF-8 overlaps GB2312)
        ("utf8-cafe", "café.txt".as_bytes()),
        ("utf8-uber", "über.txt".as_bytes()),
        ("utf8-resume", "résumé.txt".as_bytes()),
        ("utf8-naive", "naïve.txt".as_bytes()),
        // Shift-JIS all-Kanji names (lead bytes 0x81..=0x9F outside GB2312)
        ("sjis-nihongo", b"\x93\xfa\x96\x7b\x8c\xea.txt"),
        ("sjis-tokyo", b"\x93\x8c\x8b\x9e.txt"),
        ("sjis-setsumeisho", b"\x90\xe0\x96\xbe\x8f\x91.txt"),
    ];
    for (label, raw) in negative_cases {
        let zip_path = dir.path().join(format!("neg-{label}.zip"));
        std::fs::File::create(&zip_path)
            .expect("create neg zip")
            .write_all(&raw_zip(raw))
            .expect("write neg zip");
        let snapshot = engine
            .open(OpenRequest::new(&zip_path), &control)
            .expect("open neg zip");
        let provenance = snapshot.entries()[0].name_provenance();
        assert_ne!(
            provenance,
            nxtools_archive::NameProvenance::Heuristic(NameEncoding::Gbk),
            "{label} must NEVER be misclassified as Heuristic(Gbk), got display={:?}",
            snapshot.entries()[0].display_path()
        );
    }
}
