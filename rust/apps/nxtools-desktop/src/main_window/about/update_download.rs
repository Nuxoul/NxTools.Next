use std::{cmp::Ordering, fs, path::Path};

use super::*;
use gpui_kit::App;

const VERIFICATION_ASSET: &str = "release-verification.json";
const MAX_LOCAL_METADATA_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone)]
struct Installer {
    name: String,
    url: String,
    size: Option<u64>,
    key: Uuid,
}

pub(super) struct ReleaseCheck {
    pub(super) status: UpdateStatus,
    pub(super) remote_sequence: Option<u64>,
    installer: Option<Installer>,
}

impl ReleaseCheck {
    pub(super) fn status(status: UpdateStatus) -> Self {
        Self::status_with_sequence(status, None)
    }

    fn status_with_sequence(status: UpdateStatus, remote_sequence: Option<u64>) -> Self {
        Self {
            status,
            remote_sequence,
            installer: None,
        }
    }
}

#[derive(serde::Deserialize)]
pub(super) struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

#[derive(serde::Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub(super) struct ReleaseVerification {
    pub(super) version: String,
    pub(super) release_sequence: u64,
}

#[derive(serde::Deserialize)]
struct ReleaseManifestSequence {
    release_sequence: u64,
}

#[derive(serde::Deserialize)]
struct UpdaterStateSequence {
    #[serde(rename = "Sequence", alias = "sequence")]
    sequence: u64,
}

fn read_sequence_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    extract: impl FnOnce(T) -> u64,
) -> Option<u64> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_LOCAL_METADATA_BYTES {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let parsed: T = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let sequence = extract(parsed);
    (sequence > 0).then_some(sequence)
}

pub(super) fn resolve_release_sequence(
    compile_time: Option<u64>,
    exe_path: Option<&Path>,
) -> Option<u64> {
    if let Some(sequence) = compile_time.filter(|&value| value > 0) {
        return Some(sequence);
    }
    let directory = exe_path?.parent()?;
    if let Some(sequence) = read_sequence_json::<ReleaseManifestSequence>(
        &directory.join("NxTools.release.json"),
        |manifest| manifest.release_sequence,
    ) {
        return Some(sequence);
    }
    let is_protected_service_dir = directory
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("service"));
    if is_protected_service_dir {
        let state_path = directory
            .parent()?
            .join("Updater")
            .join("Releases")
            .join("state.json");
        return read_sequence_json::<UpdaterStateSequence>(&state_path, |state| state.sequence);
    }
    None
}

fn validate_https_url(raw: &str) -> Result<(), UpdateFailure> {
    let url = reqwest::Url::parse(raw).map_err(|_| UpdateFailure::InvalidRelease)?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(UpdateFailure::InvalidRelease);
    }
    Ok(())
}

pub(super) fn verification_asset_url<'a>(
    current: &str,
    local_sequence: Option<u64>,
    release: &'a Release,
) -> Result<Option<&'a str>, UpdateFailure> {
    if release.draft || release.prerelease {
        return Err(UpdateFailure::InvalidRelease);
    }
    let current_version = parse_version(current).ok_or(UpdateFailure::InvalidRelease)?;
    let latest_version = parse_version(&release.tag_name).ok_or(UpdateFailure::InvalidRelease)?;
    if current_version != latest_version || local_sequence.filter(|&value| value > 0).is_none() {
        return Ok(None);
    }
    let mut matches = release
        .assets
        .iter()
        .filter(|asset| asset.name == VERIFICATION_ASSET);
    let Some(asset) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(UpdateFailure::InvalidRelease);
    }
    validate_https_url(&asset.browser_download_url)?;
    Ok(Some(asset.browser_download_url.as_str()))
}

pub(super) fn parse_verification(body: &[u8]) -> Result<ReleaseVerification, UpdateFailure> {
    let text = std::str::from_utf8(body).map_err(|_| UpdateFailure::InvalidRelease)?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| UpdateFailure::InvalidRelease)
}

fn installer_idempotency_key(
    version: [u32; 3],
    refresh_sequence: Option<u64>,
) -> Result<Uuid, UpdateFailure> {
    let mut key = [0u8; 16];
    if let Some(sequence) = refresh_sequence {
        key[..2].copy_from_slice(b"NS");
        for (index, part) in version.into_iter().enumerate() {
            let value = u16::try_from(part).map_err(|_| UpdateFailure::InvalidRelease)?;
            key[2 + index * 2..4 + index * 2].copy_from_slice(&value.to_be_bytes());
        }
        key[8..16].copy_from_slice(&sequence.to_be_bytes());
    } else {
        key[..4].copy_from_slice(b"NXUP");
        for (index, part) in version.into_iter().enumerate() {
            key[4 + index * 4..8 + index * 4].copy_from_slice(&part.to_be_bytes());
        }
    }
    Ok(Uuid::from_bytes(key))
}

pub(super) fn checked_release(
    current: &str,
    local_sequence: Option<u64>,
    target: &str,
    release: Release,
    verification: Option<ReleaseVerification>,
) -> Result<ReleaseCheck, UpdateFailure> {
    if release.draft || release.prerelease {
        return Err(UpdateFailure::InvalidRelease);
    }
    let current_version = parse_version(current).ok_or(UpdateFailure::InvalidRelease)?;
    let latest_version = parse_version(&release.tag_name).ok_or(UpdateFailure::InvalidRelease)?;
    let local_sequence = local_sequence.filter(|&value| value > 0);
    let (status, remote_sequence, refresh_sequence) = match current_version.cmp(&latest_version) {
        Ordering::Less => (UpdateStatus::Newer, None, None),
        Ordering::Greater => (UpdateStatus::Current, None, None),
        Ordering::Equal => match (local_sequence, verification) {
            (Some(local_seq), Some(verification)) => {
                let verified_version =
                    parse_version(&verification.version).ok_or(UpdateFailure::InvalidRelease)?;
                if verified_version != latest_version || verification.release_sequence == 0 {
                    return Err(UpdateFailure::InvalidRelease);
                }
                let remote_seq = verification.release_sequence;
                if remote_seq > local_seq {
                    (UpdateStatus::Newer, Some(remote_seq), Some(remote_seq))
                } else {
                    (UpdateStatus::Current, Some(remote_seq), None)
                }
            }
            _ => (UpdateStatus::Current, None, None),
        },
    };
    if !matches!(status, UpdateStatus::Newer) {
        return Ok(ReleaseCheck::status_with_sequence(status, remote_sequence));
    }
    if target != "x86_64-pc-windows-msvc" {
        return Err(UpdateFailure::InstallerUnavailable);
    }
    let version = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name);
    let asset_name = format!("NxTools.Next-setup-{version}.exe");
    let mut matches = release
        .assets
        .into_iter()
        .filter(|asset| asset.name == asset_name);
    let asset = matches.next().ok_or(UpdateFailure::InstallerUnavailable)?;
    if matches.next().is_some() {
        return Err(UpdateFailure::InstallerUnavailable);
    }
    validate_https_url(&asset.browser_download_url)?;
    let file_name = match refresh_sequence {
        Some(sequence) => format!("NxTools.Next-setup-{version}-r{sequence}.exe"),
        None => asset.name,
    };
    // Stable release identity reuses durable engine idempotency across dialog reopen.
    let key = installer_idempotency_key(latest_version, refresh_sequence)?;
    Ok(ReleaseCheck {
        status,
        remote_sequence,
        installer: Some(Installer {
            name: file_name,
            url: asset.browser_download_url,
            size: (asset.size > 0).then_some(asset.size),
            key,
        }),
    })
}

impl About {
    pub(super) fn observe_close(view: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let owner = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = owner.update(cx, |view, _| view.retire_update());
            true
        });
    }

    pub(super) fn retire_update(&mut self) {
        self.closed = true;
        self.update_request = None;
        self.update_task = None;
    }

    pub(super) fn receive_update(
        &mut self,
        id: Uuid,
        started: Instant,
        result: ReleaseCheck,
        cx: &mut Context<Self>,
    ) {
        if self.closed || self.update_request != Some(id) {
            return;
        }
        self.update = result.status;
        let Some(installer) = result.installer else {
            self.update_request = None;
            cx.notify();
            return;
        };
        self.update = UpdateStatus::Submitting;
        let owner = cx.entity().downgrade();
        let downloads = self.downloads.clone();
        cx.defer(move |cx| {
            if !owner.update(cx, |view, _| !view.closed && view.update_request == Some(id)).unwrap_or(false) {
                return;
            }
            info!(event = "desktop.about.download.start", correlation_id = %id);
            let outcome = downloads.and_then(|downloads| {
                downloads.update(cx, |downloads, cx| {
                    downloads.submit_installer_download(installer.url, installer.name, installer.size, installer.key, cx)
                }).ok()
            }).unwrap_or_else(|| Err("download_owner_unavailable".into()));
            let accepted = outcome.is_ok();
            info!(event = "desktop.about.download.finished", correlation_id = %id, elapsed_ms = started.elapsed().as_millis() as u64, outcome = if accepted { "accepted" } else { "rejected" }, task_id = ?outcome.as_ref().ok().map(|task| task.as_uuid()));
            let _ = owner.update(cx, |view, cx| {
                if !view.closed && view.update_request == Some(id) {
                    view.update_request = None;
                    view.update = if accepted { UpdateStatus::Queued } else { UpdateStatus::Failed(UpdateFailure::Download) };
                    cx.notify();
                }
            });
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        serde_json::from_value(serde_json::json!({
            "tag_name":"v0.7.10",
            "assets":[
                {"name":"NxTools.Next-0.7.10.zip","browser_download_url":"https://example.invalid/portable.zip","size":12},
                {"name":"NxTools.Next-setup-0.7.10.exe","browser_download_url":"https://example.invalid/setup.exe","size":24}
            ]
        })).expect("release fixture")
    }

    fn release_with_verification(tag: &str, version: &str) -> Release {
        serde_json::from_value(serde_json::json!({
            "tag_name": tag,
            "assets": [
                {"name": format!("NxTools.Next-setup-{version}.exe"), "browser_download_url": format!("https://example.invalid/setup-{version}.exe"), "size": 48},
                {"name": "release-verification.json", "browser_download_url": format!("https://example.invalid/{tag}/release-verification.json"), "size": 128}
            ]
        }))
        .expect("release with verification fixture")
    }

    #[test]
    fn about_update_selects_only_the_supported_newer_installer() {
        let check = checked_release("0.7.9", None, "x86_64-pc-windows-msvc", release(), None)
            .expect("newer installer");
        assert!(matches!(check.status, UpdateStatus::Newer));
        let installer = check.installer.expect("installer");
        assert_eq!(installer.name, "NxTools.Next-setup-0.7.10.exe");
        assert_eq!(installer.url, "https://example.invalid/setup.exe");
        assert_eq!(installer.size, Some(24));
        let again = checked_release("0.7.9", None, "x86_64-pc-windows-msvc", release(), None)
            .expect("same release");
        assert_eq!(installer.key, again.installer.expect("same installer").key);
        let current = checked_release("0.7.10", None, "x86_64-pc-windows-msvc", release(), None)
            .expect("current");
        assert!(matches!(current.status, UpdateStatus::Current));
        assert!(current.installer.is_none());
    }

    #[test]
    fn about_update_reports_missing_ambiguous_and_invalid_installers() {
        for mode in 0..5 {
            let mut input = release();
            match mode {
                0 => input.assets.clear(),
                1 => input.assets.push(ReleaseAsset {
                    name: input.assets[1].name.clone(),
                    browser_download_url: input.assets[1].browser_download_url.clone(),
                    size: 24,
                }),
                2 => input.assets[1].browser_download_url = "file:///C:/setup.exe".into(),
                3 => input.tag_name = "nightly".into(),
                _ => input.prerelease = true,
            }
            assert!(checked_release("0.7.9", None, "x86_64-pc-windows-msvc", input, None).is_err());
        }
        assert!(matches!(
            checked_release("0.7.9", None, "aarch64-pc-windows-msvc", release(), None),
            Err(UpdateFailure::InstallerUnavailable)
        ));
    }

    #[test]
    fn about_update_compares_release_sequence_on_equal_version() {
        let v144 = ReleaseVerification {
            version: "0.7.6".into(),
            release_sequence: 144,
        };
        let v145 = ReleaseVerification {
            version: "0.7.6".into(),
            release_sequence: 145,
        };

        let newer = checked_release(
            "0.7.6",
            Some(136),
            "x86_64-pc-windows-msvc",
            release_with_verification("v0.7.6", "0.7.6"),
            Some(v144.clone()),
        )
        .expect("same-version higher sequence");
        assert!(matches!(newer.status, UpdateStatus::Newer));
        assert_eq!(newer.remote_sequence, Some(144));
        let installer = newer.installer.expect("refresh installer");
        assert_eq!(installer.name, "NxTools.Next-setup-0.7.6-r144.exe");
        assert_eq!(installer.url, "https://example.invalid/setup-0.7.6.exe");
        assert_eq!(installer.size, Some(48));

        let again = checked_release(
            "0.7.6",
            Some(136),
            "x86_64-pc-windows-msvc",
            release_with_verification("v0.7.6", "0.7.6"),
            Some(v144.clone()),
        )
        .expect("same refresh sequence");
        assert_eq!(installer.key, again.installer.expect("same key").key);

        let version_bump = checked_release(
            "0.7.5",
            Some(135),
            "x86_64-pc-windows-msvc",
            release_with_verification("v0.7.6", "0.7.6"),
            None,
        )
        .expect("version bump");
        let bump_installer = version_bump.installer.expect("version bump installer");
        assert_eq!(bump_installer.name, "NxTools.Next-setup-0.7.6.exe");
        assert_ne!(installer.key, bump_installer.key);

        let next_refresh = checked_release(
            "0.7.6",
            Some(144),
            "x86_64-pc-windows-msvc",
            release_with_verification("v0.7.6", "0.7.6"),
            Some(v145),
        )
        .expect("next refresh sequence");
        let next_installer = next_refresh.installer.expect("r145 installer");
        assert_eq!(next_installer.name, "NxTools.Next-setup-0.7.6-r145.exe");
        assert_ne!(installer.key, next_installer.key);

        for local in [144, 145] {
            let current = checked_release(
                "0.7.6",
                Some(local),
                "x86_64-pc-windows-msvc",
                release_with_verification("v0.7.6", "0.7.6"),
                Some(v144.clone()),
            )
            .expect("same or newer local sequence must never downgrade");
            assert!(matches!(current.status, UpdateStatus::Current));
            assert_eq!(current.remote_sequence, Some(144));
            assert!(current.installer.is_none());
        }

        let dev_build = checked_release(
            "0.7.6",
            None,
            "x86_64-pc-windows-msvc",
            release_with_verification("v0.7.6", "0.7.6"),
            Some(v144.clone()),
        )
        .expect("unpackaged dev build without local sequence");
        assert!(matches!(dev_build.status, UpdateStatus::Current));
        assert!(dev_build.installer.is_none());

        let missing_verification = checked_release(
            "0.7.6",
            Some(136),
            "x86_64-pc-windows-msvc",
            release_with_verification("v0.7.6", "0.7.6"),
            None,
        )
        .expect("release without verification falls back cleanly");
        assert!(matches!(missing_verification.status, UpdateStatus::Current));
        assert!(missing_verification.installer.is_none());

        let higher_local_version = checked_release(
            "0.7.7",
            Some(1),
            "x86_64-pc-windows-msvc",
            release_with_verification("v0.7.6", "0.7.6"),
            Some(v144),
        )
        .expect("higher local version must never downgrade even with lower sequence");
        assert!(matches!(higher_local_version.status, UpdateStatus::Current));
        assert!(higher_local_version.installer.is_none());
    }

    #[test]
    fn about_update_rejects_invalid_verification_metadata() {
        let valid = release_with_verification("v0.7.6", "0.7.6");
        assert_eq!(
            verification_asset_url("0.7.6", Some(136), &valid).expect("equal version"),
            Some("https://example.invalid/v0.7.6/release-verification.json")
        );
        assert_eq!(
            verification_asset_url("0.7.5", Some(136), &valid).expect("version bump skips fetch"),
            None
        );
        assert_eq!(
            verification_asset_url("0.7.7", Some(136), &valid).expect("older remote skips fetch"),
            None
        );
        assert_eq!(
            verification_asset_url("0.7.6", None, &valid).expect("dev build skips fetch"),
            None
        );
        assert_eq!(
            verification_asset_url("0.7.6", Some(0), &valid).expect("zero sequence skips fetch"),
            None
        );
        assert_eq!(
            verification_asset_url("0.7.10", Some(136), &release()).expect("absent asset"),
            None
        );

        let mut duplicate = release_with_verification("v0.7.6", "0.7.6");
        duplicate.assets.push(ReleaseAsset {
            name: VERIFICATION_ASSET.into(),
            browser_download_url: "https://example.invalid/dup/release-verification.json".into(),
            size: 64,
        });
        assert!(matches!(
            verification_asset_url("0.7.6", Some(136), &duplicate),
            Err(UpdateFailure::InvalidRelease)
        ));

        for bad_url in [
            "http://example.invalid/release-verification.json",
            "file:///C:/release-verification.json",
            "https://user@example.invalid/release-verification.json",
        ] {
            let mut input = release_with_verification("v0.7.6", "0.7.6");
            input.assets[1].browser_download_url = bad_url.into();
            assert!(matches!(
                verification_asset_url("0.7.6", Some(136), &input),
                Err(UpdateFailure::InvalidRelease)
            ));
        }

        let bom_payload = "\u{feff}{\"version\":\"0.7.6\",\"release_sequence\":144,\"source_commit\":\"1e04041\"}";
        assert_eq!(
            parse_verification(bom_payload.as_bytes()).expect("BOM-prefixed verification JSON"),
            ReleaseVerification {
                version: "0.7.6".into(),
                release_sequence: 144,
            }
        );
        assert!(matches!(
            parse_verification(b"{not-json"),
            Err(UpdateFailure::InvalidRelease)
        ));

        for bad in [
            ReleaseVerification {
                version: "0.7.5".into(),
                release_sequence: 144,
            },
            ReleaseVerification {
                version: "nightly".into(),
                release_sequence: 144,
            },
            ReleaseVerification {
                version: "0.7.6".into(),
                release_sequence: 0,
            },
        ] {
            assert!(matches!(
                checked_release(
                    "0.7.6",
                    Some(136),
                    "x86_64-pc-windows-msvc",
                    release_with_verification("v0.7.6", "0.7.6"),
                    Some(bad),
                ),
                Err(UpdateFailure::InvalidRelease)
            ));
        }
    }

    #[test]
    fn about_update_resolves_local_release_sequence_priority_and_fallbacks() {
        let root = tempfile::tempdir().expect("sequence fixture root");
        let packaged = root.path().join("packaged");
        fs::create_dir_all(&packaged).expect("packaged dir");
        let packaged_exe = packaged.join("NxTools.exe");
        fs::write(
            packaged.join("NxTools.release.json"),
            "\u{feff}{\"release_sequence\":143}",
        )
        .expect("write sibling release manifest");

        assert_eq!(
            resolve_release_sequence(Some(200), Some(&packaged_exe)),
            Some(200),
            "compile-time sequence takes precedence"
        );
        assert_eq!(
            resolve_release_sequence(None, Some(&packaged_exe)),
            Some(143),
            "sibling NxTools.release.json fallback"
        );
        assert_eq!(
            resolve_release_sequence(Some(0), Some(&packaged_exe)),
            Some(143),
            "zero compile-time sequence is ignored"
        );

        let protected = root.path().join("ProgramDataRoot");
        let service_dir = protected.join("Service");
        let releases_dir = protected.join("Updater").join("Releases");
        fs::create_dir_all(&service_dir).expect("service dir");
        fs::create_dir_all(&releases_dir).expect("releases dir");
        fs::write(
            releases_dir.join("state.json"),
            "{\"Sequence\":144,\"ReleaseId\":\"id\"}",
        )
        .expect("write updater state");
        assert_eq!(
            resolve_release_sequence(None, Some(&service_dir.join("NxTools.exe"))),
            Some(144),
            "protected Service dir falls back to Updater/Releases/state.json"
        );

        let other_dir = protected.join("Debug");
        fs::create_dir_all(&other_dir).expect("other dir");
        assert_eq!(
            resolve_release_sequence(None, Some(&other_dir.join("nxtools-desktop.exe"))),
            None,
            "non-Service dir does not read sibling Updater state"
        );

        fs::write(
            packaged.join("NxTools.release.json"),
            "{\"release_sequence\":0}",
        )
        .expect("write zero sequence");
        assert_eq!(resolve_release_sequence(None, Some(&packaged_exe)), None);
    }

    fn application(
        cx: &mut gpui_kit::TestAppContext,
    ) -> (
        Entity<crate::downloads::DownloadApplication>,
        tempfile::TempDir,
        nxtools_download::DownloadEngine,
    ) {
        let root = tempfile::tempdir().expect("owned update download directory");
        let database = root.path().join("downloads.sqlite3");
        {
            let store =
                nxtools_download::SqliteDownloadStore::open(&database).expect("fixture store");
            store
                .set_queue_running("default", false)
                .expect("pause fixture queue before admission");
        }
        let engine = nxtools_download::DownloadEngine::open(&database).expect("owned engine");
        let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
        let notifications =
            cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
        let mut config = nxtools_core::AppConfig::default();
        config.download.automatic_categories_enabled = false;
        config.download.show_progress_window = false;
        config.download.show_completion_window = false;
        let application = cx.update(|cx| {
            cx.new(|cx| {
                crate::downloads::DownloadApplication::new(
                    engine.clone(),
                    std::rc::Rc::new(platform),
                    notifications,
                    crate::downloads::DownloadRuntimeContext {
                        fallback_default_directory: root.path().to_path_buf(),
                        config,
                        config_path: root.path().join("config.json"),
                        log_directory: root.path().to_path_buf(),
                        database_path: database,
                        ffmpeg_install_directory: root.path().join("ffmpeg"),
                    },
                    cx,
                )
            })
        });
        (application, root, engine)
    }

    #[gpui_kit::test]
    fn about_update_defers_real_engine_submission_and_deduplicates_repeated_checks(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (downloads, root, engine) = application(cx);
        let about = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = About::new(Uuid::new_v4(), cx);
                view.downloads = Some(downloads.downgrade());
                view
            })
        });
        for count in 0..2 {
            cx.update(|cx| {
                about.update(cx, |view, cx| {
                    let id = Uuid::new_v4();
                    view.update_request = Some(id);
                    view.receive_update(
                        id,
                        Instant::now(),
                        checked_release("0.7.9", None, "x86_64-pc-windows-msvc", release(), None)
                            .expect("release"),
                        cx,
                    );
                    assert!(matches!(view.update, UpdateStatus::Submitting));
                    assert_eq!(
                        downloads.read(cx).tasks().len(),
                        count.min(1),
                        "no cross-owner submission during the leased About callback"
                    );
                })
            });
            cx.run_until_parked();
            cx.read(|cx| {
                assert!(matches!(about.read(cx).update, UpdateStatus::Queued));
                let tasks = downloads.read(cx).tasks();
                assert_eq!(tasks.len(), 1);
                let task = engine
                    .task(tasks[0].task.id())
                    .expect("durable task lookup")
                    .expect("accepted task");
                assert!(
                    task.queue_eligible,
                    "StartNow remains eligible in the intentionally paused fixture queue"
                );
                assert_eq!(
                    task.task.request().source_url,
                    "https://example.invalid/setup.exe"
                );
                assert_eq!(
                    task.task.request().file_name.as_deref(),
                    Some("NxTools.Next-setup-0.7.10.exe")
                );
                assert_eq!(task.task.request().save_directory, root.path());
                assert_eq!(task.task.request().connection_limit, Some(16));
                assert_eq!(task.task.request().expected_total_bytes, Some(24));
            });
        }
        drop(about);
        drop(downloads);
        drop(engine);
        cx.update(|_| {});
        cx.run_until_parked();
        root.close()
            .expect("release owned fixture database and files");
    }

    #[gpui_kit::test]
    fn about_update_retires_stale_closed_and_unavailable_download_owners(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (downloads, root, engine) = application(cx);
        let about = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = About::new(Uuid::new_v4(), cx);
                view.downloads = Some(downloads.downgrade());
                view
            })
        });
        cx.update(|cx| {
            about.update(cx, |view, cx| {
                view.update_request = Some(Uuid::new_v4());
                view.receive_update(
                    Uuid::new_v4(),
                    Instant::now(),
                    checked_release("0.7.9", None, "x86_64-pc-windows-msvc", release(), None)
                        .expect("stale release"),
                    cx,
                );
                assert!(matches!(view.update, UpdateStatus::Idle));
                let id = view.update_request.expect("current request");
                view.receive_update(
                    id,
                    Instant::now(),
                    checked_release("0.7.9", None, "x86_64-pc-windows-msvc", release(), None)
                        .expect("current release"),
                    cx,
                );
                view.retire_update();
            })
        });
        cx.run_until_parked();
        assert!(cx.read(|cx| downloads.read(cx).tasks().is_empty()));
        cx.update(|cx| {
            about.update(cx, |view, cx| {
                let id = Uuid::new_v4();
                view.update_request = Some(id);
                view.receive_update(
                    id,
                    Instant::now(),
                    checked_release("0.7.9", None, "x86_64-pc-windows-msvc", release(), None)
                        .expect("late release"),
                    cx,
                );
                assert!(view.closed);
            })
        });
        assert!(cx.read(|cx| downloads.read(cx).tasks().is_empty()));
        let unavailable = cx.update(|cx| cx.new(|cx| About::new(Uuid::new_v4(), cx)));
        cx.update(|cx| {
            unavailable.update(cx, |view, cx| {
                let id = Uuid::new_v4();
                view.update_request = Some(id);
                view.receive_update(
                    id,
                    Instant::now(),
                    checked_release("0.7.9", None, "x86_64-pc-windows-msvc", release(), None)
                        .expect("release"),
                    cx,
                );
            })
        });
        cx.run_until_parked();
        assert!(cx.read(|cx| matches!(
            unavailable.read(cx).update,
            UpdateStatus::Failed(UpdateFailure::Download)
        )));
        drop(unavailable);
        drop(about);
        drop(downloads);
        drop(engine);
        cx.update(|_| {});
        cx.run_until_parked();
        root.close()
            .expect("release owned fixture database and files");
    }

    #[gpui_kit::test]
    fn about_update_caption_close_keeps_main_and_accepted_download(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use std::{cell::RefCell, rc::Rc};
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        cx.update(|cx| {
            let mut facts = crate::ui::material::UiMaterialCapabilities::default();
            facts.connected();
            assert!(facts.apply(
                nxtools_protocol::window_material::SystemMaterialCapabilitiesChanged {
                    correlation_id: Uuid::new_v4(),
                    session_id: Uuid::new_v4(),
                    revision: 1,
                    supported: true,
                    transparency_enabled: true,
                    high_contrast: false,
                    energy_saver: false,
                    remote_session: false,
                    native_error_code: 0,
                    system_backdrop: true,
                    rounded_corners: true,
                }
            ));
            cx.set_global(facts);
        });
        let (downloads, root, engine) = application(cx);
        let (platform, endpoint) = nxtools_ipc::platform_bridge(64);
        endpoint.set_connected_for_contract_test(true);
        let platform = Rc::new(platform);
        let center = cx.new(|_| crate::notifications::NotificationCenter::default());
        let slot = Rc::new(RefCell::new(None));
        let captured = slot.clone();
        let download_owner = downloads.downgrade();
        let main_handle = {
            let (_, surface) = cx.add_window_view(move |window, cx| {
                let main = cx.new(|cx| {
                    let mut view = MainWindow::new(
                        gpui_kit::WeakEntity::<crate::clipboard::ClipboardApplication>::new_invalid(),
                        gpui_kit::WeakEntity::<crate::quick_launch::QuickLaunchApplication>::new_invalid(),
                        download_owner,
                        crate::main_window::MainWindowShellContext {
                            settings: None,
                            platform: Some(platform),
                            system_settings: Rc::new(RefCell::new(nxtools_core::SystemSettings::default())),
                        },
                        center,
                        window,
                        cx,
                    );
                    view.native_window_handle = 777;
                    view
                });
                *captured.borrow_mut() = Some(main.clone());
                Root::new(main, window, cx)
            });
            surface.simulate_resize(size(px(920.), px(480.)));
            surface.update(|window, _| window.window_handle())
        };
        let main = slot.borrow_mut().take().expect("main owner");
        for (index, accepted_before_close) in [true, false].into_iter().enumerate() {
            let about_handle = cx.update(|cx| {
                main.update(cx, |main, cx| {
                    main.open_about(cx);
                    let handle = main.about_window.expect("hidden About opened");
                    crate::ui::material::runtime::set_test_window_handle(
                        handle,
                        4242 + index as i64,
                        cx,
                    );
                    handle
                })
            });
            cx.run_until_parked();
            let (id, command) = super::super::tests::material_about_next(&endpoint);
            super::super::tests::material_about_result(cx, &endpoint, id, command, true);
            cx.read(|cx| {
                assert_eq!(main.read(cx).about_window, Some(about_handle));
                assert!(crate::ui::material::runtime::receipt(about_handle, cx).is_some());
            });
            let about = cx.update(|cx| {
                about_handle
                    .update(cx, |_, window, cx| {
                        window
                            .root::<Root>()
                            .flatten()
                            .expect("About Root")
                            .read(cx)
                            .view()
                            .clone()
                            .downcast::<About>()
                            .expect("original About view")
                    })
                    .expect("About window")
            });
            about.update(cx, |about, cx| {
                let id = Uuid::new_v4();
                about.update_request = Some(id);
                about.receive_update(
                    id,
                    Instant::now(),
                    checked_release("0.7.9", None, "x86_64-pc-windows-msvc", release(), None)
                        .expect("newer release"),
                    cx,
                );
            });
            if accepted_before_close {
                cx.run_until_parked();
                assert!(matches!(
                    about.read_with(cx, |view, _| view.update),
                    UpdateStatus::Queued
                ));
            }
            {
                let mut surface = gpui_kit::VisualTestContext::from_window(about_handle, cx);
                surface.simulate_resize(size(px(420.), px(480.)));
                surface.refresh().expect("About caption");
                let close = surface.update(|window, _| {
                    gpui_kit::base::test_support::snapshots(window)
                        .iter()
                        .find(|node| {
                            node.label() == Some("关闭")
                                && node.role() == Some(gpui_kit::Role::Button)
                        })
                        .expect("actual About Close button")
                        .bounds()
                });
                surface.simulate_click(close.center(), gpui_kit::Modifiers::default());
                surface.run_until_parked();
            }
            cx.run_until_parked();
            cx.read(|cx| {
                assert!(!cx.windows().contains(&about_handle), "only About closes");
                assert!(
                    cx.windows().contains(&main_handle),
                    "main window survives About close"
                );
                assert!(about.read(cx).closed && about.read(cx).update_request.is_none());
                assert_eq!(
                    downloads.read(cx).tasks().len(),
                    1,
                    "accepted installer remains in downloader"
                );
                assert!(
                    engine
                        .task(downloads.read(cx).tasks()[0].task.id())
                        .expect("task read")
                        .is_some()
                );
            });
            main.update(cx, |_, cx| cx.notify());
            let mut surface = gpui_kit::VisualTestContext::from_window(main_handle, cx);
            surface.refresh().expect("main remains renderable");
            while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
                assert!(
                    !matches!(
                        envelope.message,
                        nxtools_protocol::Message::PlatformCommand(
                            nxtools_protocol::PlatformCommand::SetWindowVisibility(
                                nxtools_protocol::SetWindowVisibilityCommand {
                                    window_handle: 777,
                                    visible: false
                                }
                            )
                        )
                    ),
                    "About caption must never hide the main window"
                );
            }
        }
        cx.update(|cx| {
            main_handle
                .update(cx, |_, window, _| window.remove_window())
                .expect("release main fixture");
        });
        drop(main);
        let download_probe = downloads.downgrade();
        drop(downloads);
        drop(engine);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(
            download_probe.upgrade().is_none(),
            "fixture releases downloader ownership"
        );
        root.close().expect("release owned About download fixture");
    }

    #[gpui_kit::test]
    fn about_update_admits_same_version_sequence_refresh_without_colliding_with_earlier_download(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (downloads, root, engine) = application(cx);
        let about = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = About::new(Uuid::new_v4(), cx);
                view.downloads = Some(downloads.downgrade());
                view
            })
        });
        let submit =
            |about: &Entity<About>, check: ReleaseCheck, cx: &mut gpui_kit::TestAppContext| {
                cx.update(|cx| {
                    about.update(cx, |view, cx| {
                        let id = Uuid::new_v4();
                        view.update_request = Some(id);
                        view.receive_update(id, Instant::now(), check, cx);
                    });
                });
                cx.run_until_parked();
            };

        // 1) Original version bump (0.7.5 -> v0.7.6) downloads NxTools.Next-setup-0.7.6.exe.
        submit(
            &about,
            checked_release(
                "0.7.5",
                Some(135),
                "x86_64-pc-windows-msvc",
                release_with_verification("v0.7.6", "0.7.6"),
                None,
            )
            .expect("initial 0.7.6"),
            cx,
        );
        // 2) Same-version refresh (#136 -> #144) uses the same browser_download_url,
        //    but distinct saved file name and idempotency key so a fresh task is admitted.
        for _ in 0..2 {
            submit(
                &about,
                checked_release(
                    "0.7.6",
                    Some(136),
                    "x86_64-pc-windows-msvc",
                    release_with_verification("v0.7.6", "0.7.6"),
                    Some(ReleaseVerification {
                        version: "0.7.6".into(),
                        release_sequence: 144,
                    }),
                )
                .expect("refresh r144"),
                cx,
            );
        }
        // 3) Another same-version refresh (#144 -> #145) admits a third distinct task.
        submit(
            &about,
            checked_release(
                "0.7.6",
                Some(144),
                "x86_64-pc-windows-msvc",
                release_with_verification("v0.7.6", "0.7.6"),
                Some(ReleaseVerification {
                    version: "0.7.6".into(),
                    release_sequence: 145,
                }),
            )
            .expect("refresh r145"),
            cx,
        );

        cx.read(|cx| {
            assert!(matches!(about.read(cx).update, UpdateStatus::Queued));
            let mut names: Vec<_> = downloads
                .read(cx)
                .tasks()
                .iter()
                .map(|entry| {
                    assert_eq!(
                        entry.task.request().source_url,
                        "https://example.invalid/setup-0.7.6.exe"
                    );
                    entry
                        .task
                        .request()
                        .file_name
                        .clone()
                        .expect("installer filename")
                })
                .collect();
            names.sort();
            assert_eq!(
                names,
                vec![
                    "NxTools.Next-setup-0.7.6-r144.exe",
                    "NxTools.Next-setup-0.7.6-r145.exe",
                    "NxTools.Next-setup-0.7.6.exe",
                ]
            );
        });

        drop(about);
        drop(downloads);
        drop(engine);
        cx.update(|_| {});
        cx.run_until_parked();
        root.close()
            .expect("release owned sequence refresh download fixture");
    }
}
