use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum EntryCategory {
    Shortcut,
    File,
    Folder,
}

impl EntryCategory {
    pub(crate) const ALL: [Self; 3] = [Self::Shortcut, Self::File, Self::Folder];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Shortcut => "快捷方式",
            Self::File => "文件",
            Self::Folder => "文件夹",
        }
    }

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Shortcut => "shortcut",
            Self::File => "file",
            Self::Folder => "folder",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_directory: bool,
}

impl Entry {
    pub(crate) fn category(&self) -> EntryCategory {
        if self.is_directory {
            EntryCategory::Folder
        } else if is_shortcut_name(&self.name) {
            EntryCategory::Shortcut
        } else {
            EntryCategory::File
        }
    }
}

fn is_shortcut_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("lnk")
                || ext.eq_ignore_ascii_case("url")
                || ext.eq_ignore_ascii_case("website")
        })
}

pub(super) struct DirectoryScan(fs::ReadDir);
impl DirectoryScan {
    pub fn open(directory: &Path) -> io::Result<Self> {
        fs::read_dir(directory).map(Self)
    }
    pub fn next_batch(&mut self) -> io::Result<Vec<Entry>> {
        self.0
            .by_ref()
            .take(128)
            .map(|entry| {
                let entry = entry?;
                Ok(Entry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    path: entry.path(),
                    is_directory: entry.file_type()?.is_dir(),
                })
            })
            .collect()
    }
}

pub(crate) fn default_content_root(documents_directory: &Path) -> PathBuf {
    documents_directory.join("NxTools").join("Baskets")
}

pub(super) fn validate_display_name(name: &str) -> Result<&str, &'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err("请输入有效的收纳筐名称。");
    }
    Ok(trimmed)
}

pub(super) fn create_directory(
    root: &Path,
    basket_id: Uuid,
    excluded: &[PathBuf],
) -> io::Result<PathBuf> {
    if !root.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "请输入独立内容根目录的绝对路径。",
        ));
    }
    let root = resolve_for_creation(root)?;
    for directory in excluded {
        if root.starts_with(resolve_for_creation(directory)?) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "收纳目录不能位于软件数据、缓存或安装目录中。",
            ));
        }
    }
    fs::create_dir_all(&root)?;
    let mut candidate_id = basket_id;
    for attempt in 0..64_u32 {
        let hex = candidate_id.simple().to_string();
        let folder_name = if attempt < 48 {
            &hex[..8]
        } else {
            hex.as_str()
        };
        let directory = root.join(folder_name);
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                candidate_id = Uuid::new_v4();
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "无法创建唯一的收纳目录。",
    ))
}

pub(crate) fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

pub(crate) fn shell_path_string(path: &Path) -> String {
    strip_windows_verbatim_prefix(path)
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    let a = strip_windows_verbatim_prefix(a);
    let b = strip_windows_verbatim_prefix(b);
    #[cfg(windows)]
    {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn resolve_for_creation(path: &Path) -> io::Result<PathBuf> {
    let mut parent = std::path::absolute(path)?;
    let mut missing = Vec::new();
    while !parent.try_exists()? {
        missing.push(
            parent
                .file_name()
                .ok_or(io::ErrorKind::InvalidInput)?
                .to_owned(),
        );
        if !parent.pop() {
            return Err(io::ErrorKind::NotFound.into());
        }
    }
    let mut resolved = strip_windows_verbatim_prefix(&parent.canonicalize()?);
    for name in missing.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

pub(super) fn remove_empty(directory: &Path) -> io::Result<()> {
    fs::remove_dir(directory)
}

pub(super) fn validate_move(paths: &[PathBuf], destination: &Path) -> io::Result<()> {
    if paths.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let destination = strip_windows_verbatim_prefix(destination).canonicalize()?;
    if !destination.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let mut sources = HashSet::new();
    for path in paths {
        let source = strip_windows_verbatim_prefix(path).canonicalize()?;
        if source.parent() == Some(destination.as_path())
            || destination.starts_with(&source)
            || !sources.insert(source)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "项目已在目标目录中，或目标位于所选目录内部。",
            ));
        }
    }
    if sources.iter().any(|source| {
        sources
            .iter()
            .any(|other| source != other && source.starts_with(other))
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "请勿同时移动文件夹及其内部项目。",
        ));
    }
    Ok(())
}

pub(super) fn reconcile_order(saved: &[String], entries: &[Entry]) -> Vec<String> {
    let mut remaining: HashSet<_> = entries.iter().map(|entry| entry.name.clone()).collect();
    let mut order: Vec<_> = saved
        .iter()
        .filter(|name| remaining.remove(*name))
        .cloned()
        .collect();
    let mut discovered: Vec<_> = remaining.into_iter().collect();
    discovered.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
    order.extend(discovered);
    order
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::var_os("PI_SCRATCH_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join(format!(
                    "desktop-management-storage-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .expect("clock")
                        .as_nanos()
                ));
            fs::create_dir(&root).expect("owned fixture");
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn desktop_management_directory_creation_is_explicit_unique_and_external() {
        let fixture = Fixture::new();
        let root = default_content_root(&fixture.0.join("Documents"));
        assert_eq!(root, fixture.0.join("Documents/NxTools/Baskets"));
        let software = fixture.0.join("software");
        fs::create_dir(&software).expect("software fixture");
        let first_id = Uuid::new_v4();
        let first = create_directory(&root, first_id, std::slice::from_ref(&software))
            .expect("first basket");
        let first_name = first
            .file_name()
            .expect("folder name")
            .to_string_lossy()
            .into_owned();
        assert_eq!(first_name.len(), 8);
        assert!(
            first_name
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
            "folder name must be a short unique hex GUID, got {first_name}"
        );
        assert_eq!(first_name, &first_id.simple().to_string()[..8]);
        fs::write(first.join("keep.txt"), "collected").expect("user content");
        // Colliding with an already-existing short GUID must retry and allocate a distinct folder.
        let second = create_directory(&root, first_id, std::slice::from_ref(&software))
            .expect("second basket");
        assert_ne!(first, second);
        let second_name = second
            .file_name()
            .expect("second folder name")
            .to_string_lossy()
            .into_owned();
        assert_eq!(second_name.len(), 8);
        assert!(
            !first.to_string_lossy().starts_with(r"\\?\"),
            "saved basket directory must use normal Win32 paths for Shell APIs"
        );
        assert!(first.starts_with(strip_windows_verbatim_prefix(
            &root.canonicalize().expect("root")
        )));
        assert_eq!(
            shell_path_string(Path::new(r"\\?\C:\Users\Demo\Desktop\app.lnk")),
            r"C:\Users\Demo\Desktop\app.lnk"
        );
        assert_eq!(
            shell_path_string(Path::new(r"\\?\UNC\server\share\dir")),
            r"\\server\share\dir"
        );
        assert!(same_path(
            Path::new(r"\\?\C:\Users\Demo\Basket"),
            Path::new(r"c:\users\demo\basket")
        ));
        assert_eq!(
            fs::read(first.join("keep.txt")).expect("retained"),
            b"collected"
        );
        assert!(
            create_directory(
                &software.join("nested"),
                Uuid::new_v4(),
                std::slice::from_ref(&software)
            )
            .is_err()
        );
        assert!(!software.join("nested").exists());
        assert!(create_directory(Path::new("relative/root"), Uuid::new_v4(), &[]).is_err());
        // Display names are decoupled from folder naming, so path characters are allowed.
        assert_eq!(
            validate_display_name(" 工作 / 资料:1 ").expect("display name with separators"),
            "工作 / 资料:1"
        );
        assert!(validate_display_name("   ").is_err());
        assert!(validate_display_name("bad\nname").is_err());
    }

    #[test]
    fn desktop_management_listing_is_direct_batched_and_errors_are_not_empty() {
        let fixture = Fixture::new();
        fs::create_dir(fixture.0.join("folder")).expect("folder");
        fs::write(fixture.0.join("folder/nested.txt"), "nested").expect("nested");
        for index in 0..300 {
            fs::write(
                fixture.0.join(format!("item-{index:03}.lnk")),
                "opaque shortcut",
            )
            .expect("entry");
        }
        let mut scan = DirectoryScan::open(&fixture.0).expect("open");
        let mut all = Vec::new();
        loop {
            let batch = scan.next_batch().expect("batch");
            assert!(batch.len() <= 128);
            if batch.is_empty() {
                break;
            }
            all.extend(batch);
        }
        assert_eq!(all.len(), 301);
        assert!(
            all.iter()
                .any(|entry| entry.name == "folder" && entry.is_directory)
        );
        assert!(!all.iter().any(|entry| entry.name == "nested.txt"));
        assert!(DirectoryScan::open(&fixture.0.join("missing")).is_err());
        assert!(DirectoryScan::open(&fixture.0.join("item-000.lnk")).is_err());
        let saved = vec![
            "item-299.lnk".into(),
            "missing".into(),
            "item-299.lnk".into(),
        ];
        let order = reconcile_order(&saved, &all);
        assert_eq!(order.len(), 301);
        assert_eq!(order[0], "item-299.lnk");
        assert_eq!(order[1], "folder");
        assert_eq!(order[2], "item-000.lnk");
    }

    #[test]
    fn desktop_management_nonempty_removal_and_invalid_moves_never_mutate_content() {
        let fixture = Fixture::new();
        let basket = fixture.0.join("basket");
        let child = basket.join("folder");
        fs::create_dir_all(&child).expect("basket");
        fs::write(child.join("content.txt"), "keep").expect("content");
        assert!(remove_empty(&basket).is_err());
        assert!(validate_move(std::slice::from_ref(&basket), &child).is_err());
        assert!(validate_move(std::slice::from_ref(&child), &basket).is_err());
        let destination = fixture.0.join("target");
        fs::create_dir(&destination).expect("destination");
        validate_move(std::slice::from_ref(&child), &destination).expect("normal move admissible");
        assert_eq!(
            fs::read(child.join("content.txt")).expect("source retained"),
            b"keep"
        );
        assert!(
            fs::read_dir(&destination)
                .expect("destination readable")
                .next()
                .is_none()
        );
        remove_empty(&destination).expect("empty directory only");
        assert!(!destination.exists());
    }
}
