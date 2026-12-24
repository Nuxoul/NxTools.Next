//! Cached recent-modified view; never opens a file or materializes the complete mapped base.
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

use nxtools_finder::{FileQuery, search_char_mask};
use nxtools_protocol::{IndexSearchItem, IndexSearchRequest, IndexSettings};
use rayon::prelude::*;

use crate::mft::{MftEntryRef, MftIdentity, MftSnapshot};

const PER_FOLDER: usize = 2;
const PER_PROJECT: usize = 3;
const MAX_DEPTH: usize = 128;
const MAX_PATH_BYTES: usize = 32_768;
const MARKER_CACHE_BYTES: usize = 1024 * 1024;
const MARKER_CACHE_ROOTS: usize = 4096;
const MAX_OVERFLOW_CLASSIFIER_WORK: usize = 1_000_000;
const MARKERS: [&str; 4] = [
    "CACHEDIR.TAG",
    "CMakeCache.txt",
    "build.ninja",
    "pyvenv.cfg",
];

fn superseded(snapshot: &MftSnapshot, identity: Option<MftIdentity>) -> bool {
    identity.is_some_and(|id| {
        snapshot.overlay.deleted.contains(&id.file_reference)
            || snapshot
                .overlay
                .replacements
                .contains_key(&id.file_reference)
    })
}

/// One item per row, so callers can meter the walk; `Some` is the folder key of a visible marker
/// file. Names equal up to ASCII case share one mask, which rejects other rows undecoded.
fn marker_folders(snapshot: &MftSnapshot) -> impl Iterator<Item = Option<String>> {
    let masks = MARKERS.map(search_char_mask);
    let base = (0..snapshot.base_len()).map(move |row| {
        if snapshot
            .base_name_mask(row)
            .is_some_and(|mask| !masks.contains(&mask))
            || !marker(snapshot.base_name(row)?)
        {
            return None;
        }
        let entry = snapshot.base_entry(row)?;
        if superseded(snapshot, entry.identity) {
            return None;
        }
        marker_folder(entry)
    });
    let changed = snapshot
        .overlay
        .replacements
        .iter()
        .map(move |(reference, entry)| {
            if !marker(&entry.name) || snapshot.overlay.deleted.contains(reference) {
                return None;
            }
            marker_folder(entry.as_ref().as_ref())
        });
    base.chain(changed)
}

fn marker_folder(entry: MftEntryRef<'_>) -> Option<String> {
    if entry.is_directory {
        return None;
    }
    normalized(entry.path).map(|path| folder(&path).to_owned())
}

fn marker(name: &str) -> bool {
    MARKERS
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

fn noise(name: &str) -> bool {
    if name.is_empty() || name.starts_with("~$") || name.ends_with('~') {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    if [".ninja_log", ".ninja_deps", ".ds_store"].contains(&lower.as_str()) {
        return true;
    }
    let ext = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    [
        "tmp",
        "temp",
        "lock",
        "lck",
        "swp",
        "swo",
        "crdownload",
        "part",
        "partial",
        "download",
        "opdownload",
        "!ut",
        "obj",
        "o",
        "pdb",
        "ilk",
        "idb",
        "iobj",
        "ipdb",
        "pch",
        "ipch",
        "tlog",
        "lastbuildstate",
        "pyc",
        "class",
    ]
    .contains(&ext)
        || ["-wal", "-shm", "-journal"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
}

fn normalized(path: &str) -> Option<String> {
    if path.len() > MAX_PATH_BYTES {
        return None;
    }
    let path = path.replace('/', "\\").to_ascii_lowercase();
    let components = path.split('\\').filter(|part| !part.is_empty()).count();
    (components <= MAX_DEPTH).then_some(path)
}

fn folder(path: &str) -> &str {
    path.rsplit_once('\\')
        .map(|(parent, _)| parent)
        .unwrap_or("")
}

fn inside_output(parent: &str, roots: &HashSet<String>) -> bool {
    let mut ancestor = parent;
    for _ in 0..MAX_DEPTH {
        if roots.contains(ancestor) {
            return true;
        }
        let Some((next, _)) = ancestor.rsplit_once('\\') else {
            break;
        };
        ancestor = next;
    }
    false
}
fn project(parent: &str) -> String {
    let parts = parent
        .split('\\')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    // UNC server/share is the volume, not a project. Users/name/known-folder is a container.
    let root = if parent.starts_with("\\\\") { 2 } else { 1 };
    let profile = parts.get(root).is_some_and(|part| *part == "users");
    let known = parts.get(root + 2).is_some_and(|part| {
        [
            "desktop",
            "documents",
            "downloads",
            "pictures",
            "music",
            "videos",
            "onedrive",
        ]
        .contains(part)
    });
    let take = if profile && known {
        root + 4
    } else if profile {
        root + 3
    } else {
        root + 1
    };
    let prefix = if parent.starts_with("\\\\") {
        "\\\\"
    } else {
        ""
    };
    format!("{prefix}{}", parts[..take.min(parts.len())].join("\\"))
}

struct Candidate<'a> {
    entry: MftEntryRef<'a>,
    key: String,
    folder: String,
    project: String,
    time: i64,
}

fn better(left: &Candidate<'_>, right: &Candidate<'_>) -> bool {
    left.time > right.time
        || (left.time == right.time
            && (left.key.as_str(), left.entry.path) < (right.key.as_str(), right.entry.path))
}

// Folder/project/global constraints are nested. Exchange the worst member in the smallest
// saturated set (the candidate's circuit), not a fixed global pre-diversification top window.
// This weighted streaming selection retains at most the requested limit, even for a bulk export.
fn retain<'a>(kept: &mut Vec<Candidate<'a>>, candidate: Candidate<'a>, limit: usize) {
    if let Some(index) = kept.iter().position(|old| old.key == candidate.key) {
        if better(&candidate, &kept[index]) {
            kept[index] = candidate;
        }
        return;
    }
    let folder_full = kept
        .iter()
        .filter(|old| old.folder == candidate.folder)
        .count()
        >= PER_FOLDER;
    let project_full = kept
        .iter()
        .filter(|old| old.project == candidate.project)
        .count()
        >= PER_PROJECT;
    let worst = kept
        .iter()
        .enumerate()
        .filter(|(_, old)| {
            if folder_full {
                old.folder == candidate.folder
            } else if project_full {
                old.project == candidate.project
            } else {
                kept.len() >= limit
            }
        })
        .max_by(|(_, left), (_, right)| {
            if better(left, right) {
                std::cmp::Ordering::Less
            } else if better(right, left) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .map(|(index, _)| index);
    if let Some(worst) = worst {
        if !better(&candidate, &kept[worst]) {
            return;
        }
        kept.swap_remove(worst);
    }
    kept.push(candidate);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClassifierBudgetExceeded;

struct RecentScan<'a> {
    snapshots: Vec<&'a MftSnapshot>,
    settings: &'a IndexSettings,
    query: Option<FileQuery>,
    directory: Option<&'a str>,
    limit: usize,
    now_unix_ms: i64,
    // Once any worker holds `limit` diverse rows, an older row cannot enter the merged result.
    // Starts at 1: unknown, zero and negative times are never recent.
    oldest_useful: AtomicI64,
    output_roots: HashSet<String>,
    marker_overflow: bool,
    overflow_work: AtomicUsize,
    is_current: &'a (dyn Fn() -> bool + Sync),
    stopped: AtomicBool,
}

impl<'a> RecentScan<'a> {
    fn is_running(&self, step: usize) -> bool {
        if step.is_multiple_of(128) && !(self.is_current)() {
            self.stopped.store(true, Ordering::Relaxed);
        }
        !self.stopped.load(Ordering::Relaxed)
    }

    fn base_candidate(&self, snapshot: &'a MftSnapshot, row: usize) -> Option<Candidate<'a>> {
        let fields = snapshot.base_record_fields(row)?;
        let time = self.useful_time(fields.is_directory, fields.modified_at_unix_ms)?;
        if superseded(snapshot, fields.identity)
            || !self.admits_name(snapshot.base_name(row)?, fields.size_bytes, time)
        {
            return None;
        }
        self.classify(snapshot.base_entry(row)?, time)
    }

    fn overlay_candidate(&self, entry: MftEntryRef<'a>) -> Option<Candidate<'a>> {
        let time = self.useful_time(entry.is_directory, entry.modified_at_unix_ms)?;
        if !self.admits_name(entry.name, entry.size_bytes, time) {
            return None;
        }
        self.classify(entry, time)
    }

    fn useful_time(&self, is_directory: bool, modified_at_unix_ms: Option<i64>) -> Option<i64> {
        modified_at_unix_ms.filter(|time| {
            !is_directory
                && *time <= self.now_unix_ms
                && *time >= self.oldest_useful.load(Ordering::Relaxed)
        })
    }

    fn admits_name(&self, name: &str, size_bytes: Option<u64>, time: i64) -> bool {
        self.query
            .as_ref()
            .is_none_or(|query| query.matches_metadata(name, false, size_bytes, Some(time)))
            && !noise(name)
            && self
                .query
                .as_ref()
                .is_none_or(|query| !query.is_name_only() || query.score_name(name).is_some())
    }

    fn classify(&self, entry: MftEntryRef<'a>, time: i64) -> Option<Candidate<'a>> {
        let query = self.query.as_ref();
        if !crate::index_settings_include_path(
            self.settings,
            entry.path,
            query.is_some_and(FileQuery::bypasses_exclusions),
        ) || self
            .directory
            .is_some_and(|directory| !crate::path_is_within(entry.path, directory))
            || query.is_some_and(|query| {
                !query.is_name_only() && query.score(entry.name, entry.path).is_none()
            })
        {
            return None;
        }
        let key = normalized(entry.path)?;
        let parent = folder(&key);
        if parent
            .split('\\')
            .any(|part| ["cmakefiles", "obj"].contains(&part))
            || inside_output(parent, &self.output_roots)
            || (self.marker_overflow && self.inside_uncached_output(parent))
        {
            return None;
        }
        let project = project(parent);
        let folder = parent.to_owned();
        Some(Candidate {
            entry,
            key,
            folder,
            project,
            time,
        })
    }

    // Cache overflow is a performance fallback, never a silent classifier miss. Iterate only
    // cached rows, with cancellation, and allocate no whole-index marker collection. An exhausted
    // budget or a stopped scan discards every candidate, so either answer is safe then.
    fn inside_uncached_output(&self, parent: &str) -> bool {
        for snapshot in &self.snapshots {
            for root in marker_folders(snapshot) {
                let work = self.overflow_work.fetch_add(1, Ordering::Relaxed) + 1;
                if work > MAX_OVERFLOW_CLASSIFIER_WORK {
                    self.stopped.store(true, Ordering::Relaxed);
                }
                if !self.is_running(work)
                    || root.is_some_and(|root| crate::path_is_within(parent, &root))
                {
                    return true;
                }
            }
        }
        false
    }

    fn retain(&self, kept: &mut Vec<Candidate<'a>>, candidate: Candidate<'a>) {
        retain(kept, candidate, self.limit);
        if kept.len() >= self.limit
            && let Some(oldest) = kept.iter().map(|candidate| candidate.time).min()
        {
            self.oldest_useful.fetch_max(oldest, Ordering::Relaxed);
        }
    }
}

pub(crate) fn search_recent_modified(
    snapshots: &[MftSnapshot],
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    now_unix_ms: i64,
    is_current: &(impl Fn() -> bool + Sync),
) -> Result<Option<Vec<IndexSearchItem>>, ClassifierBudgetExceeded> {
    if !is_current() {
        return Ok(None);
    }
    let limit = request.limit.min(crate::MAX_SEARCH_RESULTS);
    if limit == 0 || !request.context.include_files {
        return Ok(Some(Vec::new()));
    }
    let snapshots = snapshots
        .iter()
        .filter(|snapshot| crate::index_settings_volume_enabled(settings, &snapshot.mount_point))
        .collect::<Vec<_>>();
    let mut output_roots = HashSet::<String>::new();
    let mut marker_bytes = 0;
    let mut marker_overflow = false;
    let mut work = 0_usize;
    for snapshot in &snapshots {
        for root in marker_folders(snapshot) {
            work += 1;
            if work.is_multiple_of(128) && !is_current() {
                return Ok(None);
            }
            let Some(root) = root.filter(|root| !output_roots.contains(root)) else {
                continue;
            };
            if output_roots.len() < MARKER_CACHE_ROOTS
                && marker_bytes + root.len() <= MARKER_CACHE_BYTES
            {
                marker_bytes += root.len();
                output_roots.insert(root);
            } else {
                marker_overflow = true;
            }
        }
    }
    let scan = &RecentScan {
        snapshots,
        settings,
        query: (!request.query.trim().is_empty()).then(|| FileQuery::parse(&request.query)),
        directory: request
            .context
            .directory
            .as_deref()
            .filter(|directory| !directory.trim().is_empty()),
        limit,
        now_unix_ms,
        oldest_useful: AtomicI64::new(1),
        output_roots,
        marker_overflow,
        overflow_work: AtomicUsize::new(0),
        is_current,
        stopped: AtomicBool::new(false),
    };
    // `retain` keeps the best set under nested quotas, which does not depend on row order, so
    // partial selections can be merged with the same rule.
    let mut kept = scan
        .snapshots
        .par_iter()
        .flat_map(|&snapshot| {
            (0..snapshot.base_len())
                .into_par_iter()
                .with_min_len(8_192)
                .fold(Vec::new, move |mut kept, row| {
                    if scan.is_running(row)
                        && let Some(candidate) = scan.base_candidate(snapshot, row)
                    {
                        scan.retain(&mut kept, candidate);
                    }
                    kept
                })
        })
        .reduce(Vec::new, |mut left, right| {
            for candidate in right {
                scan.retain(&mut left, candidate);
            }
            left
        });
    for snapshot in &scan.snapshots {
        for (step, (reference, entry)) in snapshot.overlay.replacements.iter().enumerate() {
            if !scan.is_running(step) {
                break;
            }
            if !snapshot.overlay.deleted.contains(reference)
                && let Some(candidate) = scan.overlay_candidate(entry.as_ref().as_ref())
            {
                scan.retain(&mut kept, candidate);
            }
        }
    }
    if scan.overflow_work.load(Ordering::Relaxed) > MAX_OVERFLOW_CLASSIFIER_WORK {
        tracing::warn!(
            event = "indexer.recent.classifier_budget_exhausted",
            generation = request.generation,
            work_limit = MAX_OVERFLOW_CLASSIFIER_WORK,
            "recent view refused rather than perform unbounded cached rescans"
        );
        return Err(ClassifierBudgetExceeded);
    }
    if scan.stopped.load(Ordering::Relaxed) || !is_current() {
        return Ok(None);
    }
    kept.sort_by(|left, right| {
        right
            .time
            .cmp(&left.time)
            .then_with(|| left.key.cmp(&right.key))
            .then_with(|| left.entry.path.cmp(right.entry.path))
    });
    Ok(Some(
        kept.into_iter()
            .map(|candidate| IndexSearchItem {
                path: candidate.entry.path.to_owned(),
                name: candidate.entry.name.to_owned(),
                is_directory: false,
                size_bytes: candidate.entry.size_bytes,
                modified_at_unix_ms: Some(candidate.time),
                score: candidate.time,
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mft::{MftEntry, MftIdentity};
    use nxtools_protocol::IndexSearchContext;

    fn entry(id: u64, path: &str, time: Option<i64>) -> MftEntry {
        MftEntry {
            identity: Some(MftIdentity {
                file_reference: id,
                parent_reference: 5,
            }),
            path: path.into(),
            name: path
                .rsplit(['\\', '/'])
                .next()
                .expect("fixture name")
                .into(),
            is_directory: false,
            size_bytes: Some(10),
            modified_at_unix_ms: time,
        }
    }
    fn request() -> IndexSearchRequest {
        IndexSearchRequest {
            generation: 7,
            query: String::new(),
            limit: 20,
            context: IndexSearchContext {
                include_files: true,
                include_directories: true,
                ..Default::default()
            },
        }
    }
    fn search(snapshot: &MftSnapshot, request: &IndexSearchRequest) -> Vec<IndexSearchItem> {
        search_recent_modified(
            std::slice::from_ref(snapshot),
            &IndexSettings::default(),
            request,
            10_000,
            &|| true,
        )
        .expect("within classifier budget")
        .expect("current fixture")
    }
    #[test]
    fn w4_recent_valid_times_noise_and_ties() {
        let paths = [
            ("C:\\A\\z.txt", Some(40)),
            ("C:\\A\\a.txt", Some(40)),
            ("C:\\B\\future.txt", Some(10_001)),
            ("C:\\C\\unknown.txt", None),
            ("C:\\D\\zero.txt", Some(0)),
            ("C:\\E\\negative.txt", Some(-1)),
            ("C:\\F\\a.tmp", Some(90)),
            ("C:\\G\\a.partial", Some(90)),
            ("C:\\H\\~$report.docx", Some(90)),
            ("C:\\I\\a.obj", Some(90)),
            ("C:\\J\\real.db", Some(30)),
            ("C:\\K\\real.dat", Some(20)),
            ("C:\\L\\.gitignore", Some(10)),
        ];
        let snapshot = MftSnapshot::from_entries(
            "C:\\",
            Some(1),
            Some(100),
            paths
                .iter()
                .enumerate()
                .map(|(id, (path, time))| entry(id as u64 + 10, path, *time))
                .collect(),
        );
        let results = search(&snapshot, &request());
        assert_eq!(
            results
                .iter()
                .map(|hit| hit.name.as_str())
                .collect::<Vec<_>>(),
            ["a.txt", "z.txt", "real.db", "real.dat", ".gitignore"]
        );
    }
    #[test]
    fn w4_recent_bulk_project_cannot_starve_older_useful_work() {
        let mut rows = (0..10_000)
            .map(|i| {
                entry(
                    i + 10,
                    &format!("C:\\Export\\batch{}\\file{i}.txt", i / 2),
                    Some(9000),
                )
            })
            .collect::<Vec<_>>();
        rows.push(entry(20_000, "C:\\Other\\old.txt", Some(1)));
        let snapshot = MftSnapshot::from_entries("C:\\", Some(1), Some(100), rows);
        let mut req = request();
        req.limit = 4;
        let results = search(&snapshot, &req);
        assert_eq!(results.len(), 4);
        assert_eq!(results.last().expect("older useful work").name, "old.txt");
        assert_eq!(
            results
                .iter()
                .filter(|item| item.path.starts_with("C:\\Export\\"))
                .count(),
            3
        );
        req.limit = 2;
        assert_eq!(search(&snapshot, &req), results[..2]);
    }
    #[test]
    fn w4_recent_effective_delta_markers_and_deleted_replaced_rows() {
        let mut snapshot = MftSnapshot::from_entries(
            "C:\\",
            Some(1),
            Some(100),
            vec![
                entry(10, "C:\\Old\\CACHEDIR.TAG", None),
                entry(11, "C:\\Old\\good.txt", Some(90)),
                entry(12, "C:\\Gone\\CMakeCache.txt", None),
                entry(13, "C:\\Gone\\good.txt", Some(80)),
                entry(14, "C:\\New\\good.txt", Some(70)),
                entry(15, "C:\\Old\\deleted.txt", Some(100)),
                entry(16, "C:\\Tree\\obj\\nested\\bad.txt", Some(100)),
            ],
        );
        snapshot.overlay_mut().deleted.extend([12, 15]);
        snapshot
            .overlay_mut()
            .replacements
            .insert(10, entry(10, "C:\\Moved\\CACHEDIR.TAG", None).into());
        snapshot
            .overlay_mut()
            .replacements
            .insert(17, entry(17, "C:\\New\\pyvenv.cfg", None).into());
        snapshot
            .overlay_mut()
            .replacements
            .insert(11, entry(11, "C:\\Old\\updated.txt", Some(95)).into());
        let results = search(&snapshot, &request());
        assert_eq!(
            results
                .iter()
                .map(|hit| hit.path.as_str())
                .collect::<Vec<_>>(),
            ["C:\\Old\\updated.txt", "C:\\Gone\\good.txt"]
        );
    }
    #[test]
    fn w4_recent_scope_ordinary_query_and_files_only() {
        let snapshot = MftSnapshot::from_entries(
            "C:\\",
            Some(1),
            Some(100),
            vec![
                entry(10, "C:\\Work\\report.md", Some(90)),
                entry(11, "C:\\WorkElse\\report.md", Some(100)),
                entry(12, "C:\\Work\\private\\report.md", Some(100)),
                entry(13, "D:\\report.md", Some(100)),
            ],
        );
        let settings = IndexSettings {
            indexed_volumes: vec!["C:\\".into()],
            excluded_paths: vec!["C:\\Work\\private".into()],
        };
        let mut req = request();
        req.query = "'report".into();
        req.context.directory = Some("C:/Work".into());
        let results = search_recent_modified(
            std::slice::from_ref(&snapshot),
            &settings,
            &req,
            10_000,
            &|| true,
        )
        .expect("within budget")
        .expect("current");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].path, "C:\\Work\\report.md");
        req.context.include_files = false;
        assert!(search(&snapshot, &req).is_empty());
    }
    #[test]
    fn w4_recent_depth_aware_drive_profile_unc_and_folder_quota() {
        assert_eq!(
            project("c:\\users\\me\\documents\\alpha\\src"),
            "c:\\users\\me\\documents\\alpha"
        );
        assert_eq!(
            project("c:\\users\\me\\documents"),
            "c:\\users\\me\\documents"
        );
        assert_eq!(
            project("\\\\server\\share\\alpha\\src"),
            "\\\\server\\share\\alpha"
        );
        assert_eq!(project("d:\\alpha\\src"), "d:\\alpha");
        let snapshot = MftSnapshot::from_entries(
            "C:\\",
            Some(1),
            Some(100),
            (0..10)
                .map(|i| {
                    entry(
                        i + 10,
                        &format!("C:/Users/me/Documents/Alpha/a{i}.txt"),
                        Some(100 - i as i64),
                    )
                })
                .chain(std::iter::once(entry(
                    30,
                    "C:\\Users\\me\\Documents\\Beta\\b.txt",
                    Some(1),
                )))
                .collect(),
        );
        assert_eq!(search(&snapshot, &request()).len(), 3);
    }
    #[test]
    fn w4_recent_cancellation_discards_partial_result() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let snapshot = MftSnapshot::from_entries(
            "C:\\",
            Some(1),
            Some(100),
            (0..1000)
                .map(|i| entry(i + 10, &format!("C:\\P{i}\\a.txt"), Some(1)))
                .collect(),
        );
        let checks = AtomicUsize::new(0);
        assert!(
            search_recent_modified(
                &[snapshot],
                &IndexSettings::default(),
                &request(),
                10_000,
                &|| checks.fetch_add(1, Ordering::Relaxed) < 4
            )
            .expect("within budget")
            .is_none()
        );
    }
    #[test]
    fn w4_recent_normal_search_still_finds_noise_and_classifier_bounds_cancel() {
        let snapshot = MftSnapshot::from_entries(
            "C:\\",
            Some(1),
            Some(100),
            vec![entry(10, "C:\\Output\\result.tmp", Some(9))],
        );
        let mut req = request();
        req.query = "'result".into();
        assert!(search(&snapshot, &req).is_empty());
        let normal = crate::search_snapshots_while(
            std::slice::from_ref(&snapshot),
            &IndexSettings::default(),
            &req,
            || true,
        )
        .expect("ordinary current search");
        assert_eq!(normal.len(), 1);
        assert_eq!(normal[0].name, "result.tmp");
        assert!(normalized(&format!("C:\\{}", "x\\".repeat(MAX_DEPTH + 1))).is_none());
        assert!(normalized(&"x".repeat(MAX_PATH_BYTES + 1)).is_none());
        let mut rows = (0..MARKER_CACHE_ROOTS + 1)
            .map(|i| entry(i as u64 + 10, &format!("C:\\P{i}\\CACHEDIR.TAG"), None))
            .collect::<Vec<_>>();
        rows.push(entry(
            100_000,
            &format!("C:\\P{}\\notes.txt", MARKER_CACHE_ROOTS),
            Some(9),
        ));
        rows.push(entry(100_001, "C:\\Human\\notes.txt", Some(1)));
        let overflow = MftSnapshot::from_entries("C:\\", Some(1), Some(100), rows);
        let results = search(&overflow, &request());
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].path, "C:\\Human\\notes.txt");
    }
}
