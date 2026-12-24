//! Logical file inventory. Never enumerate download destinations or the parent of a clipboard DB.
use nxtools_core::AppPaths;
use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

#[derive(Default)]
pub(super) struct Artifacts {
    pub partials: Vec<PathBuf>,
    pub finals: Vec<PathBuf>,
}

pub(super) struct Inventory {
    pub paths: AppPaths,
    pub clipboard: Option<PathBuf>,
    pub archive: Option<PathBuf>,
    pub index: PathBuf,
    pub downloads: Option<Artifacts>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Module {
    Clipboard,
    Assets,
    Partials,
    Downloads,
    Finder,
    Index,
    Ocr,
    Markdown,
    Archive,
    Logs,
    Cache,
}

pub(super) struct Row {
    pub module: Module,
    pub folder: Option<PathBuf>,
    pub bytes: u64,
    pub reclaimable: u64,
    pub errors: usize,
}

pub(super) struct Item {
    pub module: Module,
    pub path: PathBuf,
    pub bytes: u64,
}

pub(super) struct Candidate {
    pub item: Item,
    modified: SystemTime,
}

#[derive(Default)]
pub(super) struct Overview {
    pub id: uuid::Uuid,
    pub rows: Vec<Row>,
    pub largest: Vec<Item>,
    pub candidates: Vec<Candidate>,
    pub downloads_available: bool,
    pub native_error: Option<i32>,
}

impl Overview {
    pub fn occupied(&self) -> u64 {
        self.rows.iter().map(|row| row.bytes).sum()
    }

    pub fn reclaimable(&self) -> u64 {
        self.rows.iter().map(|row| row.reclaimable).sum()
    }
}

#[derive(Default)]
pub(super) struct Outcome {
    pub released: u64,
    pub deleted: usize,
    pub skipped: usize,
    pub failed: usize,
    pub cancelled: bool,
    pub native_error: Option<i32>,
}

// The same directory may occur as an independently relocated module and below a cache root.
fn key(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
        .to_lowercase()
}

fn linked(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        meta.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn exclusive(path: &Path) -> io::Result<Metadata> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.share_mode(0);
    }
    options.open(path)?.metadata()
}

fn disposable(
    paths: &AppPaths,
    module: Module,
    path: &Path,
    meta: &Metadata,
) -> Option<SystemTime> {
    if !meta.is_file() || linked(meta) || meta.permissions().readonly() {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let age = Duration::from_secs(14 * 86400);
    let modified = meta.modified().ok()?;
    if modified.elapsed().ok()? <= age {
        return None;
    }
    match module {
        Module::Logs if path.parent()? == paths.log_dir => {
            let (process, date) = name.split_once(".log.")?;
            if !matches!(
                process,
                "desktop"
                    | "download-host"
                    | "markdown-launch"
                    | "browser-host"
                    | "archive-install"
                    | "indexer"
            ) || date.len() != 10
                || chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?
                    > chrono::Utc::now()
                        .date_naive()
                        .checked_sub_days(chrono::Days::new(14))?
            {
                return None;
            }
        }
        Module::Cache if path.parent()? == paths.cache_dir => {
            let (process, stamp) = name
                .strip_prefix(".data-location-")?
                .strip_suffix(".tmp")?
                .split_once('-')?;
            let created = stamp.parse::<u64>().ok()?;
            if process.parse::<u32>().ok()? == 0
                || stamp.len() != 19
                || SystemTime::UNIX_EPOCH
                    .checked_add(Duration::from_nanos(created))?
                    .elapsed()
                    .ok()?
                    <= age
            {
                return None;
            }
        }
        _ => return None,
    }
    Some(modified)
}

impl Inventory {
    fn protected(&self) -> HashSet<String> {
        self.downloads
            .iter()
            .flat_map(|files| files.finals.iter().chain(&files.partials))
            .map(|path| key(path))
            .collect()
    }

    pub fn scan(&self, stop: &AtomicBool) -> Option<Overview> {
        use Module::*;
        let mut scan = Scan {
            inventory: self,
            stop,
            // A final destination can itself lie below a managed root.
            seen: self
                .downloads
                .iter()
                .flat_map(|files| &files.finals)
                .map(|path| key(path))
                .collect(),
            report: Overview {
                downloads_available: self.downloads.is_some(),
                ..Default::default()
            },
        };
        let data = &self.paths.data_dir;
        scan.database(Clipboard, self.clipboard.as_deref());
        let mut partials = Row::new(Partials, None);
        if let Some(files) = &self.downloads {
            for path in &files.partials {
                if stop.load(Ordering::Relaxed) {
                    return None;
                }
                scan.file(&mut partials, path, false);
            }
        } else {
            partials.errors += 1;
        }
        scan.report.rows.push(partials);
        scan.database(Downloads, Some(&data.join("downloads.sqlite3")));
        scan.database(Finder, Some(&data.join("quick-launch.db")));
        scan.database(Markdown, Some(&data.join("markdown-versions.sqlite3")));
        scan.tree(
            Assets,
            self.clipboard
                .as_ref()
                .map(|db| db.with_file_name("clipboard-images")),
        );
        scan.tree(Index, Some(self.index.clone()));
        scan.tree(Ocr, Some(nxtools_ocr::default_pack_dir(data)));
        scan.tree(Archive, self.archive.clone());
        scan.tree(Logs, Some(self.paths.log_dir.clone()));
        scan.tree(Cache, Some(self.paths.cache_dir.clone()));
        (!stop.load(Ordering::Relaxed)).then_some(scan.report)
    }

    pub fn cleanup(&self, candidates: &[Candidate], stop: &AtomicBool) -> Outcome {
        let protected = self.protected();
        let mut outcome = Outcome::default();
        for candidate in candidates {
            if stop.load(Ordering::Relaxed) {
                outcome.cancelled = true;
                break;
            }
            let item = &candidate.item;
            let remove = || -> io::Result<bool> {
                if self.downloads.is_none() || protected.contains(&key(&item.path)) {
                    return Ok(false);
                }
                let Some(parent) = item.path.parent() else {
                    return Ok(false);
                };
                let meta = fs::symlink_metadata(&item.path)?;
                if linked(&fs::symlink_metadata(parent)?)
                    || meta.len() != item.bytes
                    || disposable(&self.paths, item.module, &item.path, &meta)
                        != Some(candidate.modified)
                {
                    return Ok(false);
                }
                let current = exclusive(&item.path)?;
                if current.len() != item.bytes
                    || current.modified()? != candidate.modified
                    || stop.load(Ordering::Relaxed)
                {
                    return Ok(false);
                }
                fs::remove_file(&item.path)?;
                Ok(true)
            };
            match remove() {
                Ok(true) => {
                    outcome.deleted += 1;
                    outcome.released += item.bytes;
                }
                Ok(false) => outcome.skipped += 1,
                Err(error) => {
                    outcome.failed += 1;
                    outcome.native_error = error.raw_os_error().or(outcome.native_error);
                }
            }
        }
        outcome.cancelled |= stop.load(Ordering::Relaxed);
        outcome
    }
}

impl Row {
    fn new(module: Module, folder: Option<PathBuf>) -> Self {
        Self {
            module,
            folder,
            bytes: 0,
            reclaimable: 0,
            errors: 0,
        }
    }
}

struct Scan<'a> {
    inventory: &'a Inventory,
    stop: &'a AtomicBool,
    seen: HashSet<String>,
    report: Overview,
}

impl Scan<'_> {
    fn error(&mut self, row: &mut Row, error: io::Error) {
        row.errors += 1;
        self.report.native_error = error.raw_os_error().or(self.report.native_error);
    }

    fn database(&mut self, module: Module, path: Option<&Path>) {
        let mut row = Row::new(module, None);
        if let Some(path) = path {
            self.file(&mut row, path, false);
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut sidecar = path.as_os_str().to_owned();
                sidecar.push(suffix);
                self.file(&mut row, Path::new(&sidecar), true);
            }
        } else {
            row.errors += 1;
        }
        self.report.rows.push(row);
    }

    fn tree(&mut self, module: Module, root: Option<PathBuf>) {
        let mut row = Row::new(module, root.clone());
        let mut stack = Vec::from_iter(root);
        if stack.is_empty() {
            row.errors += 1;
        }
        while let Some(dir) = stack.pop() {
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            if !self.seen.insert(key(&dir)) {
                continue;
            }
            let entries = fs::symlink_metadata(&dir).and_then(|meta| {
                if linked(&meta) || !meta.is_dir() {
                    return Err(io::Error::other("not a managed directory"));
                }
                fs::read_dir(&dir)
            });
            let entries = match entries {
                Ok(entries) => entries,
                Err(error) => {
                    self.error(&mut row, error);
                    if row.folder.as_ref() == Some(&dir) {
                        row.folder = None;
                    }
                    continue;
                }
            };
            for entry in entries {
                if self.stop.load(Ordering::Relaxed) {
                    return;
                }
                match entry.and_then(|entry| Ok((entry.path(), entry.metadata()?))) {
                    Ok((_, meta)) if linked(&meta) => row.errors += 1,
                    Ok((path, meta)) if meta.is_dir() => stack.push(path),
                    Ok((path, meta)) if meta.is_file() && !self.seen.contains(&key(&path)) => {
                        self.record(&mut row, &path, &meta);
                    }
                    Ok(_) => {}
                    Err(error) => self.error(&mut row, error),
                }
            }
        }
        self.report.rows.push(row);
    }

    fn file(&mut self, row: &mut Row, path: &Path, optional: bool) {
        // Each tree is visited once. Keep identities for individually addressed files,
        // not a path per clipboard asset or archive entry.
        if self.stop.load(Ordering::Relaxed) || !self.seen.insert(key(path)) {
            return;
        }
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() && !linked(&meta) => {
                if row.folder.is_none() {
                    row.folder = path.parent().map(Path::to_path_buf);
                }
                self.record(row, path, &meta);
            }
            Ok(_) => row.errors += 1,
            Err(error) if optional && error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => self.error(row, error),
        }
    }

    fn record(&mut self, row: &mut Row, path: &Path, meta: &Metadata) {
        let bytes = meta.len();
        row.bytes += bytes;
        let item = || Item {
            module: row.module,
            path: path.to_owned(),
            bytes,
        };
        let largest = &mut self.report.largest;
        let rank = largest.partition_point(|other| other.bytes >= bytes);
        if rank < 6 {
            largest.insert(rank, item());
            largest.truncate(6);
        }
        if matches!(row.module, Module::Logs | Module::Cache)
            && self.inventory.downloads.is_some()
            && let Some(modified) = disposable(&self.inventory.paths, row.module, path, meta)
            && exclusive(path).is_ok()
        {
            row.reclaimable += bytes;
            self.report.candidates.push(Candidate {
                item: item(),
                modified,
            });
        }
    }
}
