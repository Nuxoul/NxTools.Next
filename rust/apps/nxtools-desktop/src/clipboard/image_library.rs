//! Local grouped image / meme library service for the Clipboard Materials tab.
//!
//! Adapted directly from QcClip (`src/services/image_library.rs`):
//! - Groups are persisted in `<root>/groups.json`, each backed by its own folder.
//! - Usage statistics are tracked in `<root>/.usage.json` with a 14-day exponential half-life
//!   so frequently used stickers/memes stay near the top without permanently pinning stale items.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const GROUPS_FILE_NAME: &str = "groups.json";
const USAGE_FILE_NAME: &str = ".usage.json";
const USAGE_HALF_LIFE_SECS: f64 = 14.0 * 24.0 * 60.0 * 60.0;
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp"];
const MAX_IMPORT_IMAGE_BYTES: u64 = 32 * 1024 * 1024;

static USAGE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct ImageLibraryGroup {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Clone, Debug)]
pub(crate) struct ImageLibraryImage {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) file_name: String,
    pub(crate) is_gif: bool,
    pub(crate) modified_at: SystemTime,
    pub(crate) usage_score: f64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
struct ImageUsage {
    score: f64,
    last_used: u64,
}

impl ImageUsage {
    fn score_at(self, now: u64) -> f64 {
        let elapsed = now.saturating_sub(self.last_used) as f64;
        self.score * 0.5_f64.powf(elapsed / USAGE_HALF_LIFE_SECS)
    }
}

type UsageMap = BTreeMap<String, BTreeMap<String, ImageUsage>>;

#[derive(Clone, Debug)]
pub(crate) struct ImageLibraryService {
    root: PathBuf,
}

impl ImageLibraryService {
    pub(crate) fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub(crate) fn load_groups(&self) -> Result<Vec<ImageLibraryGroup>, String> {
        fs::create_dir_all(&self.root).map_err(|error| format!("创建图库根目录失败：{error}"))?;
        let groups_path = self.root.join(GROUPS_FILE_NAME);
        let content = match fs::read_to_string(&groups_path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("读取图库分组失败：{error}")),
        };
        let mut groups: Vec<ImageLibraryGroup> =
            serde_json::from_str(&content).map_err(|error| format!("解析图库分组失败：{error}"))?;
        let mut seen_ids = Vec::new();
        let mut seen_names = Vec::new();
        groups.retain(|group| {
            if !valid_group_name(&group.name)
                || group.id.trim().is_empty()
                || seen_ids.contains(&group.id)
                || seen_names
                    .iter()
                    .any(|name: &String| name.eq_ignore_ascii_case(&group.name))
            {
                return false;
            }
            seen_ids.push(group.id.clone());
            seen_names.push(group.name.clone());
            true
        });
        Ok(groups)
    }

    pub(crate) fn ensure_default_group(&self) -> Result<ImageLibraryGroup, String> {
        let groups = self.load_groups()?;
        if let Some(first) = groups.into_iter().next() {
            return Ok(first);
        }
        self.create_group("默认表情包")
    }

    pub(crate) fn create_group(&self, name: &str) -> Result<ImageLibraryGroup, String> {
        let name = name.trim();
        if !valid_group_name(name) {
            return Err("分组名称不能为空，且不能包含路径非法字符".into());
        }
        let mut groups = self.load_groups()?;
        if groups.iter().any(|g| g.name.eq_ignore_ascii_case(name)) {
            return Err("已存在同名图库分组".into());
        }
        let group = ImageLibraryGroup {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_owned(),
        };
        let dir = self.group_directory(&group)?;
        fs::create_dir_all(&dir).map_err(|error| format!("创建图库分组目录失败：{error}"))?;
        groups.push(group.clone());
        if let Err(error) = self.save_groups(&groups) {
            let _ = fs::remove_dir_all(&dir);
            return Err(error);
        }
        Ok(group)
    }

    #[cfg(test)]
    pub(crate) fn rename_group(
        &self,
        group: &ImageLibraryGroup,
        new_name: &str,
    ) -> Result<ImageLibraryGroup, String> {
        let new_name = new_name.trim();
        if !valid_group_name(new_name) {
            return Err("分组名称不能为空，且不能包含路径非法字符".into());
        }
        let mut groups = self.load_groups()?;
        let index = groups
            .iter()
            .position(|g| g.id == group.id)
            .ok_or_else(|| "图库分组不存在".to_owned())?;
        if groups
            .iter()
            .enumerate()
            .any(|(i, g)| i != index && g.name.eq_ignore_ascii_case(new_name))
        {
            return Err("已存在同名图库分组".into());
        }
        let current = groups[index].clone();
        let updated = ImageLibraryGroup {
            id: current.id.clone(),
            name: new_name.to_owned(),
        };
        if current.name != updated.name {
            let old_dir = self.group_directory(&current)?;
            let new_dir = self.group_directory(&updated)?;
            if new_dir.exists() {
                return Err("目标分组目录已存在".into());
            }
            if old_dir.exists() {
                fs::rename(&old_dir, &new_dir)
                    .map_err(|error| format!("重命名图库分组目录失败：{error}"))?;
            } else {
                fs::create_dir_all(&new_dir)
                    .map_err(|error| format!("创建图库分组目录失败：{error}"))?;
            }
        }
        groups[index] = updated.clone();
        self.save_groups(&groups)?;
        Ok(updated)
    }

    #[cfg(test)]
    pub(crate) fn delete_group(&self, group: &ImageLibraryGroup) -> Result<(), String> {
        let mut groups = self.load_groups()?;
        groups.retain(|g| g.id != group.id);
        self.save_groups(&groups)?;
        let dir = self.group_directory(group)?;
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        let _guard = USAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut usage = self.load_usage();
        if usage.remove(&group.id).is_some() {
            let _ = self.save_usage(&usage);
        }
        Ok(())
    }

    pub(crate) fn list_images(
        &self,
        group: &ImageLibraryGroup,
    ) -> Result<Vec<ImageLibraryImage>, String> {
        let dir = self.group_directory(group)?;
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let now = unix_now_secs();
        let usage = {
            let _guard = USAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            self.load_usage()
        };
        let group_usage = usage.get(&group.id);
        let mut images = Vec::new();
        let entries = fs::read_dir(&dir).map_err(|error| format!("读取图库目录失败：{error}"))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let ext_lower = ext.to_ascii_lowercase();
            if !IMAGE_EXTENSIONS.contains(&ext_lower.as_str()) {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned)
            else {
                continue;
            };
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&file_name)
                .to_owned();
            let modified_at = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            let usage_score = group_usage
                .and_then(|map| map.get(&file_name))
                .map_or(0.0, |u| u.score_at(now));
            images.push(ImageLibraryImage {
                path,
                name,
                file_name,
                is_gif: ext_lower == "gif",
                modified_at,
                usage_score,
            });
        }
        images.sort_by(|a, b| {
            b.usage_score
                .total_cmp(&a.usage_score)
                .then_with(|| b.modified_at.cmp(&a.modified_at))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(images)
    }

    pub(crate) fn import_image(
        &self,
        group: &ImageLibraryGroup,
        source_path: &Path,
    ) -> Result<PathBuf, String> {
        if !source_path.is_file() {
            return Err("源图片文件不存在".into());
        }
        let metadata =
            fs::metadata(source_path).map_err(|error| format!("读取源图片信息失败：{error}"))?;
        if metadata.len() == 0 || metadata.len() > MAX_IMPORT_IMAGE_BYTES {
            return Err("图片大小超出图库导入限制（最大 32 MiB）".into());
        }
        let ext = source_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .filter(|e| IMAGE_EXTENSIONS.contains(&e.as_str()))
            .unwrap_or_else(|| "png".to_owned());
        let stem = source_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(sanitize_file_stem)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "image".to_owned());
        let dir = self.group_directory(group)?;
        fs::create_dir_all(&dir).map_err(|error| format!("创建图库分组目录失败：{error}"))?;
        let target = unique_target_path(&dir, &stem, &ext);
        fs::copy(source_path, &target).map_err(|error| format!("复制图片到图库失败：{error}"))?;
        Ok(target)
    }

    pub(crate) fn delete_image(
        &self,
        group: &ImageLibraryGroup,
        path: &Path,
    ) -> Result<(), String> {
        let dir = self.group_directory(group)?;
        if path.parent() != Some(dir.as_path()) {
            return Err("拒绝删除分组目录外的文件".into());
        }
        if path.exists() {
            fs::remove_file(path).map_err(|error| format!("删除图库图片失败：{error}"))?;
        }
        if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
            let _guard = USAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let mut usage = self.load_usage();
            if let Some(map) = usage.get_mut(&group.id)
                && map.remove(file_name).is_some()
            {
                let _ = self.save_usage(&usage);
            }
        }
        Ok(())
    }

    pub(crate) fn record_usage(&self, group_id: &str, file_name: &str) {
        self.record_usage_at(group_id, file_name, unix_now_secs());
    }

    fn record_usage_at(&self, group_id: &str, file_name: &str, now: u64) {
        let _guard = USAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut usage = self.load_usage();
        let entry = usage
            .entry(group_id.to_owned())
            .or_default()
            .entry(file_name.to_owned())
            .or_default();
        let decayed = entry.score_at(now);
        entry.score = decayed + 1.0;
        entry.last_used = now;
        let _ = self.save_usage(&usage);
    }

    fn group_directory(&self, group: &ImageLibraryGroup) -> Result<PathBuf, String> {
        if !valid_group_name(&group.name) {
            return Err("非法图库分组名称".into());
        }
        Ok(self.root.join(&group.name))
    }

    fn save_groups(&self, groups: &[ImageLibraryGroup]) -> Result<(), String> {
        fs::create_dir_all(&self.root).map_err(|error| format!("创建图库根目录失败：{error}"))?;
        let json = serde_json::to_string_pretty(groups)
            .map_err(|error| format!("序列化图库分组失败：{error}"))?;
        let target = self.root.join(GROUPS_FILE_NAME);
        let temp = self.root.join(format!("{GROUPS_FILE_NAME}.tmp"));
        fs::write(&temp, json).map_err(|error| format!("写入图库分组临时文件失败：{error}"))?;
        fs::rename(&temp, &target).map_err(|error| format!("更新图库分组失败：{error}"))
    }

    fn load_usage(&self) -> UsageMap {
        let path = self.root.join(USAGE_FILE_NAME);
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn save_usage(&self, usage: &UsageMap) -> Result<(), String> {
        fs::create_dir_all(&self.root).map_err(|error| format!("创建图库根目录失败：{error}"))?;
        let json = serde_json::to_string(usage)
            .map_err(|error| format!("序列化图库热度数据失败：{error}"))?;
        let target = self.root.join(USAGE_FILE_NAME);
        let temp = self.root.join(format!("{USAGE_FILE_NAME}.tmp"));
        fs::write(&temp, json).map_err(|error| format!("写入图库热度临时文件失败：{error}"))?;
        fs::rename(&temp, &target).map_err(|error| format!("更新图库热度失败：{error}"))
    }
}

fn valid_group_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= 48
        && trimmed != "."
        && trimmed != ".."
        && !trimmed.starts_with('.')
        && !trimmed.chars().any(|ch| {
            matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control()
        })
}

fn sanitize_file_stem(stem: &str) -> String {
    stem.chars()
        .filter(|ch| {
            !matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !ch.is_control()
        })
        .take(48)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn unique_target_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let candidate = dir.join(format!("{stem}.{ext}"));
    if !candidate.exists() {
        return candidate;
    }
    for n in 1..10_000 {
        let next = dir.join(format!("{stem}_{n}.{ext}"));
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{stem}_{}.{ext}", uuid::Uuid::new_v4()))
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_crud_import_usage_decay_and_path_isolation_work() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = ImageLibraryService::new(dir.path().join("gallery"));
        let g1 = service.create_group("常用表情").expect("create group");
        assert!(service.create_group("常用表情").is_err());
        assert!(service.create_group("../escape").is_err());

        let src_a = dir.path().join("cat.png");
        let src_b = dir.path().join("dog.png");
        fs::write(&src_a, crate::icons::ONE_PIXEL_PNG).expect("write a");
        fs::write(&src_b, crate::icons::ONE_PIXEL_PNG).expect("write b");

        let imported_a = service.import_image(&g1, &src_a).expect("import a");
        let imported_b = service.import_image(&g1, &src_b).expect("import b");
        assert!(imported_a.is_file() && imported_b.is_file());

        // Boost dog.png usage so it sorts ahead of cat.png.
        let now = unix_now_secs();
        service.record_usage_at(&g1.id, "dog.png", now);
        service.record_usage_at(&g1.id, "dog.png", now);
        let listed = service.list_images(&g1).expect("list");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].file_name, "dog.png");
        assert!(listed[0].usage_score > listed[1].usage_score);

        // Reject deleting files outside group directory.
        assert!(service.delete_image(&g1, &src_a).is_err());
        service.delete_image(&g1, &imported_a).expect("delete a");
        assert_eq!(
            service.list_images(&g1).expect("list after delete").len(),
            1
        );

        let renamed = service.rename_group(&g1, "工作配图").expect("rename");
        assert_eq!(renamed.name, "工作配图");
        assert_eq!(
            service.list_images(&renamed).expect("list renamed").len(),
            1
        );

        service.delete_group(&renamed).expect("delete group");
        assert!(service.load_groups().expect("groups").is_empty());
    }
}
