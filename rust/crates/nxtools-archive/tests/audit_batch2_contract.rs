#![cfg(feature = "isolated-codecs")]

#[path = "common/bulk_peer.rs"]
mod bulk_peer;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use bulk_peer::{read_frame, write_frame};
use nxtools_archive::{ArchiveEngine, OpenRequest, OperationControl, worker::WorkerRequest};
use nxtools_protocol::{
    archive_browser::{ArchiveBrowserContext, ArchiveSourceBinding},
    archive_job::{
        ArchiveJobConflict, ArchiveJobExtract, ArchiveJobModify, ArchiveJobModifyAction,
        ArchiveJobStrategy,
    },
};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    io::{Cursor, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    time::UNIX_EPOCH,
};
use uuid::Uuid;

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct ExtractOutcome {
    terminal: Value,
    password_states: Vec<Value>,
    committed: BTreeMap<String, Vec<u8>>,
    max_open_handles: usize,
}

fn run_worker_extract(
    path: &Path,
    configure: impl FnOnce(&mut WorkerRequest),
    mut password_replies: VecDeque<Option<&'static str>>,
) -> ExtractOutcome {
    let mut owned = OwnedChild(
        Command::new(env!("CARGO_BIN_EXE_nxtools-archive-worker"))
            .arg("--archive-worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn archive worker"),
    );
    let child = &mut owned.0;
    let id = Uuid::new_v4();
    let mut request = WorkerRequest::open(id, path.to_string_lossy().into_owned());
    request.version = 2;
    request.operation = "extract".into();
    request.bulk_transfer = Some(1);
    configure(&mut request);
    write_frame(child.stdin.as_mut().expect("stdin"), &request).expect("send start");

    let mut active = BTreeMap::<Uuid, (String, Vec<u8>)>::new();
    let mut committed = BTreeMap::<String, Vec<u8>>::new();
    let mut max_open_handles = 0usize;
    let mut password_states = Vec::new();
    let terminal = loop {
        let frame: Value = read_frame(child.stdout.as_mut().expect("stdout"))
            .expect("read worker frame")
            .expect("terminal frame before EOF");
        match frame["op"].as_str().expect("op") {
            "native_call" => {
                let call = &frame["native"];
                let action = call["action"].as_str().expect("native action");
                let mut token = None;
                let mut read_data: Option<String> = None;
                match action {
                    "source_stamp" => read_data = Some("v1:batch2-source".into()),
                    "begin" => {
                        let key = Uuid::new_v4();
                        let name = call["path"].as_str().expect("path").to_owned();
                        active.insert(key, (name, Vec::new()));
                        max_open_handles = max_open_handles.max(active.len());
                        token = Some(key);
                    }
                    "write" => {
                        let key =
                            Uuid::parse_str(call["token"].as_str().expect("token")).expect("uuid");
                        let bytes: Vec<u8> =
                            serde_json::from_value(call["data"].clone()).expect("chunk bytes");
                        active.get_mut(&key).expect("open token").1.extend(bytes);
                    }
                    "commit" => {
                        let key =
                            Uuid::parse_str(call["token"].as_str().expect("token")).expect("uuid");
                        let (name, data) = active.remove(&key).expect("commit open token");
                        committed.insert(name, data);
                    }
                    "abort" => {
                        let key =
                            Uuid::parse_str(call["token"].as_str().expect("token")).expect("uuid");
                        active.remove(&key);
                    }
                    _ => {}
                }
                let mut reply = json!({
                    "version": 1,
                    "operation_id": id,
                    "op": "native_result",
                    "call_id": call["call_id"],
                    "success": true,
                    "token": token,
                });
                if let Some(data) = read_data {
                    reply["read_data"] = json!(data);
                }
                write_frame(child.stdin.as_mut().expect("stdin"), &reply)
                    .expect("send native_result");
            }
            "password_state" => {
                let state = frame["password_state"].clone();
                if state["state"] == "awaiting_password" {
                    let reply = password_replies
                        .pop_front()
                        .expect("unexpected password prompt");
                    write_frame(
                        child.stdin.as_mut().expect("stdin"),
                        &json!({
                            "version": 1,
                            "operation_id": id,
                            "op": "password_reply",
                            "password_reply": {
                                "ticket": state["ticket"],
                                "password": reply,
                            }
                        }),
                    )
                    .expect("send password_reply");
                }
                password_states.push(state);
            }
            "complete" | "failure" => break frame,
            _ => {}
        }
    };
    assert!(active.is_empty(), "all active handles must close");
    ExtractOutcome {
        terminal,
        password_states,
        committed,
        max_open_handles,
    }
}

fn write_plain_sevenz(path: &Path, count: usize) {
    let file = File::create(path).expect("create 7z");
    let mut writer = sevenz_rust2::ArchiveWriter::new(file).expect("7z writer");
    writer.set_content_methods(vec![sevenz_rust2::EncoderConfiguration::new(
        sevenz_rust2::EncoderMethod::COPY,
    )]);
    let mut entries = Vec::with_capacity(count);
    let mut readers = Vec::with_capacity(count);
    for idx in 0..count {
        entries.push(sevenz_rust2::ArchiveEntry::new_file(&format!(
            "item-{idx:05}.txt"
        )));
        readers.push(sevenz_rust2::SourceReader::new(Cursor::new(vec![
            (idx % 251)
                as u8;
            4
        ])));
    }
    writer
        .push_archive_entries(entries, readers)
        .expect("push solid block");
    writer.finish().expect("finish 7z");
}

fn write_encrypted_sevenz(path: &Path, password: &str, files: &[(&str, &[u8])]) {
    let file = File::create(path).expect("create encrypted 7z");
    let mut writer = sevenz_rust2::ArchiveWriter::new(file).expect("7z writer");
    writer.set_content_methods(vec![
        sevenz_rust2::encoder_options::AesEncoderOptions::new(sevenz_rust2::Password::from(
            password,
        ))
        .into(),
        sevenz_rust2::EncoderConfiguration::new(sevenz_rust2::EncoderMethod::COPY),
    ]);
    for (name, data) in files {
        let entry = sevenz_rust2::ArchiveEntry::new_file(name);
        writer
            .push_archive_entry(entry, Some(Cursor::new(*data)))
            .expect("push encrypted entry");
    }
    writer.finish().expect("finish encrypted 7z");
}

#[test]
fn sevenz_large_count_4200_files_streams_commits_with_single_open_handle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("many-4200.7z");
    write_plain_sevenz(&path, 4200);

    let legacy = run_worker_extract(&path, |_| {}, VecDeque::new());
    assert_eq!(legacy.terminal["op"], "failure");
    assert_eq!(legacy.terminal["error_code"], "ResourceLimit");
    assert!(legacy.committed.is_empty());

    let large = run_worker_extract(
        &path,
        |request| {
            request.job_execution = Some(true);
            request.job_large_count = Some(true);
            request.job_extract = Some(ArchiveJobExtract {
                strategy: ArchiveJobStrategy::Here,
                single_file_folder: false,
                conflict: ArchiveJobConflict::Overwrite,
                copy_motw: false,
                selection: None,
                reclamation: None,
            });
        },
        VecDeque::new(),
    );
    assert_eq!(large.terminal["op"], "complete", "{}", large.terminal);
    assert_eq!(large.committed.len(), 4200);
    assert!(
        large.max_open_handles <= 1,
        "large-count 7z must commit/close each verified file immediately (peak={})",
        large.max_open_handles
    );
    assert_eq!(large.committed["item-00000.txt"], vec![0u8; 4]);
    assert_eq!(
        large.committed["item-04199.txt"],
        vec![(4199 % 251) as u8; 4]
    );
}

#[test]
fn unencrypted_sevenz_extract_skips_redundant_password_preparation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("plain.7z");
    write_plain_sevenz(&path, 3);

    let outcome = run_worker_extract(
        &path,
        |request| {
            request.password_interaction = Some(true);
            request.job_execution = Some(true);
        },
        VecDeque::new(),
    );
    assert_eq!(outcome.terminal["op"], "complete", "{}", outcome.terminal);
    assert!(
        outcome.password_states.is_empty(),
        "unencrypted 7z must skip password preparation pass: {:?}",
        outcome.password_states
    );
    assert_eq!(outcome.committed.len(), 3);
}

#[test]
fn zip_aes_and_sevenz_wrong_password_allows_bounded_retry_and_keeps_post_verified_damage_ambiguous()
{
    let dir = tempfile::tempdir().expect("tempdir");

    // 1. AES-256 ZIP: wrong password -> WrongPassword prompt -> retry with right password succeeds.
    let zip_path = dir.path().join("aes.zip");
    {
        let file = File::create(&zip_path).expect("create aes zip");
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::FileOptions::<()>::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .with_aes_encryption(zip::AesMode::Aes256, "correct-zip");
        zip.start_file("secret.txt", opts).expect("start zip");
        zip.write_all(b"zip-secret-payload").expect("write zip");
        zip.finish().expect("finish zip");
    }
    let zip_retry = run_worker_extract(
        &zip_path,
        |request| {
            request.password_interaction = Some(true);
            request.job_execution = Some(true);
        },
        VecDeque::from([Some("wrong-zip"), Some("correct-zip")]),
    );
    assert_eq!(
        zip_retry.terminal["op"], "complete",
        "{}",
        zip_retry.terminal
    );
    let prompts: Vec<_> = zip_retry
        .password_states
        .iter()
        .filter(|s| s["state"] == "awaiting_password")
        .collect();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0]["error_code"], "PasswordRequired");
    assert_eq!(prompts[1]["error_code"], "WrongPassword");
    assert_eq!(zip_retry.committed["secret.txt"], b"zip-secret-payload");

    // 2. AES-256 ZIP: 3 wrong passwords -> bounded stop with WrongPassword.
    let zip_exhausted = run_worker_extract(
        &zip_path,
        |request| {
            request.password_interaction = Some(true);
            request.job_execution = Some(true);
        },
        VecDeque::from([Some("bad-1"), Some("bad-2")]),
    );
    assert_eq!(zip_exhausted.terminal["op"], "failure");
    assert_eq!(zip_exhausted.terminal["error_code"], "WrongPassword");
    assert!(zip_exhausted.committed.is_empty());

    // 3. 7z encrypted: wrong password -> WrongPassword prompt -> retry with right password succeeds.
    let sevenz_path = dir.path().join("enc-two-blocks.7z");
    write_encrypted_sevenz(
        &sevenz_path,
        "correct-7z",
        &[
            ("first.bin", &vec![0x41u8; 256]),
            ("second.bin", &vec![0x42u8; 256]),
        ],
    );
    let sevenz_retry = run_worker_extract(
        &sevenz_path,
        |request| {
            request.password_interaction = Some(true);
            request.job_execution = Some(true);
        },
        VecDeque::from([Some("wrong-7z"), Some("correct-7z")]),
    );
    assert_eq!(
        sevenz_retry.terminal["op"], "complete",
        "{}",
        sevenz_retry.terminal
    );
    let sevenz_prompts: Vec<_> = sevenz_retry
        .password_states
        .iter()
        .filter(|s| s["state"] == "awaiting_password")
        .collect();
    assert_eq!(sevenz_prompts.len(), 2);
    assert_eq!(sevenz_prompts[0]["error_code"], "PasswordRequired");
    assert_eq!(sevenz_prompts[1]["error_code"], "WrongPassword");
    assert_eq!(sevenz_retry.committed["first.bin"], vec![0x41u8; 256]);
    assert_eq!(sevenz_retry.committed["second.bin"], vec![0x42u8; 256]);

    // 4. 7z encrypted: damage 2nd independent block AFTER 1st block verified -> AuthenticationOrDataError.
    let mut damaged_bytes = std::fs::read(&sevenz_path).expect("read 7z");
    // 7z start header is 32 bytes; block 1 is 256 bytes (32..288); block 2 starts at ~288.
    damaged_bytes[32 + 256 + 16] ^= 0x80;
    let damaged_path = dir.path().join("damaged-block2.7z");
    std::fs::write(&damaged_path, &damaged_bytes).expect("write damaged 7z");
    let damaged = run_worker_extract(
        &damaged_path,
        |request| {
            request.password = Some("correct-7z".into());
        },
        VecDeque::new(),
    );
    assert_eq!(damaged.terminal["op"], "failure");
    assert_eq!(
        damaged.terminal["error_code"], "AuthenticationOrDataError",
        "post-verified block corruption must stay AuthenticationOrDataError: {}",
        damaged.terminal
    );

    // 5. Mixed archive: damaged UNENCRYPTED entry before an encrypted entry must report
    // CorruptArchive (never WrongPassword).
    let mixed_path = dir.path().join("mixed-plain-corrupt.7z");
    {
        let mut writer = sevenz_rust2::ArchiveWriter::create(&mixed_path).expect("create mixed 7z");
        writer.set_content_methods(vec![sevenz_rust2::EncoderMethod::COPY.into()]);
        writer
            .push_archive_entry(
                sevenz_rust2::ArchiveEntry::new_file("plain.bin"),
                Some(Cursor::new(vec![0x55u8; 256])),
            )
            .expect("push plain");
        writer.set_content_methods(vec![
            sevenz_rust2::encoder_options::AesEncoderOptions::new("correct-7z".into()).into(),
            sevenz_rust2::EncoderMethod::COPY.into(),
        ]);
        writer
            .push_archive_entry(
                sevenz_rust2::ArchiveEntry::new_file("secret.bin"),
                Some(Cursor::new(vec![0x66u8; 256])),
            )
            .expect("push secret");
        writer.finish().expect("finish mixed 7z");
    }
    let mut mixed_bytes = std::fs::read(&mixed_path).expect("read mixed 7z");
    mixed_bytes[32 + 16] ^= 0x80; // Flip byte inside unencrypted plain.bin (block 1).
    let damaged_mixed_path = dir.path().join("mixed-plain-corrupt-damaged.7z");
    std::fs::write(&damaged_mixed_path, &mixed_bytes).expect("write damaged mixed 7z");
    let mixed_outcome = run_worker_extract(
        &damaged_mixed_path,
        |request| {
            request.password = Some("correct-7z".into());
        },
        VecDeque::new(),
    );
    assert_eq!(mixed_outcome.terminal["op"], "failure");
    assert_eq!(
        mixed_outcome.terminal["error_code"], "CorruptArchive",
        "damaged unencrypted entry in mixed 7z must report CorruptArchive, not WrongPassword: {}",
        mixed_outcome.terminal
    );
}

#[test]
fn encrypted_zip_add_encrypts_new_file_with_aes256_preserves_mtime_and_requires_password() {
    let dir = tempfile::tempdir().expect("tempdir");
    let zip_path = dir.path().join("encrypted.zip");
    {
        let file = File::create(&zip_path).expect("create encrypted zip");
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::FileOptions::<()>::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .with_aes_encryption(zip::AesMode::Aes256, "vault-pass");
        zip.start_file("existing.txt", opts)
            .expect("start existing");
        zip.write_all(b"old-secret").expect("write existing");
        zip.finish().expect("finish");
    }
    let snapshot = ArchiveEngine::default()
        .open(OpenRequest::new(&zip_path), &OperationControl::default())
        .expect("open snapshot");
    let raw_zip = std::fs::read(&zip_path).expect("read encrypted zip");
    let digest: [u8; 32] = Sha256::digest(&raw_zip).into();
    let meta = std::fs::metadata(&zip_path).expect("stat encrypted zip");
    let modified_ns = u64::try_from(
        meta.modified()
            .expect("mtime")
            .duration_since(UNIX_EPOCH)
            .expect("unix")
            .as_nanos(),
    )
    .expect("ns");
    let browser = ArchiveBrowserContext {
        snapshot_id: snapshot.session_id(),
        format: "Zip".into(),
        comment: String::new(),
        source: ArchiveSourceBinding {
            native: "v1:fixture".into(),
            digest,
            size: meta.len(),
            modified_unix_ns: modified_ns,
        },
        sevenz_edit: None,
        tar_edit: None,
    };

    let run_add = |password: Option<&str>, paged_roots: bool| -> (Value, Option<Vec<u8>>) {
        let mut owned = OwnedChild(
            Command::new(env!("CARGO_BIN_EXE_nxtools-archive-worker"))
                .arg("--archive-worker")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn worker"),
        );
        let child = &mut owned.0;
        let id = Uuid::new_v4();
        let src_id = Uuid::new_v4();
        let src_id_2 = Uuid::new_v4();
        let dos = (0x5A21u16, 0x6248u16);
        let mut request = WorkerRequest::open(id, zip_path.to_string_lossy().into_owned());
        request.version = 2;
        request.operation = "modify_zip".into();
        request.bulk_transfer = Some(1);
        request.job_execution = Some(true);
        request.password = password.map(str::to_owned);
        request.job_modify = Some(ArchiveJobModify {
            browser: browser.clone(),
            action: ArchiveJobModifyAction::Add,
            ordinals: Vec::new(),
            value: None,
            source_prefix: None,
        });
        write_frame(child.stdin.as_mut().expect("stdin"), &request).expect("send start");

        let mut candidate_buf = Vec::new();
        let mut committed = None;
        let mut cand_token = None;
        let terminal = loop {
            let frame: Value = read_frame(child.stdout.as_mut().expect("stdout"))
                .expect("read frame")
                .expect("terminal");
            match frame["op"].as_str().expect("op") {
                "native_call" => {
                    let call = &frame["native"];
                    let action = call["action"].as_str().expect("action");
                    let mut token = None;
                    let mut read_data: Option<String> = None;
                    match action {
                        "source_stamp" => read_data = Some("v1:fixture".into()),
                        "source_roots" => {
                            let offset = call.get("offset").and_then(Value::as_u64);
                            if paged_roots {
                                read_data = Some(match offset {
                                    None => json!({
                                        "items": [{"id": src_id, "name": "added.txt", "directory": false, "size": 10, "dos_modified": [dos.0, dos.1]}],
                                        "next_offset": 1
                                    })
                                    .to_string(),
                                    Some(1) => json!({
                                        "items": [{"id": src_id_2, "name": "added2.txt", "directory": false, "size": 5, "dos_modified": [dos.0, dos.1]}],
                                        "next_offset": null
                                    })
                                    .to_string(),
                                    _ => panic!("unexpected offset {offset:?}"),
                                });
                            } else {
                                read_data = Some(
                                    json!([{
                                        "id": src_id,
                                        "name": "added.txt",
                                        "directory": false,
                                        "size": 10,
                                        "dos_modified": [dos.0, dos.1]
                                    }])
                                    .to_string(),
                                );
                            }
                        }
                        "source_read" => {
                            let req_tok = Uuid::parse_str(call["token"].as_str().expect("tok"))
                                .expect("uuid");
                            let off = call["offset"].as_u64().expect("offset") as usize;
                            let bytes = if req_tok == src_id {
                                b"new-secret".as_slice()
                            } else {
                                b"extra".as_slice()
                            };
                            let slice = bytes.get(off..).unwrap_or(&[]);
                            read_data = Some(STANDARD.encode(slice));
                        }
                        "begin" => {
                            let key = Uuid::new_v4();
                            cand_token = Some(key);
                            candidate_buf.clear();
                            token = Some(key);
                        }
                        "write" => {
                            let bytes: Vec<u8> =
                                serde_json::from_value(call["data"].clone()).expect("chunk bytes");
                            candidate_buf.extend(bytes);
                        }
                        "read" => {
                            let off = call["offset"].as_u64().expect("offset") as usize;
                            let len = call["length"].as_u64().expect("length") as usize;
                            let end = (off + len).min(candidate_buf.len());
                            let slice = candidate_buf.get(off..end).unwrap_or(&[]);
                            read_data = Some(STANDARD.encode(slice));
                        }
                        "commit" => {
                            assert_eq!(
                                Uuid::parse_str(call["token"].as_str().expect("tok")).ok(),
                                cand_token
                            );
                            committed = Some(candidate_buf.clone());
                        }
                        _ => {}
                    }
                    let mut reply = json!({
                        "version": 1,
                        "operation_id": id,
                        "op": "native_result",
                        "call_id": call["call_id"],
                        "success": true,
                        "token": token,
                    });
                    if let Some(data) = read_data {
                        reply["read_data"] = json!(data);
                    }
                    write_frame(child.stdin.as_mut().expect("stdin"), &reply).expect("reply");
                }
                "complete" | "failure" => break frame,
                _ => {}
            }
        };
        (terminal, committed)
    };

    // Without password -> must refuse with PasswordRequired, zero candidate written.
    let (no_pw, no_pw_cand) = run_add(None, false);
    assert_eq!(no_pw["op"], "failure");
    assert_eq!(no_pw["error_code"], "PasswordRequired");
    assert!(no_pw_cand.is_none());

    // With password + paged source_roots -> both new files AES-256 encrypted + mtime preserved.
    let (ok, cand) = run_add(Some("vault-pass"), true);
    assert_eq!(ok["op"], "complete", "{ok}");
    let cand_bytes = cand.expect("committed encrypted candidate");
    let mut archive = zip::ZipArchive::new(Cursor::new(cand_bytes)).expect("open candidate");
    assert_eq!(archive.len(), 3);
    for (name, expected) in [
        ("existing.txt", b"old-secret".as_slice()),
        ("added.txt", b"new-secret".as_slice()),
        ("added2.txt", b"extra".as_slice()),
    ] {
        assert!(
            matches!(
                archive.by_name(name),
                Err(zip::result::ZipError::UnsupportedArchive(_))
            ),
            "{name} must be encrypted, never plaintext"
        );
        let mut entry = archive
            .by_name_decrypt(name, b"vault-pass")
            .expect("decrypt member with archive password");
        assert!(entry.encrypted(), "{name} must have encrypted flag");
        if name != "existing.txt" {
            assert_eq!(
                entry
                    .last_modified()
                    .map(|dt| (dt.datepart(), dt.timepart())),
                Some((0x5A21u16, 0x6248u16)),
                "{name} must preserve source DOS mtime"
            );
        }
        let mut content = Vec::new();
        entry.read_to_end(&mut content).expect("read decrypted");
        assert_eq!(content, expected);
    }
}
