use super::*;
use crate::ui::components::tooltip::bounded_text_tooltip;
use crate::ui::metrics::{PROGRESS_TRACK_HEIGHT, ordinary_rem};
use crate::ui::typography::{
    LINE_HEIGHT_WORKBENCH_BODY, LINE_HEIGHT_WORKBENCH_SUPPORT, TEXT_WORKBENCH_BODY,
    TEXT_WORKBENCH_SUPPORT,
};
use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::component::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::input::{
    InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupButton,
};
use gpui_kit::component::marker::{Marker, MarkerAlignment, MarkerContent, MarkerVariant};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::resizable::resize_handle;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::toolbar::{Toolbar, ToolbarGroup};
use gpui_kit::{Axis, ClipboardItem, DragMoveEvent, MouseDownEvent, Pixels, Point};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone)]
struct ResizeDownloadDetail {
    start_y: Rc<Cell<Pixels>>,
    start_height: f32,
}

impl Render for ResizeDownloadDetail {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn clamp_download_detail_height(height: f32, viewport_height: f32) -> f32 {
    let max_height = (viewport_height * DOWNLOAD_DETAIL_MAX_RATIO)
        .max(DOWNLOAD_DETAIL_HEIGHT)
        .max(DOWNLOAD_DETAIL_MIN_HEIGHT);
    height.round().clamp(DOWNLOAD_DETAIL_MIN_HEIGHT, max_height)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DownloadTaskFilter {
    #[default]
    All,
    Downloading,
    Waiting,
    Paused,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DownloadDetailTab {
    #[default]
    Overview,
    Segments,
    Headers,
    Verification,
    Timeline,
}

impl DownloadDetailTab {
    pub(crate) const ALL: [Self; 5] = [
        Self::Overview,
        Self::Segments,
        Self::Headers,
        Self::Verification,
        Self::Timeline,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Overview => "概览",
            Self::Segments => "分段",
            Self::Headers => "Header",
            Self::Verification => "校验",
            Self::Timeline => "日志",
        }
    }

    pub(crate) const fn diagnostic_name(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Segments => "segments",
            Self::Headers => "headers",
            Self::Verification => "verification",
            Self::Timeline => "timeline",
        }
    }
}

pub(crate) struct DownloadRowSelection {
    pub(crate) selected: bool,
    pub(crate) visible_task_ids: Arc<Vec<DownloadTaskId>>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct DownloadRowTransferPresentation {
    pub(crate) fraction: f32,
    pub(crate) transferred: String,
    pub(crate) speed: String,
    pub(crate) remaining: String,
}

pub(crate) fn download_row_transfer_presentation(
    status: DownloadStatus,
    durable_downloaded_bytes: u64,
    durable_total_bytes: Option<u64>,
    live_progress: Option<&DownloadProgress>,
) -> DownloadRowTransferPresentation {
    let use_live_progress = matches!(
        status,
        DownloadStatus::Probing
            | DownloadStatus::Downloading
            | DownloadStatus::Finalizing
            | DownloadStatus::Verifying
    );
    let live_progress = use_live_progress.then_some(live_progress).flatten();
    let downloaded_bytes = live_progress.map_or(durable_downloaded_bytes, |progress| {
        progress.downloaded_bytes
    });
    let total_bytes = live_progress
        .and_then(|progress| progress.total_bytes)
        .or(durable_total_bytes);
    let fraction = if status == DownloadStatus::Finalizing {
        live_progress
            .and_then(|progress| progress.finishing.as_ref())
            .and_then(crate::downloads::finishing_ratio)
            .unwrap_or(0.0)
    } else {
        total_bytes.filter(|total| *total > 0).map_or(0.0, |total| {
            (downloaded_bytes as f32 / total as f32).clamp(
                0.0,
                if status == DownloadStatus::Completed {
                    1.0
                } else {
                    0.99
                },
            )
        })
    };
    let transferred = total_bytes.map_or_else(
        || format_download_bytes(downloaded_bytes),
        |total| format_download_transfer(downloaded_bytes, total),
    );
    let bytes_per_second = if status == DownloadStatus::Downloading {
        live_progress.map_or(0, |progress| progress.bytes_per_second)
    } else {
        0
    };
    let speed = if bytes_per_second == 0 {
        "—".into()
    } else {
        format_download_rate(bytes_per_second)
    };
    let remaining = total_bytes
        .filter(|_| bytes_per_second > 0)
        .map(|total| {
            total
                .saturating_sub(downloaded_bytes)
                .div_ceil(bytes_per_second)
        })
        .filter(|remaining| *remaining > 0)
        .map_or_else(|| "—".into(), format_download_remaining);
    DownloadRowTransferPresentation {
        fraction,
        transferred,
        speed,
        remaining,
    }
}

pub(crate) struct DownloadRowDragCandidate {
    pub(crate) task_id: DownloadTaskId,
    pub(crate) origin: gpui_kit::Point<gpui_kit::Pixels>,
    pub(crate) visible_task_ids: Arc<Vec<DownloadTaskId>>,
}

#[derive(Debug, Default)]
pub(crate) struct DownloadContextCapabilities {
    pub(crate) resume_targets: Vec<DownloadTaskId>,
    pub(crate) retry_targets: Vec<DownloadTaskId>,
    pub(crate) redownload_targets: Vec<DownloadTaskId>,
    pub(crate) pause_targets: Vec<DownloadTaskId>,
    pub(crate) cancel_targets: Vec<DownloadTaskId>,
    pub(crate) can_move_queue: bool,
    pub(crate) queue_top: bool,
    pub(crate) queue_up: bool,
    pub(crate) queue_down: bool,
    pub(crate) queue_bottom: bool,
    pub(crate) can_remove: bool,
    pub(crate) single_artifact: Option<DownloadTaskId>,
    pub(crate) single_archive_artifact: Option<DownloadTaskId>,
    pub(crate) single_replace_url: Option<DownloadTaskId>,
    pub(crate) single_move_directory: Option<DownloadTaskId>,
    pub(crate) single_rename_file: Option<DownloadTaskId>,
    pub(crate) selected_known_bytes: u128,
    pub(crate) selected_unknown_sizes: usize,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DownloadContextMenuPlan {
    pub(crate) artifact: bool,
    pub(crate) archive_artifact: bool,
    pub(crate) copy_url: bool,
    pub(crate) task_window: bool,
    pub(crate) replace_url: bool,
    pub(crate) move_directory: bool,
    pub(crate) rename_file: bool,
    pub(crate) resume: bool,
    pub(crate) retry: bool,
    pub(crate) redownload: bool,
    pub(crate) pause: bool,
    pub(crate) cancel: bool,
    pub(crate) queue_top: bool,
    pub(crate) queue_up: bool,
    pub(crate) queue_down: bool,
    pub(crate) queue_bottom: bool,
    pub(crate) remove: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum DownloadFileHashPhase {
    #[default]
    Idle,
    Computing,
    Ready(crate::downloads::file_hash::FileHashDigest),
    Failed(String),
}

#[derive(Debug, Default)]
pub(crate) struct DownloadFileHashState {
    pub(crate) task_id: Option<DownloadTaskId>,
    pub(crate) final_path: Option<PathBuf>,
    pub(crate) generation: u64,
    pub(crate) cancel_flag: Option<Arc<AtomicBool>>,
    pub(crate) phase: DownloadFileHashPhase,
    pub(crate) copied_algorithm: Option<crate::downloads::file_hash::ChecksumAlgorithm>,
}

pub(crate) struct DownloadVerificationHashView {
    pub(crate) phase: DownloadFileHashPhase,
    pub(crate) expected_input: gpui_kit::Entity<InputState>,
    pub(crate) expected_value: String,
    pub(crate) copied_algorithm: Option<crate::downloads::file_hash::ChecksumAlgorithm>,
}

pub(crate) struct DownloadDetailView<'a> {
    pub(crate) task: &'a DownloadEngineTask,
    pub(crate) detail: Option<&'a DownloadTaskDetail>,
    pub(crate) detail_error: Option<&'a str>,
    pub(crate) progress: Option<&'a DownloadProgress>,
    pub(crate) active_tab: DownloadDetailTab,
    pub(crate) height: f32,
    pub(crate) drag_start_y: Rc<Cell<Pixels>>,
    pub(crate) scroll: ScrollHandle,
    pub(crate) main_window: Entity<MainWindow>,
    pub(crate) file_hash: Option<DownloadVerificationHashView>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DownloadSortKey {
    #[default]
    Queue,
    Name,
    Size,
    Progress,
    Status,
    Created,
}

impl DownloadSortKey {
    pub(crate) const ALL: [Self; 6] = [
        Self::Queue,
        Self::Name,
        Self::Size,
        Self::Progress,
        Self::Status,
        Self::Created,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Queue => "队列顺序",
            Self::Name => "名称",
            Self::Size => "大小",
            Self::Progress => "进度",
            Self::Status => "状态",
            Self::Created => "添加时间",
        }
    }

    pub(crate) const fn diagnostic_name(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Name => "name",
            Self::Size => "size",
            Self::Progress => "progress",
            Self::Status => "status",
            Self::Created => "created",
        }
    }

    pub(crate) fn from_diagnostic_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|key| key.diagnostic_name() == name)
    }

    pub(crate) const fn default_descending(self) -> bool {
        matches!(self, Self::Size | Self::Progress | Self::Created)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DownloadSortState {
    pub(crate) key: DownloadSortKey,
    pub(crate) descending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DownloadListColumn {
    Name,
    Category,
    Progress,
    Status,
    Created,
    SavePath,
    CompletedAt,
    Duration,
}

impl DownloadListColumn {
    pub(crate) const ALL: [Self; 8] = [
        Self::Name,
        Self::Category,
        Self::Progress,
        Self::Status,
        Self::Created,
        Self::SavePath,
        Self::CompletedAt,
        Self::Duration,
    ];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Category => "category",
            Self::Progress => "progress",
            Self::Status => "status",
            Self::Created => "created",
            Self::SavePath => "save_path",
            Self::CompletedAt => "completed_at",
            Self::Duration => "duration",
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Name => "名称",
            Self::Category => "分类",
            Self::Progress => "进度 / 速度 / 剩余",
            Self::Status => "状态",
            Self::Created => "添加时间",
            Self::SavePath => "保存路径",
            Self::CompletedAt => "完成时间",
            Self::Duration => "耗时",
        }
    }

    pub(crate) const fn is_required(self) -> bool {
        matches!(self, Self::Name | Self::Status)
    }

    pub(crate) const fn width(self) -> Option<f32> {
        match self {
            Self::Name => None,
            Self::Category => Some(DOWNLOAD_CATEGORY_COLUMN_WIDTH),
            Self::Progress => Some(DOWNLOAD_PROGRESS_COLUMN_WIDTH),
            Self::Status => Some(DOWNLOAD_STATUS_COLUMN_WIDTH),
            Self::Created => Some(DOWNLOAD_CREATED_COLUMN_WIDTH),
            Self::SavePath => Some(DOWNLOAD_SAVE_PATH_COLUMN_WIDTH),
            Self::CompletedAt => Some(DOWNLOAD_COMPLETED_COLUMN_WIDTH),
            Self::Duration => Some(DOWNLOAD_DURATION_COLUMN_WIDTH),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DownloadListColumnConfig {
    pub(crate) category: bool,
    pub(crate) progress: bool,
    pub(crate) created: bool,
    pub(crate) save_path: bool,
    pub(crate) completed_at: bool,
    pub(crate) duration: bool,
}

impl Default for DownloadListColumnConfig {
    fn default() -> Self {
        Self {
            category: true,
            progress: true,
            created: true,
            save_path: false,
            completed_at: false,
            duration: false,
        }
    }
}

impl DownloadListColumnConfig {
    pub(crate) fn from_saved(saved: Option<&[String]>) -> Self {
        let Some(saved) = saved else {
            return Self::default();
        };
        let has = |id: &str| saved.iter().any(|entry| entry == id);
        Self {
            category: has(DownloadListColumn::Category.id()),
            progress: has(DownloadListColumn::Progress.id()),
            created: has(DownloadListColumn::Created.id()),
            save_path: has(DownloadListColumn::SavePath.id()),
            completed_at: has(DownloadListColumn::CompletedAt.id()),
            duration: has(DownloadListColumn::Duration.id()),
        }
    }

    pub(crate) fn to_saved(self) -> Vec<String> {
        DownloadListColumn::ALL
            .into_iter()
            .filter(|column| self.is_visible(*column))
            .map(|column| column.id().to_owned())
            .collect()
    }

    pub(crate) const fn is_visible(self, column: DownloadListColumn) -> bool {
        match column {
            DownloadListColumn::Name | DownloadListColumn::Status => true,
            DownloadListColumn::Category => self.category,
            DownloadListColumn::Progress => self.progress,
            DownloadListColumn::Created => self.created,
            DownloadListColumn::SavePath => self.save_path,
            DownloadListColumn::CompletedAt => self.completed_at,
            DownloadListColumn::Duration => self.duration,
        }
    }

    pub(crate) fn set_visible(&mut self, column: DownloadListColumn, visible: bool) -> bool {
        if column.is_required() || self.is_visible(column) == visible {
            return false;
        }
        match column {
            DownloadListColumn::Name | DownloadListColumn::Status => return false,
            DownloadListColumn::Category => self.category = visible,
            DownloadListColumn::Progress => self.progress = visible,
            DownloadListColumn::Created => self.created = visible,
            DownloadListColumn::SavePath => self.save_path = visible,
            DownloadListColumn::CompletedAt => self.completed_at = visible,
            DownloadListColumn::Duration => self.duration = visible,
        }
        true
    }
}

pub(crate) fn format_download_task_duration(task: &DownloadEngineTask) -> String {
    if let Some(stats) = task.task.transfer_statistics()
        && stats.active_download_ms > 0
    {
        return format_duration((stats.active_download_ms / 1000).max(1));
    }
    if let Some(completed_at) = task.task.completed_at_unix_ms() {
        let elapsed_ms = completed_at.saturating_sub(task.task.created_at_unix_ms());
        if elapsed_ms > 0 {
            return format_duration(((elapsed_ms as u64) / 1000).max(1));
        }
    }
    "—".into()
}

pub(crate) fn download_task_name(task: &DownloadEngineTask) -> &str {
    task.final_path
        .as_ref()
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str())
        .or(task.task.request().file_name.as_deref())
        .or_else(|| {
            task.probe
                .as_ref()
                .and_then(|probe| probe.file_name.as_deref())
        })
        .unwrap_or("正在解析文件名")
}

pub(crate) fn download_failure_summary(error: &DownloadFault) -> &'static str {
    if let Some(reason) = crate::downloads::protocol_restart_summary(error) {
        return reason;
    }
    match error.code {
        DownloadFaultCode::InvalidRequest => "下载请求无效，请检查地址",
        DownloadFaultCode::NotFound => "下载任务或文件不存在",
        DownloadFaultCode::InvalidState => "当前状态无法执行此操作",
        DownloadFaultCode::Storage => "无法写入下载文件，请检查保存位置",
        DownloadFaultCode::DestinationExists => "目标位置已有同名文件",
        DownloadFaultCode::Network => "网络连接失败，请检查网络后重试",
        DownloadFaultCode::Protocol => "服务器响应异常，请重试",
        DownloadFaultCode::UnexpectedWebPage => "网站返回了网页，请在浏览器中完成验证后下载",
        DownloadFaultCode::Permission => "没有权限写入保存位置",
        DownloadFaultCode::DiskFull => "磁盘空间不足",
        DownloadFaultCode::FileInUse => "目标文件正在被其他程序使用",
        DownloadFaultCode::StorageDisconnected => "存储设备或网络驱动器已断开，请重新连接后重试",
        DownloadFaultCode::Cancelled => "下载已取消",
        DownloadFaultCode::Unavailable => "下载服务暂时不可用，请稍后重试",
        DownloadFaultCode::ResolutionRequired => {
            "下载地址解析已失效，请明确重试解析或跳过扩展后重试"
        }
        DownloadFaultCode::Internal => "下载发生内部错误，请重试",
    }
}

pub(crate) fn download_task_matches_search(task: &DownloadEngineTask, query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return true;
    }
    let query = query.to_lowercase();
    download_task_name(task).to_lowercase().contains(&query)
        || task
            .task
            .request()
            .source_url
            .to_lowercase()
            .contains(&query)
        || task
            .final_path
            .as_ref()
            .is_some_and(|path| path.to_string_lossy().to_lowercase().contains(&query))
}

pub(crate) fn download_status_sort_rank(status: DownloadStatus) -> u8 {
    match status {
        DownloadStatus::Downloading => 0,
        DownloadStatus::Probing => 1,
        DownloadStatus::Finalizing => 2,
        DownloadStatus::Verifying => 3,
        DownloadStatus::Waiting => 4,
        DownloadStatus::Created => 5,
        DownloadStatus::Paused => 6,
        DownloadStatus::Failed => 7,
        DownloadStatus::Completed => 8,
        DownloadStatus::Cancelled => 9,
    }
}

pub(crate) fn download_tasks_for_view(
    tasks: &[DownloadEngineTask],
    filter: DownloadTaskFilter,
    query: &str,
    sort: DownloadSortState,
) -> Vec<usize> {
    let mut visible = tasks
        .iter()
        .enumerate()
        .filter(|(_, task)| filter.matches(task.task.status()))
        .filter(|(_, task)| download_task_matches_search(task, query))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if sort.key == DownloadSortKey::Queue {
        return visible;
    }
    visible.sort_by(|left, right| {
        let left = &tasks[*left];
        let right = &tasks[*right];
        let ordering = match sort.key {
            DownloadSortKey::Queue => std::cmp::Ordering::Equal,
            DownloadSortKey::Name => download_task_name(left)
                .to_lowercase()
                .cmp(&download_task_name(right).to_lowercase()),
            DownloadSortKey::Size => left.total_bytes.cmp(&right.total_bytes),
            DownloadSortKey::Progress => {
                let left_progress = left
                    .total_bytes
                    .filter(|total| *total > 0)
                    .map_or(0.0, |total| left.downloaded_bytes as f64 / total as f64);
                let right_progress = right
                    .total_bytes
                    .filter(|total| *total > 0)
                    .map_or(0.0, |total| right.downloaded_bytes as f64 / total as f64);
                left_progress.total_cmp(&right_progress)
            }
            DownloadSortKey::Status => download_status_sort_rank(left.task.status())
                .cmp(&download_status_sort_rank(right.task.status())),
            DownloadSortKey::Created => left
                .task
                .created_at_unix_ms()
                .cmp(&right.task.created_at_unix_ms()),
        };
        if sort.descending {
            ordering.reverse()
        } else {
            ordering
        }
    });
    visible
}

pub(crate) fn set_download_sort(
    state: &mut DownloadSortState,
    key: DownloadSortKey,
    toggle: bool,
) -> bool {
    let next = if state.key == key && toggle && key != DownloadSortKey::Queue {
        DownloadSortState {
            key,
            descending: !state.descending,
        }
    } else {
        DownloadSortState {
            key,
            descending: key.default_descending(),
        }
    };
    if *state == next {
        return false;
    }
    *state = next;
    info!(
        event = "download.list.sort_changed",
        sort_key = key.diagnostic_name(),
        descending = state.descending,
        "download task presentation sort changed"
    );
    true
}

impl DownloadTaskFilter {
    pub(crate) const ALL: [Self; 6] = [
        Self::All,
        Self::Downloading,
        Self::Waiting,
        Self::Paused,
        Self::Completed,
        Self::Failed,
    ];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::All => "download-filter-all",
            Self::Downloading => "download-filter-downloading",
            Self::Waiting => "download-filter-waiting",
            Self::Paused => "download-filter-paused",
            Self::Completed => "download-filter-completed",
            Self::Failed => "download-filter-failed",
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Downloading => "下载中",
            Self::Waiting => "等待",
            Self::Paused => "暂停",
            Self::Completed => "已完成",
            Self::Failed => "失败",
        }
    }

    pub(crate) const fn diagnostic_name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Downloading => "downloading",
            Self::Waiting => "waiting",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    pub(crate) const fn empty_title(self) -> &'static str {
        match self {
            Self::All => "还没有下载任务",
            Self::Downloading => "暂无正在下载的任务",
            Self::Waiting => "暂无等待任务",
            Self::Paused => "暂无暂停任务",
            Self::Completed => "暂无已完成任务",
            Self::Failed => "暂无失败任务",
        }
    }

    pub(crate) const fn matches(self, status: DownloadStatus) -> bool {
        match self {
            Self::All => true,
            Self::Downloading => matches!(
                status,
                DownloadStatus::Probing
                    | DownloadStatus::Downloading
                    | DownloadStatus::Finalizing
                    | DownloadStatus::Verifying
            ),
            Self::Waiting => {
                matches!(status, DownloadStatus::Created | DownloadStatus::Waiting)
            }
            Self::Paused => matches!(status, DownloadStatus::Paused),
            Self::Completed => matches!(status, DownloadStatus::Completed),
            Self::Failed => matches!(status, DownloadStatus::Failed),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DownloadFilterCounts {
    pub(crate) all: usize,
    pub(crate) downloading: usize,
    pub(crate) waiting: usize,
    pub(crate) paused: usize,
    pub(crate) completed: usize,
    pub(crate) failed: usize,
}

impl DownloadFilterCounts {
    pub(crate) const fn get(&self, filter: DownloadTaskFilter) -> usize {
        match filter {
            DownloadTaskFilter::All => self.all,
            DownloadTaskFilter::Downloading => self.downloading,
            DownloadTaskFilter::Waiting => self.waiting,
            DownloadTaskFilter::Paused => self.paused,
            DownloadTaskFilter::Completed => self.completed,
            DownloadTaskFilter::Failed => self.failed,
        }
    }
}

pub(crate) fn download_filter_count_label(count: usize) -> String {
    if count < 1_000 {
        return count.to_string();
    }
    let mut value = count as f64;
    let mut suffix = "k";
    for candidate in ["k", "M", "B", "T", "P"] {
        value /= 1_000.0;
        suffix = candidate;
        if value < 1_000.0 {
            break;
        }
    }
    if value >= 100.0 {
        format!("{value:.0}{suffix}")
    } else {
        format!("{value:.1}{suffix}")
    }
}

pub(crate) fn download_filter_counts(
    statuses: impl IntoIterator<Item = DownloadStatus>,
) -> DownloadFilterCounts {
    let mut counts = DownloadFilterCounts::default();
    for status in statuses {
        counts.all += 1;
        if DownloadTaskFilter::Downloading.matches(status) {
            counts.downloading += 1;
        }
        if DownloadTaskFilter::Waiting.matches(status) {
            counts.waiting += 1;
        }
        if DownloadTaskFilter::Paused.matches(status) {
            counts.paused += 1;
        }
        if DownloadTaskFilter::Completed.matches(status) {
            counts.completed += 1;
        }
        if DownloadTaskFilter::Failed.matches(status) {
            counts.failed += 1;
        }
    }
    counts
}

pub(crate) fn reconcile_download_selection<T, Id: Copy + Eq + Hash>(
    primary: Option<Id>,
    selected: &mut HashSet<Id>,
    visible: &[T],
    id: impl Fn(&T) -> Id,
) -> Option<Id> {
    if primary.is_none() && selected.is_empty() {
        return None;
    }
    let visible_ids = visible.iter().map(&id).collect::<HashSet<_>>();
    selected.retain(|selected_id| visible_ids.contains(selected_id));
    let primary = primary
        .filter(|primary_id| visible_ids.contains(primary_id))
        .or_else(|| {
            visible
                .iter()
                .map(&id)
                .find(|visible_id| selected.contains(visible_id))
        });
    if let Some(primary_id) = primary {
        selected.insert(primary_id);
    }
    primary
}

pub(crate) fn select_download_filter(
    current: &mut DownloadTaskFilter,
    next: DownloadTaskFilter,
    visible_count: usize,
    total_count: usize,
) -> bool {
    if *current == next {
        return false;
    }
    *current = next;
    info!(
        filter = next.diagnostic_name(),
        visible_count, total_count, "download task filter changed"
    );
    true
}

pub(crate) fn update_download_selection(
    selected: &mut HashSet<DownloadTaskId>,
    primary: &mut Option<DownloadTaskId>,
    anchor: &mut Option<DownloadTaskId>,
    visible: &[DownloadTaskId],
    clicked: DownloadTaskId,
    control: bool,
    shift: bool,
) {
    if shift {
        *primary = Some(clicked);
        let anchor_id = anchor.unwrap_or(clicked);
        let start = visible
            .iter()
            .position(|candidate| *candidate == anchor_id)
            .unwrap_or(0);
        let end = visible
            .iter()
            .position(|candidate| *candidate == clicked)
            .unwrap_or(start);
        selected.clear();
        selected.extend(visible[start.min(end)..=start.max(end)].iter().copied());
    } else if control {
        if selected.remove(&clicked) {
            *primary = visible
                .iter()
                .copied()
                .find(|task_id| selected.contains(task_id));
        } else {
            selected.insert(clicked);
            *primary = Some(clicked);
        }
        *anchor = Some(clicked);
    } else {
        *primary = Some(clicked);
        selected.clear();
        selected.insert(clicked);
        *anchor = Some(clicked);
    }
}

pub(crate) fn prepare_download_context_selection(
    selected: &mut HashSet<DownloadTaskId>,
    primary: &mut Option<DownloadTaskId>,
    anchor: &mut Option<DownloadTaskId>,
    visible: &[DownloadTaskId],
    clicked: DownloadTaskId,
) -> Vec<DownloadTaskId> {
    if !selected.contains(&clicked) {
        selected.clear();
        selected.insert(clicked);
        *primary = Some(clicked);
        *anchor = Some(clicked);
    }
    visible
        .iter()
        .filter(|task_id| selected.contains(task_id))
        .copied()
        .collect()
}

pub(crate) fn download_context_capabilities(
    tasks: &[DownloadEngineTask],
    selected: &[DownloadTaskId],
) -> DownloadContextCapabilities {
    let selected_tasks = crate::downloads::tasks_in_request_order(tasks, selected);
    DownloadContextCapabilities {
        selected_known_bytes: selected_tasks
            .iter()
            .filter_map(|task| task.total_bytes)
            .map(u128::from)
            .sum(),
        selected_unknown_sizes: selected_tasks
            .iter()
            .filter(|task| task.total_bytes.is_none())
            .count(),
        resume_targets: selected_tasks
            .iter()
            .filter(|task| {
                matches!(
                    task.task.status(),
                    DownloadStatus::Created | DownloadStatus::Paused
                )
            })
            .map(|task| task.task.id())
            .collect(),
        retry_targets: selected_tasks
            .iter()
            .filter(|task| {
                task.task.status() == DownloadStatus::Failed
                    && task.error.as_ref().is_some_and(|fault| {
                        fault.retryable
                            || (matches!(
                                fault.code,
                                nxtools_download::DownloadFaultCode::DiskFull
                                    | nxtools_download::DownloadFaultCode::FileInUse
                            ) && task.temporary_path.is_some()
                                && task.downloaded_bytes > 0)
                    })
            })
            .map(|task| task.task.id())
            .collect(),
        redownload_targets: selected_tasks
            .iter()
            .filter(|task| {
                matches!(
                    task.task.status(),
                    DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Cancelled
                )
            })
            .map(|task| task.task.id())
            .collect(),
        pause_targets: selected_tasks
            .iter()
            .filter(|task| {
                matches!(
                    task.task.status(),
                    DownloadStatus::Created
                        | DownloadStatus::Probing
                        | DownloadStatus::Waiting
                        | DownloadStatus::Downloading
                )
            })
            .map(|task| task.task.id())
            .collect(),
        cancel_targets: selected_tasks
            .iter()
            .filter(|task| {
                matches!(
                    task.task.status(),
                    DownloadStatus::Created
                        | DownloadStatus::Probing
                        | DownloadStatus::Waiting
                        | DownloadStatus::Downloading
                        | DownloadStatus::Paused
                )
            })
            .map(|task| task.task.id())
            .collect(),
        can_move_queue: !selected_tasks.is_empty()
            && selected_tasks.iter().all(|task| {
                task.queue_eligible
                    && matches!(
                        task.task.status(),
                        DownloadStatus::Created
                            | DownloadStatus::Probing
                            | DownloadStatus::Waiting
                            | DownloadStatus::Downloading
                            | DownloadStatus::Paused
                    )
            }),
        queue_top: false,
        queue_up: false,
        queue_down: false,
        queue_bottom: false,
        can_remove: !selected_tasks.is_empty()
            && selected_tasks.iter().all(|task| {
                !matches!(
                    task.task.status(),
                    DownloadStatus::Probing
                        | DownloadStatus::Waiting
                        | DownloadStatus::Downloading
                        | DownloadStatus::Finalizing
                        | DownloadStatus::Verifying
                )
            }),
        single_artifact: (selected_tasks.len() == 1)
            .then(|| selected_tasks[0])
            .filter(|task| task.task.status() == DownloadStatus::Completed)
            .filter(|task| task.has_final_artifact)
            .map(|task| task.task.id()),
        single_archive_artifact: (selected_tasks.len() == 1)
            .then(|| selected_tasks[0])
            .filter(|task| {
                crate::downloads::archive_handoff::completed_archive_artifact_path(task).is_some()
            })
            .map(|task| task.task.id()),
        single_replace_url: (selected_tasks.len() == 1)
            .then(|| selected_tasks[0])
            .filter(|task| {
                task.task.request().media.is_none()
                    && !task.queue_eligible
                    && matches!(
                        task.task.status(),
                        DownloadStatus::Failed | DownloadStatus::Paused
                    )
            })
            .map(|task| task.task.id()),
        single_move_directory: (selected_tasks.len() == 1)
            .then(|| selected_tasks[0])
            .filter(|task| {
                crate::downloads::task_mutation_ui::can_move_task_directory_snapshot(task)
            })
            .map(|task| task.task.id()),
        single_rename_file: (selected_tasks.len() == 1)
            .then(|| selected_tasks[0])
            .filter(|task| crate::downloads::task_mutation_ui::can_rename_task_file_snapshot(task))
            .map(|task| task.task.id()),
    }
}

pub(crate) fn download_queue_placement_capabilities(
    queue_order: &[DownloadTaskId],
    selected: &[DownloadTaskId],
) -> (bool, bool, bool, bool) {
    if queue_order.is_empty() || selected.is_empty() {
        return (false, false, false, false);
    }
    let selected = selected.iter().copied().collect::<HashSet<_>>();
    let indices = queue_order
        .iter()
        .enumerate()
        .filter_map(|(index, task_id)| selected.contains(task_id).then_some(index))
        .collect::<Vec<_>>();
    if indices.len() != selected.len() {
        return (false, false, false, false);
    }
    let first = indices.iter().copied().min().unwrap_or_default();
    let last = indices.iter().copied().max().unwrap_or_default();
    let can_move_up = first > 0;
    let can_move_down = last + 1 < queue_order.len();
    (can_move_up, can_move_up, can_move_down, can_move_down)
}

pub(crate) fn download_context_menu_plan(
    capabilities: &DownloadContextCapabilities,
    selected_count: usize,
) -> DownloadContextMenuPlan {
    let artifact = capabilities.single_artifact.is_some();
    DownloadContextMenuPlan {
        artifact,
        archive_artifact: selected_count == 1 && capabilities.single_archive_artifact.is_some(),
        copy_url: selected_count > 0,
        task_window: selected_count == 1,
        replace_url: selected_count == 1 && capabilities.single_replace_url.is_some(),
        move_directory: selected_count == 1 && capabilities.single_move_directory.is_some(),
        rename_file: selected_count == 1 && capabilities.single_rename_file.is_some(),
        resume: !capabilities.resume_targets.is_empty(),
        retry: !capabilities.retry_targets.is_empty(),
        redownload: !capabilities.redownload_targets.is_empty(),
        pause: !capabilities.pause_targets.is_empty(),
        cancel: !capabilities.cancel_targets.is_empty(),
        queue_top: capabilities.can_move_queue && capabilities.queue_top,
        queue_up: capabilities.can_move_queue && capabilities.queue_up,
        queue_down: capabilities.can_move_queue && capabilities.queue_down,
        queue_bottom: capabilities.can_move_queue && capabilities.queue_bottom,
        remove: selected_count > 0 && capabilities.can_remove,
    }
}

impl MainWindow {
    pub(crate) fn cancel_download_file_hash(&mut self) {
        if let Some(flag) = self.download_file_hash.cancel_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.download_file_hash.generation =
            self.download_file_hash.generation.wrapping_add(1).max(1);
        self.download_file_hash.task_id = None;
        self.download_file_hash.final_path = None;
        self.download_file_hash.phase = DownloadFileHashPhase::Idle;
        self.download_file_hash.copied_algorithm = None;
    }

    pub(crate) fn start_download_file_hash(
        &mut self,
        task_id: DownloadTaskId,
        final_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.cancel_download_file_hash();
        let generation = self.download_file_hash.generation.wrapping_add(1).max(1);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let correlation_id = uuid::Uuid::new_v4();
        let started = std::time::Instant::now();
        self.download_file_hash.task_id = Some(task_id);
        self.download_file_hash.final_path = Some(final_path.clone());
        self.download_file_hash.generation = generation;
        self.download_file_hash.cancel_flag = Some(cancel_flag.clone());
        self.download_file_hash.phase = DownloadFileHashPhase::Computing;
        self.download_file_hash.copied_algorithm = None;
        info!(
            event = "download.verification.hash_started",
            %correlation_id,
            task_id = %task_id.as_uuid(),
            generation,
            "download local file hash calculation started"
        );
        cx.notify();

        let background = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = background
                .spawn(async move {
                    crate::downloads::file_hash::compute_file_hashes(&final_path, &cancel_flag)
                })
                .await;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let _ = this.update(cx, |this, cx| {
                if this.download_file_hash.generation != generation
                    || this.download_file_hash.task_id != Some(task_id)
                {
                    info!(
                        event = "download.verification.hash_discarded",
                        %correlation_id,
                        task_id = %task_id.as_uuid(),
                        generation,
                        elapsed_ms,
                        "discarded stale download file hash result"
                    );
                    return;
                }
                this.download_file_hash.cancel_flag = None;
                match result {
                    Ok(digest) => {
                        info!(
                            event = "download.verification.hash_completed",
                            %correlation_id,
                            task_id = %task_id.as_uuid(),
                            generation,
                            bytes_read = digest.bytes_read,
                            elapsed_ms,
                            "download local file hash calculation completed"
                        );
                        this.download_file_hash.phase = DownloadFileHashPhase::Ready(digest);
                    }
                    Err(crate::downloads::file_hash::FileHashError::Cancelled) => {
                        info!(
                            event = "download.verification.hash_cancelled",
                            %correlation_id,
                            task_id = %task_id.as_uuid(),
                            generation,
                            elapsed_ms,
                            "download local file hash calculation cancelled"
                        );
                        this.download_file_hash.phase = DownloadFileHashPhase::Idle;
                    }
                    Err(error) => {
                        tracing::warn!(
                            event = "download.verification.hash_failed",
                            %correlation_id,
                            task_id = %task_id.as_uuid(),
                            generation,
                            error_code = error.diagnostic_code(),
                            elapsed_ms,
                            "download local file hash calculation failed"
                        );
                        this.download_file_hash.phase =
                            DownloadFileHashPhase::Failed(error.user_message());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn copy_download_file_hash(
        &mut self,
        task_id: DownloadTaskId,
        algorithm: crate::downloads::file_hash::ChecksumAlgorithm,
        cx: &mut Context<Self>,
    ) {
        if self.download_file_hash.task_id != Some(task_id) {
            return;
        }
        let DownloadFileHashPhase::Ready(digest) = &self.download_file_hash.phase else {
            return;
        };
        let value = digest.value(algorithm).to_owned();
        cx.write_to_clipboard(ClipboardItem::new_string(value));
        self.download_file_hash.copied_algorithm = Some(algorithm);
        info!(
            event = "download.verification.hash_copied",
            task_id = %task_id.as_uuid(),
            algorithm = algorithm.diagnostic_name(),
            "download local file hash copied to clipboard"
        );
        cx.notify();
    }

    pub(crate) fn retire_download_detail_scope(&mut self, cx: &mut Context<Self>) {
        self.cancel_download_file_hash();
        if let Some(scope) = self.download_detail_scope.take() {
            scope.retire();
            let application = self.downloads.clone();
            cx.defer(move |cx| {
                let _ = application.update(cx, |app, _| app.retire_task_detail_scope(&scope));
            });
        }
        self.requested_download_detail = None;
    }

    fn sync_download_detail_scope(
        &mut self,
        task_id: Option<DownloadTaskId>,
        cx: &mut Context<Self>,
    ) {
        if self
            .download_detail_scope
            .as_ref()
            .is_some_and(|scope| Some(scope.task_id()) != task_id || !scope.is_live())
        {
            self.retire_download_detail_scope(cx);
        }
    }

    pub(super) fn open_download_detail(&mut self, task_id: DownloadTaskId, cx: &mut Context<Self>) {
        if self.shell.active_module() != MainModule::Downloads
            || self.selected_download_task != Some(task_id)
            || self.selected_download_tasks.len() != 1
            || !self.downloads.upgrade().is_some_and(|app| {
                app.read(cx)
                    .tasks()
                    .iter()
                    .any(|task| task.task.id() == task_id)
            })
        {
            return;
        }
        self.retire_download_detail_scope(cx);
        self.download_detail_scope = Some(crate::downloads::DownloadDetailScope::new(task_id));
        info!(event="download.detail.opened",task_id=%task_id.as_uuid(),"download inspector explicitly opened");
        cx.notify();
    }

    pub(crate) fn clear_download_row_drag(&mut self) {
        self.download_row_drag_candidate = None;
    }

    #[cfg(test)]
    pub(crate) fn set_download_drag_hwnd_for_test(&mut self, hwnd: i64) {
        self.download_drag_hwnd_override = Some(hwnd);
    }

    fn take_download_row_drag_click_suppression(&mut self) -> bool {
        std::mem::take(&mut self.download_row_drag_suppress_click)
    }

    fn begin_download_row_drag_candidate(
        &mut self,
        task_id: DownloadTaskId,
        visible_task_ids: Arc<Vec<DownloadTaskId>>,
        eligible: bool,
        event: &gpui_kit::MouseDownEvent,
    ) {
        self.download_row_drag_suppress_click = false;
        if eligible
            && event.click_count == 1
            && !event.modifiers.alt
            && !event.modifiers.platform
            && !event.modifiers.control
            && !event.modifiers.shift
        {
            self.download_row_drag_candidate = Some(DownloadRowDragCandidate {
                task_id,
                origin: event.position,
                visible_task_ids,
            });
        } else {
            self.download_row_drag_candidate = None;
        }
    }

    fn advance_download_row_drag(
        &mut self,
        event: &gpui_kit::MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(candidate) = self.download_row_drag_candidate.as_ref() else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.download_row_drag_candidate = None;
            return;
        }
        let dx = f32::from(event.position.x - candidate.origin.x).abs();
        let dy = f32::from(event.position.y - candidate.origin.y).abs();
        if dx < 4.0 && dy < 4.0 {
            return;
        }
        let candidate = self
            .download_row_drag_candidate
            .take()
            .expect("active drag candidate");
        self.download_row_drag_suppress_click = true;
        let targets = if self.selected_download_tasks.contains(&candidate.task_id) {
            candidate
                .visible_task_ids
                .iter()
                .filter(|id| self.selected_download_tasks.contains(id))
                .copied()
                .collect::<Vec<_>>()
        } else {
            update_download_selection(
                &mut self.selected_download_tasks,
                &mut self.selected_download_task,
                &mut self.download_selection_anchor,
                candidate.visible_task_ids.as_ref(),
                candidate.task_id,
                false,
                false,
            );
            if self
                .download_detail_scope
                .as_ref()
                .is_some_and(|scope| Some(scope.task_id()) != self.selected_download_task)
            {
                self.retire_download_detail_scope(cx);
            }
            cx.notify();
            vec![candidate.task_id]
        };
        #[cfg(test)]
        let source_window_handle = self
            .download_drag_hwnd_override
            .or_else(|| crate::ui::native_window_handle(window))
            .unwrap_or_default();
        #[cfg(not(test))]
        let source_window_handle = crate::ui::native_window_handle(window).unwrap_or_default();
        let Some((platform, notifications, paths)) = self
            .downloads
            .upgrade()
            .and_then(|application| application.read(cx).prepare_task_files_drag(&targets))
        else {
            return;
        };
        let file_count = paths.len();
        let (path, paths, prefer_move) = if file_count == 1 {
            (
                paths.into_iter().next().expect("single completed path"),
                Vec::new(),
                false,
            )
        } else {
            (String::new(), paths, true)
        };
        match platform.send_command(nxtools_protocol::PlatformCommand::BeginFileDrag(
            nxtools_protocol::BeginFileDragCommand {
                path,
                source_window_handle,
                paths,
                prefer_move,
            },
        )) {
            Ok(correlation_id) => {
                info!(
                    event = "download.list.file_drag_requested",
                    %correlation_id,
                    file_count,
                    prefer_move,
                    source_window_handle,
                    "download list native file drag requested"
                );
            }
            Err(error) => {
                let message = error.to_string();
                tracing::warn!(
                    event = "download.list.file_drag_rejected",
                    file_count,
                    prefer_move,
                    source_window_handle,
                    error = %message,
                    "download list native file drag request rejected"
                );
                cx.defer(move |cx| {
                    notifications.update(cx, |notifications, cx| {
                        notifications.show_error(
                            "download-list-file-drag",
                            "无法开始拖拽文件",
                            message,
                            cx,
                        );
                    });
                });
            }
        }
    }

    fn finish_download_detail_resize(&mut self) {
        if let Some((correlation_id, started)) = self.download_detail_resize_gesture.take() {
            info!(
                event = "download.detail_resize.finished",
                correlation_id = %correlation_id,
                height = self.download_detail_height,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "download detail resize finished"
            );
        }
    }

    /// `uniform_list` measures sample rows before it renders the visible range, so the last report
    /// of a frame is the one that reaches the icon owner once the frame is done.
    fn report_download_icon_rows(&mut self, task_ids: &[DownloadTaskId], cx: &mut Context<Self>) {
        if self.download_icon_rows.replace(task_ids.to_vec()).is_some() {
            return;
        }
        let main_window = cx.entity().downgrade();
        cx.defer(move |cx| {
            let Ok((downloads, Some(task_ids))) = main_window.update(cx, |this, _| {
                (this.downloads.clone(), this.download_icon_rows.take())
            }) else {
                return;
            };
            let _ = downloads.update(cx, |application, cx| {
                application.show_task_icon_rows(task_ids, cx);
            });
        });
    }

    pub(crate) fn render_downloads(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let search_query = self
            .download_search_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let (tasks, snapshot_error) = self
            .downloads
            .upgrade()
            .map(|application| {
                let application = application.read(cx);
                (
                    application.task_snapshot(),
                    application.snapshot_error().map(str::to_owned),
                )
            })
            .unwrap_or_default();
        let total_count = tasks.len();
        let counts = download_filter_counts(tasks.iter().map(|task| task.task.status()));
        let visible_tasks = {
            #[cfg(feature = "profiling-tracy")]
            let _span = tracing::info_span!(
                "gpui.downloads.filter_and_sort",
                total = total_count
            )
            .entered();
            download_tasks_for_view(
                &tasks,
                self.download_filter,
                &search_query,
                self.download_sort,
            )
        };
        let selected_task_id = {
            #[cfg(feature = "profiling-tracy")]
            let _span = tracing::info_span!(
                "gpui.downloads.reconcile_selection",
                selected = self.selected_download_tasks.len(),
                visible = visible_tasks.len()
            )
            .entered();
            reconcile_download_selection(
                self.selected_download_task,
                &mut self.selected_download_tasks,
                &visible_tasks,
                |index| tasks[*index].task.id(),
            )
        };
        self.selected_download_task = selected_task_id;
        self.sync_download_detail_scope(selected_task_id, cx);
        let detail_task_id = selected_task_id.filter(|task_id| {
            self.download_detail_scope
                .as_ref()
                .is_some_and(|scope| scope.is_live() && scope.task_id() == *task_id)
        });
        let visible_task_ids = visible_tasks
            .iter()
            .map(|index| tasks[*index].task.id())
            .collect::<Vec<_>>();
        let selected_task_ids = visible_task_ids
            .iter()
            .filter(|task_id| self.selected_download_tasks.contains(task_id))
            .copied()
            .collect::<Vec<_>>();
        self.download_selection_anchor = self
            .download_selection_anchor
            .filter(|task_id| self.selected_download_tasks.contains(task_id))
            .or(selected_task_id);
        let selected_task = detail_task_id
            .and_then(|task_id| tasks.iter().find(|task| task.task.id() == task_id))
            .cloned();
        let (detail_snapshot, detail_error) = detail_task_id
            .and_then(|task_id| {
                self.downloads.upgrade().map(|application| {
                    let application = application.read(cx);
                    (
                        application.task_detail(task_id).cloned(),
                        application.task_detail_error(task_id).map(str::to_owned),
                    )
                })
            })
            .unwrap_or_default();
        let selected_progress = detail_task_id.and_then(|task_id| {
            self.downloads
                .upgrade()
                .and_then(|application| application.read(cx).progress(task_id).cloned())
        });
        let main_window = cx.entity();
        let batch_toolbar = (selected_task_ids.len() > 1).then(|| {
            let mut capabilities = download_context_capabilities(&tasks, &selected_task_ids);
            if capabilities.can_move_queue
                && let Some(application) = self.downloads.upgrade()
            {
                let (top, up, down, bottom) = download_queue_placement_capabilities(
                    application.read(cx).default_queue_order(),
                    &selected_task_ids,
                );
                capabilities.queue_top = top;
                capabilities.queue_up = up;
                capabilities.queue_down = down;
                capabilities.queue_bottom = bottom;
            }
            download_batch_toolbar(
                theme,
                self.downloads.clone(),
                main_window.clone(),
                selected_task_ids.clone(),
                capabilities,
                cx,
            )
        });
        if let Some(task_id) = detail_task_id {
            if self.requested_download_detail != Some(task_id) {
                self.requested_download_detail = Some(task_id);
                self.download_detail_scroll
                    .set_offset(point(px(0.0), px(0.0)));
                let application = self.downloads.clone();
                let scope = self.download_detail_scope.clone();
                cx.defer(move |cx| {
                    let Some(scope) = scope.filter(|scope| scope.is_live()) else {
                        return;
                    };
                    let _ = application.update(cx, |application, cx| {
                        application.bind_task_detail_scope(scope);
                        application.request_task_detail(task_id, cx);
                    });
                });
            }
        } else {
            self.retire_download_detail_scope(cx);
        }
        if self.download_hash_input_task != detail_task_id {
            self.download_hash_input_task = detail_task_id;
            if !self
                .download_expected_hash_input
                .read(cx)
                .value()
                .is_empty()
            {
                let expected_input = self.download_expected_hash_input.clone();
                window.defer(cx, move |window, cx| {
                    expected_input.update(cx, |input, cx| input.replace_all("", window, cx));
                });
            }
        }
        let detail_tab = self.download_detail_tab;
        let detail_height = clamp_download_detail_height(
            self.download_detail_height,
            window.viewport_size().height.as_f32(),
        );
        let detail_drag_start_y = self.download_detail_drag_start_y.clone();
        let detail_scroll = self.download_detail_scroll.clone();
        let download_application = self.downloads.clone();
        let detail_main_window = main_window.clone();
        let expected_hash_input = self.download_expected_hash_input.clone();
        let expected_hash_value = self
            .download_expected_hash_input
            .read(cx)
            .value()
            .to_string();
        let selected_task_detail = selected_task.map(|task| {
            let task_id = task.task.id();
            let (hash_phase, copied_algorithm) = if self.download_file_hash.task_id == Some(task_id)
                && self.download_file_hash.final_path == task.final_path
            {
                (
                    self.download_file_hash.phase.clone(),
                    self.download_file_hash.copied_algorithm,
                )
            } else {
                (DownloadFileHashPhase::Idle, None)
            };
            download_task_detail(
                theme,
                DownloadDetailView {
                    task: &task,
                    detail: detail_snapshot.as_ref(),
                    detail_error: detail_error.as_deref(),
                    progress: selected_progress.as_ref(),
                    active_tab: detail_tab,
                    height: detail_height,
                    drag_start_y: detail_drag_start_y,
                    scroll: detail_scroll,
                    main_window: detail_main_window,
                    file_hash: Some(DownloadVerificationHashView {
                        phase: hash_phase,
                        expected_input: expected_hash_input,
                        expected_value: expected_hash_value,
                        copied_algorithm,
                    }),
                },
            )
            .into_any_element()
        });
        let visible_count = visible_tasks.len();
        // Indices only address this captured immutable owner snapshot, never a refreshed Vec.
        let virtual_tasks = tasks;
        let virtual_indices = visible_tasks;
        let virtual_task_ids = Arc::new(visible_task_ids);
        let virtual_main_window = main_window.clone();
        let download_columns = self.download_columns;
        #[cfg(test)]
        projection_tests::after_projection(cx);
        let task_list = uniform_list(
            "download-task-list",
            visible_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                #[cfg(test)]
                projection_tests::observe_range(range.clone());
                this.report_download_icon_rows(
                    virtual_task_ids.get(range.clone()).unwrap_or_default(),
                    cx,
                );
                let application = this.downloads.upgrade();
                let application = application.as_ref().map(|application| application.read(cx));
                let row_columns = this.download_columns;
                range
                    .filter_map(|index| {
                        let task = virtual_tasks.get(*virtual_indices.get(index)?)?;
                        let task_id = *virtual_task_ids.get(index)?;
                        // Never resolve an old index against the current owner's replacement Vec.
                        (task.task.id() == task_id).then(|| {
                            download_task_row(
                                theme,
                                this.downloads.clone(),
                                virtual_main_window.clone(),
                                DownloadRowSelection {
                                    selected: this.selected_download_tasks.contains(&task_id),
                                    visible_task_ids: virtual_task_ids.clone(),
                                },
                                task,
                                application.and_then(|application| application.progress(task_id)),
                                application
                                    .and_then(|application| application.task_icon_path(task_id))
                                    .map(|path| path.to_path_buf()),
                                row_columns,
                            )
                        })
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(&self.download_list_scroll);
        let filter_width = DownloadTaskFilter::ALL
            .into_iter()
            .map(|filter| {
                let label = format!(
                    "{} {}",
                    filter.label(),
                    download_filter_count_label(counts.get(filter))
                );
                label
                    .chars()
                    .map(|ch| if ch.is_ascii() { 8.0_f32 } else { 14.0_f32 })
                    .sum::<f32>()
                    + 24.0
            })
            .fold(DOWNLOAD_FILTER_SEGMENTED_WIDTH / 6.0, f32::max)
            .ceil()
            * 6.0;
        let filter_segments = segmented_control(
            theme,
            "download-filter-segments",
            self.download_filter.id(),
            DownloadTaskFilter::ALL
                .into_iter()
                .map(|filter| {
                    let filter_count = counts.get(filter);
                    SegmentedOption::new(
                        filter.id(),
                        format!(
                            "{} {}",
                            filter.label(),
                            download_filter_count_label(filter_count)
                        ),
                        cx.listener(move |this, _, _, cx| {
                            if select_download_filter(
                                &mut this.download_filter,
                                filter,
                                filter_count,
                                total_count,
                            ) {
                                let selected_visible =
                                    this.downloads.upgrade().is_some_and(|app| {
                                        app.read(cx).tasks().iter().any(|task| {
                                            Some(task.task.id()) == this.selected_download_task
                                                && filter.matches(task.task.status())
                                        })
                                    });
                                if !selected_visible {
                                    this.retire_download_detail_scope(cx);
                                }
                                this.download_list_scroll
                                    .scroll_to_item(0, ScrollStrategy::Top);
                                cx.notify();
                            }
                        }),
                    )
                })
                .collect(),
            cx,
        );
        let filter_summary =
            if self.download_filter == DownloadTaskFilter::All && search_query.is_empty() {
                format!("共 {total_count} 项")
            } else {
                format!("显示 {visible_count} / {total_count}")
            };
        let search_input = self.download_search_input.clone();
        let clear_search_input = self.download_search_input.clone();
        let sort_state = self.download_sort;
        let sort_main_window = main_window.clone();
        let sort_label = if sort_state.key == DownloadSortKey::Queue {
            sort_state.key.label().to_owned()
        } else {
            format!(
                "{} {}",
                sort_state.key.label(),
                if sort_state.descending { "↓" } else { "↑" }
            )
        };
        let settings_download_application = self.downloads.clone();
        let schedule_download_application = self.downloads.clone();
        let new_download_application = download_application.clone();
        let batch_import_application = self.downloads.clone();
        let search_group = InputGroup::new("download-search-group")
            .input(Input::new(&search_input).aria_label("搜索下载任务"))
            .addon(
                InputGroupAddon::new("download-search-icon").child(Icon::new(MaterialIcon::Search)),
            )
            .when(!search_query.is_empty(), |group| {
                group.addon(
                    InputGroupAddon::new("download-search-clear-addon")
                        .align(InputGroupAddonAlignment::InlineEnd)
                        .child(
                            InputGroupButton::new("download-search-clear")
                                .icon(Icon::new(MaterialIcon::Close))
                                .accessibility_label("清除搜索")
                                .tooltip("清除搜索")
                                .on_click(move |_, window, cx| {
                                    clear_search_input
                                        .update(cx, |input, cx| input.replace_all("", window, cx));
                                }),
                        ),
                )
            });
        let download_header_trailing = div()
            .debug_selector(|| "download-module-header-actions".into())
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .debug_selector(|| "download-search".into())
                    .w(px(188.0))
                    .child(search_group),
            )
            .child(
                Toolbar::new("download-header-toolbar").content(
                    ToolbarGroup::new("download-header-command-group")
                        .label("下载操作")
                        .child(
                            icon_action("download-settings", MaterialIcon::Settings, "下载设置…")
                                .ghost()
                                .on_click(move |_, _, cx| {
                                    let application = settings_download_application.clone();
                                    cx.defer(move |cx| {
                                        let _ = application.update(cx, |application, cx| {
                                            application.open_settings_window(cx)
                                        });
                                    });
                                }),
                        )
                        .child(
                            icon_action("download-schedule", MaterialIcon::History, "下载计划…")
                                .ghost()
                                .on_click(move |_, _, cx| {
                                    let application = schedule_download_application.clone();
                                    cx.defer(move |cx| {
                                        let _ = application.update(cx, |application, cx| {
                                            application.open_schedule_window(cx)
                                        });
                                    });
                                }),
                        )
                        .child(
                            labelled_icon_action(
                                "download-new-task",
                                MaterialIcon::Add,
                                "新建下载…",
                            )
                            .custom(crate::ui::components::action::primary_button_variant(
                                theme, cx,
                            ))
                            .on_click(move |_, _, cx| {
                                let application = new_download_application.clone();
                                cx.defer(move |cx| {
                                    let _ = application.update(cx, |application, cx| {
                                        application.open_new_download_window(cx)
                                    });
                                });
                            }),
                        ),
                ),
            )
            .child(
                Toolbar::new("download-header-secondary-toolbar")
                    .p_0()
                    .gap_1()
                    .content(
                        ToolbarGroup::new("download-header-secondary-group")
                            .label("批量导入")
                            .content(
                                Button::new("download-batch-import")
                                    .debug_selector(|| "download-batch-import".into())
                                    .outline()
                                    .with_size(gpui_kit::component::Size::Medium)
                                    .icon(Icon::new(MaterialIcon::ContentPaste))
                                    .label("批量导入…")
                                    .on_click(move |_, _, cx| {
                                        let application = batch_import_application.clone();
                                        cx.defer(move |cx| {
                                            let _ = application.update(cx, |application, cx| {
                                                application
                                                    .open_batch_import_window(Vec::new(), cx);
                                            });
                                        });
                                    }),
                            ),
                    ),
            )
            .into_any_element();
        div()
            .size_full()
            .bg(theme.canvas)
            .flex()
            .flex_col()
            .child(
                ModuleHeader::new(
                    "download-module-header",
                    "download-module-header-title",
                    "download-module-header-metadata",
                    "下载",
                    filter_summary.clone(),
                )
                .trailing(download_header_trailing)
                .metadata_monospace()
                .render(theme),
            )
            .child(
                div()
                    .id("download-filter-strip")
                    .debug_selector(|| "download-filter-strip".into())
                    .h(px(DOWNLOAD_FILTER_STRIP_HEIGHT))
                    .px(px(12.0))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .bg(theme.surface)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().id("download-filter-scroll")
                            .max_w(px(filter_width))
                            .flex_1().min_w_0().overflow_x_scroll()
                            .child(div().w(px(filter_width)).flex_none().child(filter_segments)),
                    )
                    .child(
                        div()
                            .debug_selector(|| "download-sort".into())
                            .h(px(CONTROL_HEIGHT_ACTION))
                            .flex_none()
                            .flex()
                            .items_center()
                            .child(
                                action_button("download-sort", sort_label)
                                    .dropdown_menu_with_anchor(
                                        Anchor::TopRight,
                                        move |menu, _window, _cx| {
                                            DownloadSortKey::ALL.into_iter().fold(
                                                menu.min_w(px(160.0)).max_w(px(180.0)),
                                                |menu, key| {
                                                    let sort_main_window = sort_main_window.clone();
                                                    menu.item(
                                                        PopupMenuItem::new(key.label())
                                                            .checked(key == sort_state.key)
                                                            .on_click(move |_event, _window, cx| {
                                                                sort_main_window.update(
                                                                    cx,
                                                                    |window, cx| {
                                                                        if set_download_sort(
                                                                            &mut window
                                                                                .download_sort,
                                                                            key,
                                                                            false,
                                                                        ) {
                                                                            window
                                                                                .download_list_scroll
                                                                                .scroll_to_item(
                                                                                    0,
                                                                                    ScrollStrategy::Top,
                                                                                );
                                                                            // Persist the
                                                                            // preference for the
                                                                            // next launch.
                                                                            persist_download_sort(
                                                                                window,
                                                                                cx,
                                                                            );
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                );
                                                            }),
                                                    )
                                                },
                                            )
                                        },
                                    ),
                            ),
                    )
                    .child({
                        let columns_main_window = main_window.clone();
                        div()
                            .debug_selector(|| "download-columns".into())
                            .h(px(CONTROL_HEIGHT_ACTION))
                            .flex_none()
                            .flex()
                            .items_center()
                            .child(
                                gpui_kit::component::popover::Popover::new(
                                    "download-columns-popover",
                                )
                                .anchor(gpui_kit::Anchor::TopRight)
                                .trigger(
                                    action_button("download-columns-trigger", "显示列")
                                        .debug_selector(|| "download-columns-trigger".into()),
                                )
                                .content(move |_, _, cx| {
                                    let current_columns =
                                        columns_main_window.read(cx).download_columns;
                                    let reset_window = columns_main_window.clone();
                                    let mut panel = div()
                                        .debug_selector(|| "download-columns-panel".into())
                                        .w(px(196.0))
                                        .flex()
                                        .flex_col()
                                        .gap_1();
                                    for column in DownloadListColumn::ALL {
                                        let toggle_window = columns_main_window.clone();
                                        let id = gpui_kit::SharedString::from(format!(
                                            "download-column-toggle-{}",
                                            column.id()
                                        ));
                                        let selector = format!(
                                            "download-column-toggle-{}",
                                            column.id()
                                        );
                                        panel = panel.child(
                                            Checkbox::new(id)
                                                .debug_selector(move || selector.clone())
                                                .label(column.label())
                                                .small()
                                                .checked(current_columns.is_visible(column))
                                                .disabled(column.is_required())
                                                .on_change(move |checked, _, cx| {
                                                    let checked = *checked;
                                                    toggle_window.update(cx, |window, cx| {
                                                        if window
                                                            .download_columns
                                                            .set_visible(column, checked)
                                                        {
                                                            info!(
                                                                event = "download.list.columns_changed",
                                                                column = column.id(),
                                                                visible = checked,
                                                                "download list column visibility changed"
                                                            );
                                                            persist_download_columns(window, cx);
                                                            cx.notify();
                                                        }
                                                    });
                                                }),
                                        );
                                    }
                                    panel.child(
                                        div()
                                            .pt_1()
                                            .mt_1()
                                            .border_t_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .justify_end()
                                            .child(
                                                Button::new("download-columns-reset")
                                                    .debug_selector(|| {
                                                        "download-columns-reset".into()
                                                    })
                                                    .label("恢复默认")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(
                                                        current_columns
                                                            == DownloadListColumnConfig::default(),
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        reset_window.update(cx, |window, cx| {
                                                            let default =
                                                                DownloadListColumnConfig::default();
                                                            if window.download_columns != default {
                                                                window.download_columns = default;
                                                                info!(
                                                                    event = "download.list.columns_reset",
                                                                    "download list columns reset to defaults"
                                                                );
                                                                persist_download_columns(
                                                                    window, cx,
                                                                );
                                                                cx.notify();
                                                            }
                                                        });
                                                    }),
                                            ),
                                    )
                                }),
                            )
                    }),
            )
            .child(
                div()
                    .id("download-workspace-pane")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .on_drag_move(cx.listener(
                        |this, event: &DragMoveEvent<ResizeDownloadDetail>, window, cx| {
                            let drag = event.drag(cx);
                            let delta_y = (drag.start_y.get() - event.event.position.y).as_f32();
                            let next = clamp_download_detail_height(
                                drag.start_height + delta_y,
                                window.viewport_size().height.as_f32(),
                            );
                            if (this.download_detail_height - next).abs() >= 1.0 {
                                this.download_detail_height = next;
                                cx.notify();
                            }
                        },
                    ))
                    .on_mouse_move(cx.listener(
                        |this, event: &gpui_kit::MouseMoveEvent, window, cx| {
                            this.advance_download_row_drag(event, window, cx);
                        },
                    ))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            this.finish_download_detail_resize();
                            this.clear_download_row_drag();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            this.finish_download_detail_resize();
                            this.clear_download_row_drag();
                        }),
                    )
                    .when_some(batch_toolbar, |workspace, toolbar| {
                        workspace.child(toolbar)
                    })
                    .when_some(snapshot_error, |workspace, error| {
                        workspace.child(inline_error_state(
                            theme,
                            "download-snapshot-error",
                            "下载列表刷新失败",
                            error,
                        ))
                    })
                    .child(download_table_header(
                        theme,
                        self.download_sort,
                        download_columns,
                        main_window,
                    ))
                    .child(if visible_count == 0 {
                        if total_count == 0 {
                            // Clickable guidance: when the application entity
                            // is reachable, the whole empty state opens the
                            // new-download dialog; detached render paths keep
                            // the static empty state.
                            let empty = empty_state(
                                theme,
                                "download-empty-state",
                                MaterialIcon::Download,
                                "还没有下载任务",
                                "点击右上角新建下载，提交真实 HTTP 或 HTTPS 地址；也可以从浏览器直接发起下载。",
                            );
                            match self.downloads.upgrade() {
                                Some(open_application) => interactive_state(
                                    "download-empty-state-action",
                                    empty,
                                    cx.listener(move |_, _, _, cx| {
                                        let application = open_application.clone();
                                        cx.defer(move |cx| {
                                            application.update(cx, |application, cx| {
                                                application.open_new_download_window(cx);
                                            });
                                        });
                                    }),
                                )
                                .into_any_element(),
                                None => empty.into_any_element(),
                            }
                        } else if !search_query.is_empty() {
                            empty_state(
                                theme,
                                "download-search-empty-state",
                                MaterialIcon::Search,
                                "没有匹配的下载任务",
                                "尝试缩短关键词，或切换到其他状态分类。",
                            )
                            .into_any_element()
                        } else {
                            empty_state(
                                theme,
                                "download-filter-empty-state",
                                MaterialIcon::Download,
                                self.download_filter.empty_title(),
                                "任务状态变化后会自动出现在这里。",
                            )
                            .into_any_element()
                        }
                    } else {
                        div()
                            .id("download-task-list-scroll")
                            .debug_selector(|| "download-task-list-viewport".into())
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .bg(theme.canvas)
                            .child(task_list)
                            .vertical_scrollbar(&self.download_list_scroll)
                            .into_any_element()
                    })
                    .when_some(selected_task_detail, |workspace, detail| {
                        workspace.child(detail)
                    }),
            )
            .into_any_element()
    }
}
fn download_bounded_tooltip(
    selector: &'static str,
    message: String,
) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView {
    bounded_text_tooltip(selector, message, false)
}

#[allow(
    clippy::too_many_arguments,
    reason = "download row projection and selection state"
)]
pub(crate) fn download_task_row(
    theme: Theme,
    application: gpui_kit::WeakEntity<DownloadApplication>,
    main_window: Entity<MainWindow>,
    selection: DownloadRowSelection,
    task: &DownloadEngineTask,
    live_progress: Option<&DownloadProgress>,
    icon_path: Option<PathBuf>,
    columns: DownloadListColumnConfig,
) -> AnyElement {
    #[cfg(test)]
    projection_tests::observe_row(task, live_progress);
    let DownloadRowSelection {
        selected,
        visible_task_ids,
    } = selection;
    let task_id = task.task.id();
    let element_id = task_id.as_uuid().to_string();
    let row_id = gpui_kit::SharedString::from(format!("download-task-row-{element_id}"));
    let secondary_id =
        gpui_kit::SharedString::from(format!("download-task-secondary-{element_id}"));
    let created_id = gpui_kit::SharedString::from(format!("download-task-created-{element_id}"));
    let save_path_id =
        gpui_kit::SharedString::from(format!("download-task-save-path-{element_id}"));
    let completed_id =
        gpui_kit::SharedString::from(format!("download-task-completed-{element_id}"));
    let duration_id = gpui_kit::SharedString::from(format!("download-task-duration-{element_id}"));
    let name_id = gpui_kit::SharedString::from(format!("download-task-name-text-{element_id}"));
    let status = task.task.status();
    let created_at_unix_ms = task.task.created_at_unix_ms();
    let completed_at_unix_ms = task.task.completed_at_unix_ms();
    let save_directory = task.task.request().save_directory.display().to_string();
    let duration_text = format_download_task_duration(task);
    let name = download_task_name(task).to_owned();
    let category = task
        .task
        .request()
        .category_name
        .clone()
        .unwrap_or_else(|| "—".into());
    let total_bytes = live_progress
        .and_then(|progress| progress.total_bytes)
        .or(task.total_bytes);
    let (default_label, default_color) = download_status_presentation(theme, status);
    let (status_label, status_color) =
        if status == DownloadStatus::Waiting && task.waiting_for_space_bytes.is_some() {
            ("等待空间", theme.warning)
        } else if status == DownloadStatus::Finalizing {
            (
                live_progress
                    .and_then(|progress| progress.finishing.as_ref())
                    .map_or(default_label, crate::downloads::finishing_stage_label),
                default_color,
            )
        } else {
            (default_label, default_color)
        };
    let mut transfer = download_row_transfer_presentation(
        status,
        task.downloaded_bytes,
        task.total_bytes,
        live_progress,
    );
    if status == DownloadStatus::Completed {
        transfer.speed = task
            .task
            .transfer_statistics()
            .and_then(|statistics| statistics.bytes_per_second())
            .filter(|rate| *rate > 0)
            .map_or_else(|| "—".into(), format_download_rate);
    }
    #[cfg(test)]
    download_average_tests::observe_row_rate(task_id, &transfer.speed);
    let failed = task.error.is_some();
    let secondary_text = total_bytes.map_or_else(|| "大小未知".into(), format_download_bytes);
    let secondary_color = theme.text_secondary;
    let error_tooltip = task.error.as_ref().map(|error| error.message.clone());
    let has_icon_path = icon_path.is_some();
    let fallback_icon_color = theme.icon_muted;
    let row_open_application = application.clone();
    let context_application = application;
    let drag_eligible = task.task.status() == DownloadStatus::Completed && task.has_final_artifact;
    let drag_main_window = main_window.clone();
    let drag_visible_task_ids = visible_task_ids.clone();
    let click_main_window = main_window.clone();
    let click_visible_task_ids = visible_task_ids.clone();
    let right_click_main_window = main_window.clone();
    let right_click_visible_task_ids = visible_task_ids.clone();
    let context_main_window = main_window.clone();
    let context_visible_task_ids = visible_task_ids.clone();

    div()
        .id(row_id.clone())
        .debug_selector(move || row_id.to_string())
        .h(ordinary_rem(DOWNLOAD_TASK_ROW_HEIGHT))
        .flex_none()
        .border_l_2()
        .border_color(if selected { theme.accent } else { theme.canvas })
        .bg(if selected {
            theme.element_selected
        } else {
            theme.canvas
        })
        .hover(move |style| style.bg(theme.surface_hover))
        .active(move |style| style.bg(theme.surface_pressed))
        .on_mouse_down(MouseButton::Left, move |event, _window, cx| {
            let visible_task_ids = drag_visible_task_ids.clone();
            drag_main_window.update(cx, |window, _| {
                window.begin_download_row_drag_candidate(
                    task_id,
                    visible_task_ids,
                    drag_eligible,
                    event,
                );
            });
        })
        .on_click(move |event, _, cx| {
            if click_main_window.update(cx, |window, _| {
                window.take_download_row_drag_click_suppression()
            }) {
                return;
            }
            let modifiers = event.modifiers();
            let visible_task_ids = click_visible_task_ids.clone();
            click_main_window.update(cx, |window, cx| {
                update_download_selection(
                    &mut window.selected_download_tasks,
                    &mut window.selected_download_task,
                    &mut window.download_selection_anchor,
                    visible_task_ids.as_ref(),
                    task_id,
                    modifiers.control,
                    modifiers.shift,
                );
                if window
                    .download_detail_scope
                    .as_ref()
                    .is_some_and(|scope| Some(scope.task_id()) != window.selected_download_task)
                {
                    window.retire_download_detail_scope(cx);
                }
                cx.notify();
            });
            if event.click_count() >= 2 {
                let application = row_open_application.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        match application.row_double_click_action() {
                            nxtools_core::DownloadRowDoubleClickActionSettings::OpenFile => {
                                application.open_task_artifact(task_id, ShellOpenAction::Open, cx);
                            }
                            nxtools_core::DownloadRowDoubleClickActionSettings::OpenDirectory => {
                                application.open_task_artifact(
                                    task_id,
                                    ShellOpenAction::SelectInExplorer,
                                    cx,
                                );
                            }
                            nxtools_core::DownloadRowDoubleClickActionSettings::OpenTaskWindow => {
                                application.request_task_window(task_id, cx);
                            }
                        }
                    });
                });
            }
        })
        .on_mouse_down(MouseButton::Right, move |_event, _window, cx| {
            right_click_main_window.update(cx, |window, cx| {
                let targets = prepare_download_context_selection(
                    &mut window.selected_download_tasks,
                    &mut window.selected_download_task,
                    &mut window.download_selection_anchor,
                    right_click_visible_task_ids.as_ref(),
                    task_id,
                );
                if window
                    .download_detail_scope
                    .as_ref()
                    .is_some_and(|scope| Some(scope.task_id()) != window.selected_download_task)
                {
                    window.retire_download_detail_scope(cx);
                }
                info!(
                    event = "download.list.context_menu_requested",
                    selected_count = targets.len(),
                    "download task context menu requested"
                );
                cx.notify();
            });
        })
        .context_menu(move |menu, window, cx| {
            let task_ids = context_main_window.read(cx).selected_download_tasks.clone();
            let ordered_task_ids = context_visible_task_ids
                .iter()
                .filter(|task_id| task_ids.contains(task_id))
                .copied()
                .collect::<Vec<_>>();
            let capabilities = context_application
                .upgrade()
                .map(|application| {
                    let application = application.read(cx);
                    let mut capabilities =
                        download_context_capabilities(application.tasks(), &ordered_task_ids);
                    if capabilities.can_move_queue {
                        let (top, up, down, bottom) = download_queue_placement_capabilities(
                            application.default_queue_order(),
                            &ordered_task_ids,
                        );
                        capabilities.queue_top = top;
                        capabilities.queue_up = up;
                        capabilities.queue_down = down;
                        capabilities.queue_bottom = bottom;
                    }
                    capabilities
                })
                .unwrap_or_default();
            let detail_task = (ordered_task_ids.len() == 1).then(|| ordered_task_ids[0]);
            let menu = download_task_context_menu(
                theme,
                menu.action_context(context_main_window.read(cx).hotkey_focus.clone()),
                context_application.clone(),
                ordered_task_ids,
                capabilities,
                window,
                cx,
            );
            if let Some(task_id) = detail_task {
                let owner = context_main_window.downgrade();
                menu.separator().item(
                    download_popup_item(
                        theme,
                        "download-menu-view-details",
                        "查看详情",
                        MaterialIcon::Info,
                        MenuTone::Normal,
                    )
                    .on_click(move |_, _, cx| {
                        let owner = owner.clone();
                        cx.defer(move |cx| {
                            let _ =
                                owner.update(cx, |view, cx| view.open_download_detail(task_id, cx));
                        });
                    }),
                )
            } else {
                menu
            }
        })
        .child(
            div()
                .size_full()
                .pl_2()
                .pr_2()
                .border_l_2()
                .border_color(if selected {
                    theme.accent
                } else {
                    gpui_kit::rgba(0x00000000)
                })
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .size(px(40.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when_some(icon_path, |slot, path| {
                            slot.child(
                                div()
                                    .when(selected, |icon| {
                                        icon.debug_selector(|| {
                                            "download-task-shell-icon-selected".into()
                                        })
                                    })
                                    .size(px(40.0))
                                    .child(
                                        img(path)
                                            .size_full()
                                            .object_fit(ObjectFit::Contain)
                                            .with_loading(move || {
                                                div()
                                                    .size(ordinary_rem(30.0))
                                                    .child(
                                                        Icon::new(IconName::File)
                                                            .size_full()
                                                            .text_color(fallback_icon_color),
                                                    )
                                                    .into_any_element()
                                            })
                                            .with_fallback(move || {
                                                div()
                                                    .debug_selector(|| {
                                                        "download-task-image-load-fallback".into()
                                                    })
                                                    .size(ordinary_rem(30.0))
                                                    .child(
                                                        Icon::new(IconName::File)
                                                            .size_full()
                                                            .text_color(fallback_icon_color),
                                                    )
                                                    .into_any_element()
                                            }),
                                    ),
                            )
                        })
                        .when(!has_icon_path, |slot| {
                            slot.child(
                                div()
                                    .when(selected, |icon| {
                                        icon.debug_selector(|| {
                                            "download-task-file-fallback-selected".into()
                                        })
                                    })
                                    .size(ordinary_rem(30.0))
                                    .child(
                                        Icon::new(IconName::File)
                                            .size_full()
                                            .text_color(theme.icon_muted),
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .when(selected, |column| {
                            column.debug_selector(|| "download-task-name-selected".into())
                        })
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .id(name_id.clone())
                                .when(selected, |text| {
                                    text.debug_selector(|| {
                                        "download-task-name-text-selected".into()
                                    })
                                })
                                .tooltip(download_bounded_tooltip(
                                    "download-task-name-tooltip",
                                    name.clone(),
                                ))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(ordinary_rem(TEXT_WORKBENCH_BODY))
                                .line_height(ordinary_rem(LINE_HEIGHT_WORKBENCH_BODY))
                                .text_color(theme.text)
                                .child(name),
                        )
                        .child(
                            div()
                                .id(secondary_id.clone())
                                .when(selected, |text| {
                                    text.debug_selector(|| {
                                        "download-task-size-text-selected".into()
                                    })
                                })
                                .when(failed, |text| {
                                    text.debug_selector(|| "download-task-error-text".into())
                                })
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(ordinary_rem(TEXT_WORKBENCH_SUPPORT))
                                .line_height(ordinary_rem(LINE_HEIGHT_WORKBENCH_SUPPORT))
                                .text_color(secondary_color)
                                .child(secondary_text)
                                .when_some(error_tooltip, |line, message| {
                                    line.tooltip(move |window, cx| {
                                        Tooltip::element({
                                            let message = message.clone();
                                            move |_window, _cx| {
                                                div()
                                                    .debug_selector(|| {
                                                        "download-task-error-tooltip".into()
                                                    })
                                                    .w(px(DOWNLOAD_ERROR_TOOLTIP_WIDTH))
                                                    .h(px(DOWNLOAD_ERROR_TOOLTIP_MAX_HEIGHT))
                                                    .flex_none()
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .size_full()
                                                            .overflow_y_scrollbar()
                                                            .text_size(px(TEXT_LABEL))
                                                            .line_height(px(LINE_HEIGHT_LABEL))
                                                            .child(message.clone()),
                                                    )
                                            }
                                        })
                                        .max_w(px(DOWNLOAD_ERROR_TOOLTIP_SURFACE_MAX_WIDTH))
                                        .max_h(px(DOWNLOAD_ERROR_TOOLTIP_SURFACE_MAX_HEIGHT))
                                        .build(window, cx)
                                    })
                                }),
                        ),
                )
                .when(columns.is_visible(DownloadListColumn::Category), |row| {
                    row.child(
                        div()
                            .when(selected, |column| {
                                column.debug_selector(|| "download-task-category-selected".into())
                            })
                            .w(ordinary_rem(DOWNLOAD_CATEGORY_COLUMN_WIDTH))
                            .flex_none()
                            .text_size(ordinary_rem(TEXT_LABEL))
                            .text_color(theme.text_secondary)
                            .truncate()
                            .id(gpui_kit::SharedString::from(format!(
                                "download-category-{}",
                                task_id.as_uuid()
                            )))
                            .tooltip(move |window, cx| {
                                Tooltip::new(category.clone()).build(window, cx)
                            })
                            .child(
                                task.task
                                    .request()
                                    .category_name
                                    .clone()
                                    .unwrap_or_else(|| "—".into()),
                            ),
                    )
                })
                .when(columns.is_visible(DownloadListColumn::Progress), |row| {
                    row.child(
                        div()
                            .when(selected, |column| {
                                column.debug_selector(|| "download-task-progress-selected".into())
                            })
                            .w(ordinary_rem(DOWNLOAD_PROGRESS_COLUMN_WIDTH))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .h(ordinary_rem(LINE_HEIGHT_WORKBENCH_SUPPORT))
                                    .flex()
                                    .items_center()
                                    .font_family(UI_MONO_FONT_FAMILY)
                                    .text_size(ordinary_rem(TEXT_LABEL))
                                    .text_color(theme.text_secondary)
                                    .child(
                                        div()
                                            .when(selected, |value| {
                                                value.debug_selector(|| {
                                                    "download-task-transferred-selected".into()
                                                })
                                            })
                                            .w(ordinary_rem(DOWNLOAD_TRANSFERRED_COLUMN_WIDTH))
                                            .flex_none()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(transfer.transferred),
                                    )
                                    .child(
                                        div()
                                            .when(selected, |value| {
                                                value.debug_selector(|| {
                                                    "download-task-speed-selected".into()
                                                })
                                            })
                                            .w(ordinary_rem(DOWNLOAD_SPEED_COLUMN_WIDTH))
                                            .flex_none()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(transfer.speed),
                                    )
                                    .child(
                                        div()
                                            .when(selected, |value| {
                                                value.debug_selector(|| {
                                                    "download-task-remaining-selected".into()
                                                })
                                            })
                                            .w(ordinary_rem(DOWNLOAD_REMAINING_COLUMN_WIDTH))
                                            .flex_none()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(transfer.remaining),
                                    ),
                            )
                            .child(
                                div()
                                    .when(selected, |track| {
                                        track.debug_selector(|| {
                                            "download-task-progress-track-selected".into()
                                        })
                                    })
                                    .w_full()
                                    .child(
                                        download_aggregate_progress(
                                            element_id,
                                            transfer.fraction,
                                            status_color,
                                        )
                                        .loading(
                                            status == DownloadStatus::Finalizing
                                                && live_progress
                                                    .and_then(|progress| {
                                                        progress.finishing.as_ref()
                                                    })
                                                    .and_then(crate::downloads::finishing_ratio)
                                                    .is_none(),
                                        ),
                                    ),
                            ),
                    )
                })
                .child(
                    div()
                        .when(selected, |column| {
                            column.debug_selector(|| "download-task-status-selected".into())
                        })
                        .w(ordinary_rem(DOWNLOAD_STATUS_COLUMN_WIDTH))
                        .flex_none()
                        .text_size(ordinary_rem(TEXT_LABEL))
                        .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                        .text_color(status_color)
                        .id(gpui_kit::SharedString::from(format!(
                            "download-task-status-{}",
                            task_id.as_uuid()
                        )))
                        .when_some(
                            task.error
                                .as_ref()
                                .map(|error| {
                                    format!(
                                        "{}：{}",
                                        download_failure_summary(error),
                                        error.message
                                    )
                                })
                                .or_else(|| {
                                    (status == DownloadStatus::Waiting)
                                        .then_some(task.waiting_for_space_bytes)
                                        .flatten()
                                        .map(|shortfall| {
                                            format!(
                                                "等待磁盘空间，还差 {}，空间释放后将自动继续",
                                                format_download_bytes(shortfall)
                                            )
                                        })
                                }),
                            |status, message| {
                                status.tooltip(download_bounded_tooltip(
                                    "download-task-status-error-tooltip",
                                    message,
                                ))
                            },
                        )
                        .child(status_label),
                )
                .when(columns.is_visible(DownloadListColumn::Created), |row| {
                    row.child(
                        div()
                            .id(created_id.clone())
                            .when(selected, |column| {
                                column.debug_selector(|| "download-task-created-selected".into())
                            })
                            .w(ordinary_rem(DOWNLOAD_CREATED_COLUMN_WIDTH))
                            .flex_none()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(UI_MONO_FONT_FAMILY)
                            .text_size(ordinary_rem(TEXT_LABEL))
                            .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                            .text_color(theme.text_secondary)
                            .tooltip(move |window, cx| {
                                Tooltip::new(format_download_timestamp(created_at_unix_ms))
                                    .build(window, cx)
                            })
                            .child(format_download_created_compact(created_at_unix_ms)),
                    )
                })
                .when(columns.is_visible(DownloadListColumn::SavePath), |row| {
                    let tooltip_path = save_directory.clone();
                    row.child(
                        div()
                            .id(save_path_id.clone())
                            .when(selected, |column| {
                                column.debug_selector(|| "download-task-save-path-selected".into())
                            })
                            .w(ordinary_rem(DOWNLOAD_SAVE_PATH_COLUMN_WIDTH))
                            .flex_none()
                            .truncate()
                            .text_size(ordinary_rem(TEXT_LABEL))
                            .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                            .text_color(theme.text_secondary)
                            .tooltip(download_bounded_tooltip(
                                "download-task-save-path-tooltip",
                                tooltip_path,
                            ))
                            .child(save_directory),
                    )
                })
                .when(columns.is_visible(DownloadListColumn::CompletedAt), |row| {
                    let completed_label = completed_at_unix_ms
                        .map(format_download_created_compact)
                        .unwrap_or_else(|| "—".into());
                    row.child(
                        div()
                            .id(completed_id.clone())
                            .when(selected, |column| {
                                column.debug_selector(|| "download-task-completed-selected".into())
                            })
                            .w(ordinary_rem(DOWNLOAD_COMPLETED_COLUMN_WIDTH))
                            .flex_none()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(UI_MONO_FONT_FAMILY)
                            .text_size(ordinary_rem(TEXT_LABEL))
                            .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                            .text_color(theme.text_secondary)
                            .when_some(completed_at_unix_ms, |cell, ts| {
                                cell.tooltip(move |window, cx| {
                                    Tooltip::new(format_download_timestamp(ts)).build(window, cx)
                                })
                            })
                            .child(completed_label),
                    )
                })
                .when(columns.is_visible(DownloadListColumn::Duration), |row| {
                    row.child(
                        div()
                            .id(duration_id.clone())
                            .when(selected, |column| {
                                column.debug_selector(|| "download-task-duration-selected".into())
                            })
                            .w(ordinary_rem(DOWNLOAD_DURATION_COLUMN_WIDTH))
                            .flex_none()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(UI_MONO_FONT_FAMILY)
                            .text_size(ordinary_rem(TEXT_LABEL))
                            .line_height(ordinary_rem(LINE_HEIGHT_LABEL))
                            .text_color(theme.text_secondary)
                            .child(duration_text),
                    )
                }),
        )
        .into_any_element()
}
fn download_aggregate_progress(
    id: impl std::fmt::Display,
    fraction: f32,
    color: gpui_kit::Rgba,
) -> Progress {
    Progress::new(gpui_kit::SharedString::from(format!(
        "download-task-progress-{id}"
    )))
    .xsmall()
    .value(fraction * 100.0)
    .color(color)
    .accessibility_label("任务总体进度")
}

pub(crate) fn download_popup_item(
    theme: Theme,
    selector: &'static str,
    label: &'static str,
    icon: MaterialIcon,
    tone: MenuTone,
) -> PopupMenuItem {
    context_menu_item(theme, selector, label, icon, tone)
}

pub(crate) fn download_task_context_menu(
    theme: Theme,
    menu: PopupMenu,
    application: gpui_kit::WeakEntity<DownloadApplication>,
    task_ids: Vec<DownloadTaskId>,
    capabilities: DownloadContextCapabilities,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    let plan = download_context_menu_plan(&capabilities, task_ids.len());
    let artifact_task = capabilities.single_artifact;
    let batch_busy = application
        .read_with(cx, |application, _| application.batch_busy())
        .unwrap_or(true);
    let deletes_files = application
        .read_with(cx, |application, _| application.task_removal_deletes_file())
        .unwrap_or(false);
    let delete_file_label = if deletes_files {
        "删除文件…"
    } else {
        "从列表移除"
    };
    let batch_item = |selector: &'static str,
                      label: &'static str,
                      action: DownloadBatchAction,
                      icon: MaterialIcon,
                      targets: Vec<DownloadTaskId>| {
        let application = application.clone();
        download_popup_item(theme, selector, label, icon, MenuTone::Normal)
            .disabled(batch_busy)
            .on_click(move |_event, _window, cx| {
                let application = application.clone();
                let targets = targets.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.batch_action(targets, action, cx);
                    });
                });
            })
    };
    let queue_item = |selector: &'static str,
                      label: &'static str,
                      placement: DownloadQueuePlacement,
                      icon: MaterialIcon| {
        let application = application.clone();
        let task_ids = task_ids.clone();
        download_popup_item(theme, selector, label, icon, MenuTone::Normal)
            .disabled(batch_busy)
            .on_click(move |_event, _window, cx| {
                let application = application.clone();
                let task_ids = task_ids.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.move_queue_tasks(task_ids, placement, cx);
                    });
                });
            })
    };
    let artifact_item = |task_id: DownloadTaskId,
                         selector: &'static str,
                         label: &'static str,
                         action: ShellOpenAction,
                         icon: MaterialIcon| {
        let application = application.clone();
        download_popup_item(theme, selector, label, icon, MenuTone::Normal).on_click(
            move |_event, _window, cx| {
                let application = application.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.open_task_artifact(task_id, action, cx);
                    });
                });
            },
        )
    };
    let progress_application = application.clone();
    let progress_task = (task_ids.len() == 1).then(|| task_ids[0]);
    let delete_application = application.clone();
    let mut menu = context_menu_shell(menu);
    let mut has_visible_items = false;

    if plan.artifact {
        let task_id = artifact_task.expect("artifact menu plan requires one completed artifact");
        menu = menu
            .item(artifact_item(
                task_id,
                "download-menu-open-file",
                "打开文件",
                ShellOpenAction::Open,
                MaterialIcon::OpenInNew,
            ))
            .item(artifact_item(
                task_id,
                "download-menu-open-with",
                "打开方式…",
                ShellOpenAction::OpenWith,
                MaterialIcon::OpenInNew,
            ))
            .item(artifact_item(
                task_id,
                "download-menu-reveal-file",
                "打开所在目录",
                ShellOpenAction::SelectInExplorer,
                MaterialIcon::Folder,
            ));
        has_visible_items = true;
    }
    if plan.archive_artifact
        && let Some(task_id) = capabilities.single_archive_artifact
    {
        let archive_item = |selector: &'static str,
                            label: &'static str,
                            action: crate::downloads::archive_handoff::DownloadArchiveAction,
                            icon: MaterialIcon| {
            let application = application.clone();
            download_popup_item(theme, selector, label, icon, MenuTone::Normal).on_click(
                move |_event, _window, cx| {
                    let application = application.clone();
                    cx.defer(move |cx| {
                        let _ = application.update(cx, |application, cx| {
                            application.invoke_archive_action(task_id, action, cx);
                        });
                    });
                },
            )
        };
        if has_visible_items {
            menu = menu.separator();
        }
        menu = menu
            .item(archive_item(
                "download-menu-archive-open",
                "在压缩包中查看",
                crate::downloads::archive_handoff::DownloadArchiveAction::Open,
                MaterialIcon::FolderZip,
            ))
            .item(archive_item(
                "download-menu-archive-extract",
                "解压到同名文件夹",
                crate::downloads::archive_handoff::DownloadArchiveAction::ExtractToFolder,
                MaterialIcon::Folder,
            ))
            .item(archive_item(
                "download-menu-archive-test",
                "校验压缩包完整性",
                crate::downloads::archive_handoff::DownloadArchiveAction::TestIntegrity,
                MaterialIcon::Check,
            ));
        has_visible_items = true;
    }
    if plan.copy_url {
        let copy_application = application.clone();
        let copy_task_ids = task_ids.clone();
        let export_application = application.clone();
        let export_task_ids = task_ids.clone();
        menu = menu.item(
            download_popup_item(
                theme,
                "download-menu-copy-url",
                "复制下载链接",
                MaterialIcon::ContentCopy,
                MenuTone::Normal,
            )
            .on_click(move |_event, _window, cx| {
                let application = copy_application.clone();
                let task_ids = copy_task_ids.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.copy_task_urls(&task_ids, cx);
                    });
                });
            }),
        );
        menu = menu.item(
            download_popup_item(
                theme,
                "download-menu-export-urls",
                "导出链接到文件…",
                MaterialIcon::Download,
                MenuTone::Normal,
            )
            .on_click(move |_event, window, cx| {
                let application = export_application.clone();
                let task_ids = export_task_ids.clone();
                let source_window = Some(window.window_handle());
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.request_export_task_urls(task_ids, source_window, cx);
                    });
                });
            }),
        );
        has_visible_items = true;
    }
    if plan.task_window {
        let task_id = progress_task.expect("task-window menu plan requires one selected task");
        menu = menu.item(
            download_popup_item(
                theme,
                "download-menu-task-window",
                "任务窗口…",
                MaterialIcon::Info,
                MenuTone::Normal,
            )
            .on_click(move |_event, _window, cx| {
                let application = progress_application.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.request_task_window(task_id, cx);
                    });
                });
            }),
        );
        has_visible_items = true;
    }
    if plan.replace_url
        && let Some(task_id) = capabilities.single_replace_url
    {
        let replace_application = application.clone();
        menu = menu.item(
            download_popup_item(
                theme,
                "download-menu-replace-url",
                "刷新 / 更换链接…",
                MaterialIcon::OpenInNew,
                MenuTone::Normal,
            )
            .on_click(move |_event, _window, cx| {
                let application = replace_application.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.request_task_url_refresh(task_id, cx);
                    });
                });
            }),
        );
        has_visible_items = true;
    }
    if plan.rename_file
        && let Some(task_id) = capabilities.single_rename_file
    {
        let rename_application = application.clone();
        menu = menu.item(
            download_popup_item(
                theme,
                "download-menu-rename-file",
                "重命名文件…",
                MaterialIcon::Edit,
                MenuTone::Normal,
            )
            .disabled(batch_busy)
            .on_click(move |_event, window, cx| {
                DownloadApplication::open_rename_task_dialog(
                    rename_application.clone(),
                    task_id,
                    window,
                    cx,
                );
            }),
        );
        has_visible_items = true;
    }
    if plan.move_directory
        && let Some(task_id) = capabilities.single_move_directory
    {
        let move_application = application.clone();
        menu = menu.item(
            download_popup_item(
                theme,
                "download-menu-move-directory",
                "修改保存目录…",
                MaterialIcon::Folder,
                MenuTone::Normal,
            )
            .disabled(batch_busy)
            .on_click(move |_event, window, cx| {
                let application = move_application.clone();
                let window_handle = window.window_handle();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.request_move_task_directory(task_id, window_handle, cx);
                    });
                });
            }),
        );
        has_visible_items = true;
    }
    if plan.resume || plan.retry || plan.redownload || plan.pause || plan.cancel {
        if has_visible_items {
            menu = menu.separator();
        }
        if plan.resume {
            menu = menu.item(batch_item(
                "download-menu-resume",
                "开始 / 继续",
                DownloadBatchAction::Resume,
                MaterialIcon::Download,
                capabilities.resume_targets.clone(),
            ));
        }
        if plan.retry {
            menu = menu.item(batch_item(
                "download-menu-retry",
                "重试",
                DownloadBatchAction::Retry,
                MaterialIcon::Download,
                capabilities.retry_targets.clone(),
            ));
        }
        if plan.redownload {
            menu = menu.item(batch_item(
                "download-menu-redownload",
                "重新下载",
                DownloadBatchAction::Redownload,
                MaterialIcon::Download,
                capabilities.redownload_targets.clone(),
            ));
        }
        if plan.pause {
            menu = menu.item(batch_item(
                "download-menu-pause",
                "暂停",
                DownloadBatchAction::Pause,
                MaterialIcon::History,
                capabilities.pause_targets.clone(),
            ));
        }
        if plan.cancel {
            menu = menu.item(batch_item(
                "download-menu-cancel",
                "取消任务",
                DownloadBatchAction::Cancel,
                MaterialIcon::Cancel,
                capabilities.cancel_targets.clone(),
            ));
        }
        has_visible_items = true;
    }
    if plan.queue_top || plan.queue_up || plan.queue_down || plan.queue_bottom {
        if has_visible_items {
            menu = menu.separator();
        }
        if plan.queue_top {
            menu = menu.item(queue_item(
                "download-menu-prioritize",
                "优先下载",
                DownloadQueuePlacement::Top,
                MaterialIcon::ArrowUpward,
            ));
        }
        if plan.queue_up {
            menu = menu.item(queue_item(
                "download-menu-move-up",
                "上移",
                DownloadQueuePlacement::Up,
                MaterialIcon::ArrowUpward,
            ));
        }
        if plan.queue_down {
            menu = menu.item(queue_item(
                "download-menu-move-down",
                "下移",
                DownloadQueuePlacement::Down,
                MaterialIcon::History,
            ));
        }
        if plan.queue_bottom {
            menu = menu.item(queue_item(
                "download-menu-move-bottom",
                "移到底部",
                DownloadQueuePlacement::Bottom,
                MaterialIcon::History,
            ));
        }
        has_visible_items = true;
    }
    let extension_actions = crate::extensions::manual_actions::available_for(
        "downloads",
        Some(nxtools_extensions::InputSelection {
            kind: nxtools_extensions::InputKind::Download,
            count: task_ids.len(),
            bytes: 0,
        }),
        cx,
    );
    if !extension_actions.is_empty() {
        if has_visible_items {
            menu = menu.separator();
        }
        let extension_task_ids = task_ids.clone();
        let children = PopupMenu::build(window, cx, move |menu, _, _| {
            extension_actions
                .into_iter()
                .fold(context_menu_shell(menu), |menu, action| {
                    let ids = extension_task_ids.clone();
                    menu.item(PopupMenuItem::new(action.title.clone()).on_click(
                        move |_, window, cx| {
                            crate::extensions::manual_actions::invoke_selected(
                                "downloads",
                                action.clone(),
                                serde_json::json!({"task_ids": ids}),
                                None,
                                window,
                                cx,
                            );
                        },
                    ))
                })
        });
        menu = menu.item(
            PopupMenuItem::submenu("扩展动作", children)
                .icon(Icon::new(MaterialIcon::ManageSearch)),
        );
        has_visible_items = true;
    }
    if (plan.artifact || plan.remove) && has_visible_items {
        menu = menu.separator();
    }
    if plan.artifact {
        let task_id = artifact_task.expect("delete-file menu plan requires one completed artifact");
        menu = menu.item(
            download_popup_item(
                theme,
                "download-menu-delete-file",
                delete_file_label,
                MaterialIcon::Delete,
                MenuTone::Danger,
            )
            .disabled(batch_busy)
            .on_click(move |_event, _window, cx| {
                let application = delete_application.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.request_delete_confirmation(task_id, cx);
                    });
                });
            }),
        );
        has_visible_items = true;
    }
    if plan.remove && task_ids.len() > 1 && deletes_files {
        let application = application.clone();
        let targets = task_ids.clone();
        menu = menu.item(
            download_popup_item(
                theme,
                "download-menu-remove-with-artifact",
                "删除文件并移除…",
                MaterialIcon::Delete,
                MenuTone::Danger,
            )
            .disabled(batch_busy)
            .on_click(move |_, _, cx| {
                let application = application.clone();
                let targets = targets.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.batch_action(
                            targets,
                            DownloadBatchAction::RemoveWithArtifact,
                            cx,
                        );
                    });
                });
            }),
        );
        has_visible_items = true;
    }
    if plan.remove {
        let application = application.clone();
        menu = menu.item(
            download_popup_item(
                theme,
                "download-menu-remove",
                "从列表移除",
                MaterialIcon::Close,
                MenuTone::Danger,
            )
            .disabled(batch_busy)
            .on_click(move |_event, _window, cx| {
                let application = application.clone();
                let task_ids = task_ids.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.batch_action(task_ids, DownloadBatchAction::Remove, cx);
                    });
                });
            }),
        );
        has_visible_items = true;
    }
    debug_assert!(
        has_visible_items,
        "task context menu requires a visible action"
    );
    menu
}

pub(crate) fn selected_download_summary(count: usize, known_bytes: u128, unknown: usize) -> String {
    let size = u64::try_from(known_bytes)
        .map(format_download_bytes)
        .unwrap_or_else(|_| format!("{known_bytes} 字节"));
    if unknown == 0 {
        format!("已选择 {count} 项 · 总大小 {size}")
    } else {
        format!("已选择 {count} 项 · 已知 {size} · {unknown} 项大小未知")
    }
}

pub(crate) fn download_batch_toolbar(
    theme: Theme,
    application: gpui_kit::WeakEntity<DownloadApplication>,
    main_window: Entity<MainWindow>,
    task_ids: Vec<DownloadTaskId>,
    capabilities: DownloadContextCapabilities,
    cx: &App,
) -> AnyElement {
    let plan = download_context_menu_plan(&capabilities, task_ids.len());
    let batch_busy = application
        .read_with(cx, |application, _| application.batch_busy())
        .unwrap_or(true);
    let deletes_files = application
        .read_with(cx, |application, _| application.task_removal_deletes_file())
        .unwrap_or(false);
    let batch_action = |id: &'static str,
                        icon: Icon,
                        tooltip: &'static str,
                        action: DownloadBatchAction,
                        targets: Vec<DownloadTaskId>,
                        danger: bool| {
        let application = application.clone();
        let button = Button::new(id)
            .ghost()
            .debug_selector(move || id.to_string())
            .accessibility_label(tooltip)
            .tooltip(tooltip)
            .icon(icon.small())
            .small()
            .disabled(batch_busy)
            .loading(
                application
                    .read_with(cx, |application, _| application.batch_loading(action))
                    .unwrap_or(false),
            )
            .when(danger, |button| button.danger())
            .on_click(move |_, _, cx| {
                let application = application.clone();
                let targets = targets.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.batch_action(targets, action, cx);
                    });
                });
            });
        div()
            .debug_selector(move || id.into())
            .size(px(24.0))
            .child(button)
            .into_any_element()
    };
    let queue_action = |id: &'static str,
                        icon: gpui_kit::assets::IconName,
                        tooltip: &'static str,
                        placement: DownloadQueuePlacement| {
        let application = application.clone();
        let task_ids = task_ids.clone();
        let button = icon_action(id, icon, tooltip)
            .ghost()
            .disabled(batch_busy)
            .on_click(move |_, _, cx| {
                let application = application.clone();
                let task_ids = task_ids.clone();
                cx.defer(move |cx| {
                    let _ = application.update(cx, |application, cx| {
                        application.move_queue_tasks(task_ids, placement, cx);
                    });
                });
            });
        div()
            .debug_selector(move || id.into())
            .size(px(24.0))
            .child(button)
            .into_any_element()
    };
    let clear_selection = main_window;
    let has_queue_actions = plan.queue_top || plan.queue_up || plan.queue_down || plan.queue_bottom;

    let controls = ToolbarGroup::new("download-batch-command-group")
        .label("所选下载任务操作")
        .flex_none()
        .gap(px(0.0))
        .content(
            div()
                .debug_selector(|| "download-batch-summary".into())
                .mr(px(SPACING_4))
                .text_size(px(TEXT_LABEL))
                .line_height(px(LINE_HEIGHT_LABEL))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .child(selected_download_summary(
                    task_ids.len(),
                    capabilities.selected_known_bytes,
                    capabilities.selected_unknown_sizes,
                )),
        )
        .when(plan.resume, |toolbar| {
            toolbar.content(batch_action(
                "download-batch-resume",
                Icon::new(gpui_kit::assets::IconName::Play),
                "开始 / 继续可运行任务",
                DownloadBatchAction::Resume,
                capabilities.resume_targets.clone(),
                false,
            ))
        })
        .when(plan.retry, |toolbar| {
            toolbar.content(batch_action(
                "download-batch-retry",
                Icon::new(gpui_kit::assets::IconName::RefreshCw),
                "重试失败任务",
                DownloadBatchAction::Retry,
                capabilities.retry_targets.clone(),
                false,
            ))
        })
        .when(plan.redownload, |toolbar| {
            toolbar.content(batch_action(
                "download-batch-redownload",
                Icon::new(MaterialIcon::Download),
                "重新下载终态任务",
                DownloadBatchAction::Redownload,
                capabilities.redownload_targets.clone(),
                false,
            ))
        })
        .when(plan.pause, |toolbar| {
            toolbar.content(batch_action(
                "download-batch-pause",
                Icon::new(gpui_kit::assets::IconName::Pause),
                "暂停可暂停任务",
                DownloadBatchAction::Pause,
                capabilities.pause_targets.clone(),
                false,
            ))
        })
        .when(plan.cancel, |toolbar| {
            toolbar.content(batch_action(
                "download-batch-cancel",
                Icon::new(MaterialIcon::Cancel),
                "取消所选可取消任务",
                DownloadBatchAction::Cancel,
                capabilities.cancel_targets.clone(),
                false,
            ))
        })
        .when(has_queue_actions, |toolbar| {
            toolbar.content(
                div()
                    .mx(px(4.0))
                    .h(px(18.0))
                    .w(px(1.0))
                    .bg(theme.border_subtle),
            )
        })
        .when(plan.queue_top, |toolbar| {
            toolbar.content(queue_action(
                "download-batch-queue-top",
                gpui_kit::assets::IconName::ArrowUpToLine,
                "移到队列顶部",
                DownloadQueuePlacement::Top,
            ))
        })
        .when(plan.queue_up, |toolbar| {
            toolbar.content(queue_action(
                "download-batch-queue-up",
                gpui_kit::assets::IconName::ArrowUp,
                "队列上移",
                DownloadQueuePlacement::Up,
            ))
        })
        .when(plan.queue_down, |toolbar| {
            toolbar.content(queue_action(
                "download-batch-queue-down",
                gpui_kit::assets::IconName::ArrowDown,
                "队列下移",
                DownloadQueuePlacement::Down,
            ))
        })
        .when(plan.queue_bottom, |toolbar| {
            toolbar.content(queue_action(
                "download-batch-queue-bottom",
                gpui_kit::assets::IconName::ArrowDownToLine,
                "移到队列底部",
                DownloadQueuePlacement::Bottom,
            ))
        })
        .when(task_ids.len() > 1, |toolbar| {
            let copy_application = application.clone();
            let copy_targets = task_ids.clone();
            let button = Button::new("download-batch-copy-urls")
                .ghost()
                .debug_selector(|| "download-batch-copy-urls".into())
                .accessibility_label("复制选中链接")
                .tooltip("复制选中链接")
                .icon(Icon::new(MaterialIcon::ContentCopy).small())
                .small()
                .disabled(batch_busy)
                .on_click(move |_, _, cx| {
                    let application = copy_application.clone();
                    let targets = copy_targets.clone();
                    cx.defer(move |cx| {
                        let _ = application.update(cx, |application, cx| {
                            application.copy_selected_task_urls(&targets, cx);
                        });
                    });
                });
            toolbar.content(
                div()
                    .debug_selector(|| "download-batch-copy-urls".into())
                    .size(px(24.0))
                    .child(button)
                    .into_any_element(),
            )
        })
        .when(plan.remove && deletes_files, |toolbar| {
            toolbar.content(batch_action(
                "download-batch-remove-with-artifact",
                Icon::new(MaterialIcon::Delete),
                "删除文件并移除",
                DownloadBatchAction::RemoveWithArtifact,
                task_ids.clone(),
                true,
            ))
        })
        .when(plan.remove, |toolbar| {
            toolbar.content(batch_action(
                "download-batch-remove",
                Icon::new(MaterialIcon::Close),
                "从列表移除",
                DownloadBatchAction::Remove,
                task_ids.clone(),
                true,
            ))
        });
    let clear = {
        let button = icon_action("download-batch-clear", MaterialIcon::Close, "清除多选")
            .ghost()
            .disabled(batch_busy)
            .on_click(move |_, _, cx| {
                clear_selection.update(cx, |window, cx| {
                    window.selected_download_tasks.clear();
                    window.selected_download_task = None;
                    window.download_selection_anchor = None;
                    window.requested_download_detail = None;
                    window
                        .download_detail_scroll
                        .set_offset(point(px(0.0), px(0.0)));
                    cx.notify();
                });
            });
        div()
            .debug_selector(|| "download-batch-clear".into())
            .size(px(24.0))
            .child(button)
    };
    div()
        .debug_selector(|| "download-batch-toolbar".into())
        .h(px(DOWNLOAD_BATCH_TOOLBAR_HEIGHT))
        .relative()
        .flex()
        .items_center()
        .px(px(12.0))
        .flex_none()
        .border_b_1()
        .border_color(theme.border_subtle)
        .bg(theme.surface)
        .child(
            Toolbar::new("download-batch-kit-toolbar")
                .w_full()
                .p_0()
                .gap_0()
                .content(
                    div()
                        .w_full()
                        .min_w_0()
                        .px(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .debug_selector(|| "download-batch-centered-group".into())
                                .min_w_0()
                                .max_w_full()
                                .flex()
                                .items_center()
                                .child(controls),
                        ),
                ),
        )
        .child(div().absolute().right(px(12.0)).top(px(6.0)).child(clear))
        .into_any_element()
}

pub(crate) fn download_task_detail(theme: Theme, view: DownloadDetailView<'_>) -> AnyElement {
    let DownloadDetailView {
        task,
        detail,
        detail_error,
        progress,
        active_tab,
        height,
        drag_start_y,
        scroll,
        main_window,
        file_hash,
    } = view;
    let task_id = task.task.id();
    let tab_main_window = main_window.clone();
    let tab_scroll = scroll.clone();
    let drag_owner = main_window.downgrade();
    let reset_owner = main_window.downgrade();
    let payload = ResizeDownloadDetail {
        start_y: drag_start_y.clone(),
        start_height: height,
    };
    let resize_divider = resize_handle("download-detail-resize-handle", Axis::Vertical)
        .debug_selector(|| "download-detail-resize-handle".into())
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, _| {
            drag_start_y.set(event.position.y);
        })
        .on_drag(payload, move |drag, _: &Point<Pixels>, window, cx| {
            let drag = drag.clone();
            let owner = drag_owner.clone();
            window.defer(cx, move |_, cx| {
                let _ = owner.update(cx, |this, _| {
                    this.finish_download_detail_resize();
                    let correlation_id = uuid::Uuid::new_v4();
                    this.download_detail_resize_gesture =
                        Some((correlation_id, std::time::Instant::now()));
                    info!(
                        event = "download.detail_resize.started",
                        correlation_id = %correlation_id,
                        height = this.download_detail_height,
                        "download detail resize started"
                    );
                });
            });
            cx.new(|_| drag)
        })
        .on_double_click(move |_, window, cx| {
            let owner = reset_owner.clone();
            window.defer(cx, move |_, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.finish_download_detail_resize();
                    let correlation_id = uuid::Uuid::new_v4();
                    this.download_detail_height = DOWNLOAD_DETAIL_HEIGHT;
                    info!(
                        event = "download.detail_resize.reset",
                        correlation_id = %correlation_id,
                        height = this.download_detail_height,
                        "download detail height reset"
                    );
                    cx.notify();
                });
            });
        });
    let tabs = div().debug_selector(|| "download-detail-tabs".into()).h(px(DOWNLOAD_DETAIL_TAB_HEIGHT)).flex_none()
        .child(TabBar::new("download-detail-tab-bar").underline().small()
            .selected_index(active_tab as usize)
            .children(DownloadDetailTab::ALL.into_iter().map(|tab| Tab::new().label(tab.label())
                .debug_selector(move || format!("download-detail-tab-{}", tab.diagnostic_name()))))
            .on_click(move |index, _, cx| {
                let tab = DownloadDetailTab::ALL[*index];
                tab_main_window.update(cx, |window, cx| {
                    if window.download_detail_tab != tab {
                        window.download_detail_tab = tab;
                        tab_scroll.set_offset(point(px(0.0), px(0.0)));
                        info!(event = "download.detail.tab_changed", task_id = %task_id.as_uuid(), tab = tab.diagnostic_name(), "download detail tab changed");
                        cx.notify();
                    }
                });
            }));
    let close_owner = main_window.downgrade();
    let tabs = div()
        .flex()
        .items_center()
        .child(div().flex_1().min_w_0().child(tabs))
        .child(
            icon_action("download-detail-close", MaterialIcon::Close, "关闭详情")
                .small()
                .on_click(move |_, _, cx| {
                    let owner = close_owner.clone();
                    cx.defer(move |cx| {
                        let _ = owner.update(cx, |view, cx| {
                            view.retire_download_detail_scope(cx);
                            cx.notify();
                        });
                    });
                }),
        );
    let content = match active_tab {
        DownloadDetailTab::Overview => download_overview_detail(theme, task, detail, progress),
        DownloadDetailTab::Segments => download_segment_detail(theme, detail, detail_error),
        DownloadDetailTab::Headers => download_header_detail(theme, task, detail),
        DownloadDetailTab::Verification => download_verification_detail(
            theme,
            task,
            detail,
            detail_error,
            file_hash,
            main_window.clone(),
        ),
        DownloadDetailTab::Timeline => download_timeline_detail(theme, detail, detail_error),
    };

    div()
        .debug_selector(|| "download-task-detail".into())
        .h(px(height))
        .flex_none()
        .bg(theme.surface)
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .h(px(1.0))
                .flex_none()
                .relative()
                .bg(theme.border_subtle)
                .child(resize_divider),
        )
        .child(tabs)
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("download-detail-scroll")
                        .debug_selector(|| "download-detail-scroll".into())
                        .size_full()
                        .track_scroll(&scroll)
                        .overflow_y_scroll()
                        .px(px(12.0))
                        .py(px(8.0))
                        .child(content),
                )
                .child(Scrollbar::vertical(&scroll).id("download-detail-scrollbar")),
        )
        .into_any_element()
}

pub(crate) fn download_overview_detail(
    theme: Theme,
    task: &DownloadEngineTask,
    detail: Option<&DownloadTaskDetail>,
    progress: Option<&DownloadProgress>,
) -> AnyElement {
    let full_task = detail.map_or(task, |detail| &detail.task);
    let request = full_task.task.request();
    let total = progress
        .and_then(|progress| progress.total_bytes)
        .or(task.total_bytes)
        .or(full_task.total_bytes);
    let downloaded = progress.map_or(task.downloaded_bytes, |progress| progress.downloaded_bytes);
    let bytes_per_second = progress.map_or(0, |progress| progress.bytes_per_second);
    let active_connections = progress.map_or(0, |progress| progress.active_connections);
    let remaining = total
        .filter(|total| bytes_per_second > 0 && *total > downloaded)
        .map(|total| format_duration((total - downloaded) / bytes_per_second))
        .unwrap_or_else(|| "—".into());
    let final_path = full_task
        .final_path
        .as_ref()
        .map_or_else(|| "尚未解析".into(), |path| path.display().to_string());
    let (status_label, status_color) = if task.task.status() == DownloadStatus::Waiting
        && let Some(shortfall_bytes) = task.waiting_for_space_bytes
    {
        (
            format!(
                "等待空间（还差 {}）",
                format_download_bytes(shortfall_bytes)
            ),
            theme.warning,
        )
    } else {
        let (label, color) = download_status_presentation(theme, task.task.status());
        (label.to_owned(), color)
    };

    let primary = div()
        .debug_selector(|| "download-detail-overview-primary".into())
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .child(download_detail_field(
            theme,
            "download-detail-field-status",
            "状态",
            status_label,
            status_color,
        ))
        .child(download_detail_field(
            theme,
            "download-detail-field-downloaded",
            "已下载",
            format_download_bytes(downloaded),
            theme.text,
        ))
        .child(download_detail_field(
            theme,
            "download-detail-field-remaining",
            "剩余",
            remaining,
            theme.text,
        ))
        .child(download_detail_field(
            theme,
            "download-detail-field-resume",
            "断点",
            full_task.probe.as_ref().map_or_else(
                || "未知".into(),
                |probe| {
                    if probe.supports_ranges {
                        "支持".into()
                    } else {
                        "不支持".into()
                    }
                },
            ),
            theme.text_secondary,
        ))
        .child(download_detail_field(
            theme,
            "download-detail-field-category",
            "分类",
            request
                .category_name
                .clone()
                .unwrap_or_else(|| "未分类".into()),
            theme.text_secondary,
        ));
    let secondary = div()
        .debug_selector(|| "download-detail-overview-secondary".into())
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .child(download_detail_field(
            theme,
            "download-detail-field-size",
            "大小",
            total.map_or_else(|| "未知".into(), format_download_bytes),
            theme.text,
        ))
        .child(download_detail_field(
            theme,
            "download-detail-field-speed",
            "速度",
            if bytes_per_second == 0 {
                "—".into()
            } else {
                format!("{}/s", format_download_bytes(bytes_per_second))
            },
            theme.text,
        ))
        .child(download_detail_field(
            theme,
            "download-detail-field-connections",
            "连接",
            active_connections.to_string(),
            theme.text,
        ))
        .child(download_detail_field(
            theme,
            "download-detail-field-origin",
            "来源",
            download_origin_label(task.task.origin()).into(),
            theme.text_secondary,
        ))
        .child(download_detail_field(
            theme,
            "download-detail-field-schedule",
            "计划",
            request
                .scheduled_at_unix_ms
                .map_or_else(|| "立即".into(), format_download_timestamp),
            theme.text_secondary,
        ));

    div()
        .flex()
        .flex_col()
        .gap(px(SPACING_4))
        .child(div().flex().gap(px(24.0)).child(primary).child(secondary))
        .when_some(task.error.as_ref(), |content, error| {
            content.child(download_detail_line_with_color(
                theme,
                "错误",
                error.message.clone(),
                theme.danger,
            ))
        })
        .child(download_detail_line(
            theme,
            "URL",
            request.source_url.clone(),
        ))
        .child(download_detail_line(theme, "文件", final_path))
        .into_any_element()
}

pub(crate) fn download_segment_detail(
    theme: Theme,
    detail: Option<&DownloadTaskDetail>,
    detail_error: Option<&str>,
) -> AnyElement {
    let Some(detail) = detail else {
        return detail_error.map_or_else(
            || {
                progress_state(
                    theme,
                    "download-detail-segments-progress",
                    "正在加载分段详情",
                    "正在读取持久化分段与连接状态。",
                )
                .into_any_element()
            },
            |error| {
                inline_error_state(
                    theme,
                    "download-detail-segments-error",
                    "分段详情加载失败",
                    error.to_owned(),
                )
                .into_any_element()
            },
        );
    };
    if detail.segments.is_empty() {
        return empty_state(
            theme,
            "download-detail-segments-empty",
            MaterialIcon::Info,
            "尚未生成分段计划",
            "单连接任务或尚未开始的任务不会显示分段。",
        )
        .into_any_element();
    }
    let total_bytes = detail
        .segments
        .iter()
        .map(DownloadSegment::len)
        .sum::<u64>();
    let downloaded_bytes = detail
        .segments
        .iter()
        .map(DownloadSegment::downloaded_bytes)
        .sum::<u64>();
    let mut dots = div()
        .debug_selector(|| "download-detail-segment-dots".into())
        .w_full()
        .flex()
        .flex_wrap()
        .gap(px(SPACING_4));
    for segment in &detail.segments {
        let ratio =
            (segment.downloaded_bytes() as f32 / segment.len().max(1) as f32).clamp(0.0, 1.0);
        let mut dot = div()
            .size(px(9.0))
            .rounded_full()
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_subtle)
            .overflow_hidden();
        if ratio > 0.0 {
            dot = dot.child(
                div()
                    .h_full()
                    .w(gpui_kit::relative(ratio))
                    .bg(download_segment_color(theme, segment.state)),
            );
        }
        dots = dots.child(dot);
    }
    let mut rows = div().flex().flex_col();
    for segment in &detail.segments {
        let percent = segment.downloaded_bytes().saturating_mul(100) / segment.len();
        rows = rows.child(
            div()
                .h(px(BADGE_HEIGHT))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex()
                .items_center()
                .text_size(px(TEXT_LABEL))
                .line_height(px(LINE_HEIGHT_LABEL))
                .child(
                    div()
                        .w(px(38.0))
                        .text_color(theme.text_muted)
                        .child(format!("#{}", segment.index() + 1)),
                )
                .child(
                    div()
                        .w(px(172.0))
                        .text_color(theme.text_secondary)
                        .child(format!(
                            "{}–{}",
                            format_download_bytes(segment.start_byte()),
                            format_download_bytes(segment.end_byte().saturating_add(1))
                        )),
                )
                .child(div().w(px(180.0)).text_color(theme.text).child(format!(
                    "{} / {}",
                    format_download_bytes(segment.downloaded_bytes()),
                    format_download_bytes(segment.len())
                )))
                .child(
                    div()
                        .w(px(72.0))
                        .text_color(download_segment_color(theme, segment.state))
                        .child(download_segment_state_label(segment.state)),
                )
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .child(format!("{percent}%")),
                ),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(SPACING_8))
        .child(
            div()
                .text_size(px(TEXT_LABEL))
                .line_height(px(LINE_HEIGHT_LABEL))
                .text_color(theme.text_muted)
                .child(format!(
                    "{} 个分段 · {} / {}",
                    detail.segments.len(),
                    format_download_bytes(downloaded_bytes),
                    format_download_bytes(total_bytes)
                )),
        )
        .child(dots)
        .child(rows)
        .into_any_element()
}

pub(crate) fn download_header_detail(
    theme: Theme,
    task: &DownloadEngineTask,
    detail: Option<&DownloadTaskDetail>,
) -> AnyElement {
    let full_task = detail.map_or(task, |detail| &detail.task);
    let request = full_task.task.request();
    let mut request_rows = Vec::new();
    for header in &request.headers {
        request_rows.push((
            header.name.clone(),
            masked_request_header_value(&header.name, &header.value),
        ));
    }
    if request.cookie.is_some() {
        request_rows.push(("Cookie".into(), "已设置（内容已隐藏）".into()));
    }
    if let Some(referrer) = &request.referrer {
        request_rows.push(("Referer".into(), referrer.clone()));
    }
    if request_rows.is_empty() {
        request_rows.push(("请求 Header".into(), "未设置自定义 Header".into()));
    }
    let mut response_rows = Vec::new();
    if let Some(probe) = &full_task.probe {
        response_rows.push(("Final URL".into(), probe.final_url.clone()));
        response_rows.push((
            "Content-Type".into(),
            probe.content_type.clone().unwrap_or_else(|| "未知".into()),
        ));
        response_rows.push((
            "Content-Length".into(),
            probe
                .total_bytes
                .map_or_else(|| "未知".into(), format_download_bytes),
        ));
        response_rows.push((
            "Accept-Ranges".into(),
            if probe.supports_ranges {
                "bytes"
            } else {
                "否"
            }
            .into(),
        ));
        if let Some(etag) = &probe.validator.etag {
            response_rows.push(("ETag".into(), etag.clone()));
        }
        if let Some(last_modified) = &probe.validator.last_modified {
            response_rows.push(("Last-Modified".into(), last_modified.clone()));
        }
    } else {
        response_rows.push(("响应 Header".into(), "尚未探测".into()));
    }
    div()
        .flex()
        .gap(px(24.0))
        .child(download_detail_section(theme, "请求", request_rows))
        .child(download_detail_section(theme, "响应", response_rows))
        .into_any_element()
}

pub(crate) fn download_verification_detail(
    theme: Theme,
    task: &DownloadEngineTask,
    detail: Option<&DownloadTaskDetail>,
    detail_error: Option<&str>,
    file_hash: Option<DownloadVerificationHashView>,
    main_window: Entity<MainWindow>,
) -> AnyElement {
    let full_task = detail.map_or(task, |detail| &detail.task);
    let validator = full_task.probe.as_ref().map(|probe| &probe.validator);
    let identity = validator.map_or_else(
        || "尚未探测资源身份".into(),
        |validator| match (&validator.etag, &validator.last_modified) {
            (Some(_), Some(_)) => "ETag + Last-Modified".into(),
            (Some(_), None) => "ETag".into(),
            (None, Some(_)) => "Last-Modified".into(),
            (None, None) => "服务器未提供资源身份标识".into(),
        },
    );
    let segment_state = detail.map_or_else(
        || detail_error.unwrap_or("正在加载").to_owned(),
        |detail| {
            if detail.segments.is_empty() {
                "单连接或尚未生成计划".into()
            } else if detail
                .segments
                .iter()
                .all(|segment| segment.downloaded_bytes() == segment.len())
            {
                "所有分段长度一致".into()
            } else {
                "分段边界已锁定，传输尚未完成".into()
            }
        },
    );
    let (integrity, color) = match task.task.status() {
        DownloadStatus::Completed => ("传输完整性已通过", theme.success),
        DownloadStatus::Verifying => ("正在校验落盘结果", theme.accent),
        DownloadStatus::Failed => ("任务失败，请查看错误与日志", theme.danger),
        _ => ("等待传输完成", theme.text_secondary),
    };
    let hash_section = file_hash.map(|hash_view| {
        download_verification_file_hash_section(
            theme,
            task,
            full_task.final_path.as_ref(),
            hash_view,
            main_window,
        )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(PROGRESS_TRACK_HEIGHT))
        .child(download_detail_line_with_color(
            theme,
            "状态",
            integrity.into(),
            color,
        ))
        .child(download_detail_line(theme, "资源", identity))
        .child(download_detail_line(theme, "分段", segment_state))
        .child(download_detail_line(
            theme,
            "范围",
            full_task.probe.as_ref().map_or_else(
                || "未知".into(),
                |probe| {
                    if probe.supports_ranges {
                        "Content-Range 严格校验".into()
                    } else {
                        "单连接长度校验".into()
                    }
                },
            ),
        ))
        .when_some(hash_section, |content, section| content.child(section))
        .into_any_element()
}

fn download_verification_file_hash_section(
    theme: Theme,
    task: &DownloadEngineTask,
    detail_final_path: Option<&PathBuf>,
    hash_view: DownloadVerificationHashView,
    main_window: Entity<MainWindow>,
) -> AnyElement {
    use crate::downloads::file_hash::{
        ChecksumAlgorithm, ChecksumComparison, compare_expected_checksum,
    };

    let task_id = task.task.id();
    let final_path = (task.task.status() == DownloadStatus::Completed && task.has_final_artifact)
        .then(|| task.final_path.as_ref().or(detail_final_path).cloned())
        .flatten();

    let Some(final_path) = final_path else {
        let hint = if task.task.status() == DownloadStatus::Completed {
            "本地文件不存在或已被移除，无法计算 MD5 / SHA-256"
        } else {
            "任务完成后可在此计算本地文件的 MD5 / SHA-256 并比对预期校验值"
        };
        return div()
            .debug_selector(|| "download-verification-hash-unavailable".into())
            .mt(px(SPACING_4))
            .pt(px(SPACING_8))
            .border_t_1()
            .border_color(theme.border_subtle)
            .child(download_detail_line(theme, "哈希", hint.into()))
            .into_any_element();
    };

    let computed_digest = match &hash_view.phase {
        DownloadFileHashPhase::Ready(digest) => Some(digest),
        _ => None,
    };
    let comparison = compare_expected_checksum(&hash_view.expected_value, computed_digest);

    let compute_owner = main_window.downgrade();
    let compute_path = final_path.clone();
    let cancel_owner = main_window.downgrade();
    let action_controls = match &hash_view.phase {
        DownloadFileHashPhase::Computing => div()
            .flex()
            .items_center()
            .gap(px(SPACING_8))
            .child(
                div()
                    .debug_selector(|| "download-hash-computing-tag".into())
                    .child(Tag::info().small().child("正在流式计算 MD5 / SHA-256…")),
            )
            .child(
                Button::new("download-hash-cancel")
                    .debug_selector(|| "download-hash-cancel".into())
                    .label("取消")
                    .outline()
                    .xsmall()
                    .on_click(move |_, _, cx| {
                        let owner = cancel_owner.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |view, cx| {
                                view.cancel_download_file_hash();
                                cx.notify();
                            });
                        });
                    }),
            ),
        phase => {
            let label = match phase {
                DownloadFileHashPhase::Idle => "计算 MD5 / SHA-256",
                DownloadFileHashPhase::Ready(_) | DownloadFileHashPhase::Failed(_) => "重新计算",
                DownloadFileHashPhase::Computing => "计算中",
            };
            div().flex().items_center().gap(px(SPACING_8)).child(
                Button::new("download-hash-compute")
                    .debug_selector(|| "download-hash-compute".into())
                    .label(label)
                    .outline()
                    .xsmall()
                    .on_click(move |_, _, cx| {
                        let owner = compute_owner.clone();
                        let path = compute_path.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |view, cx| {
                                view.start_download_file_hash(task_id, path, cx);
                            });
                        });
                    }),
            )
        }
    };

    let comparison_badge = match comparison {
        ChecksumComparison::Empty => None,
        ChecksumComparison::Invalid(reason) => Some(
            div()
                .debug_selector(|| "download-hash-compare-invalid".into())
                .child(Tag::warning().small().child(reason))
                .into_any_element(),
        ),
        ChecksumComparison::Pending(algorithm) => Some(
            div()
                .debug_selector(|| "download-hash-compare-pending".into())
                .child(
                    Tag::info()
                        .small()
                        .child(format!("已识别 {}，点击计算后比对", algorithm.label())),
                )
                .into_any_element(),
        ),
        ChecksumComparison::Matched(algorithm) => Some(
            div()
                .debug_selector(|| "download-hash-compare-matched".into())
                .child(
                    Tag::success()
                        .small()
                        .child(format!("{} 一致（通过）", algorithm.label())),
                )
                .into_any_element(),
        ),
        ChecksumComparison::Mismatched(algorithm) => Some(
            div()
                .debug_selector(|| "download-hash-compare-mismatched".into())
                .child(
                    Tag::danger()
                        .small()
                        .child(format!("{} 不一致（校验失败）", algorithm.label())),
                )
                .into_any_element(),
        ),
    };

    let mut section = div()
        .debug_selector(|| "download-verification-hash-section".into())
        .mt(px(SPACING_4))
        .pt(px(SPACING_8))
        .border_t_1()
        .border_color(theme.border_subtle)
        .flex()
        .flex_col()
        .gap(px(SPACING_8))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACING_8))
                .child(
                    div()
                        .text_size(px(TEXT_LABEL))
                        .line_height(px(LINE_HEIGHT_LABEL))
                        .text_color(theme.text)
                        .child("本地文件哈希校验"),
                )
                .child(action_controls),
        );

    match &hash_view.phase {
        DownloadFileHashPhase::Ready(digest) => {
            for (algorithm, id, selector, value) in [
                (
                    ChecksumAlgorithm::Sha256,
                    "download-hash-copy-sha256",
                    "download-hash-value-sha256",
                    digest.sha256.clone(),
                ),
                (
                    ChecksumAlgorithm::Md5,
                    "download-hash-copy-md5",
                    "download-hash-value-md5",
                    digest.md5.clone(),
                ),
            ] {
                let copy_owner = main_window.downgrade();
                let copied = hash_view.copied_algorithm == Some(algorithm);
                section = section.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACING_8))
                        .child(
                            div()
                                .w(px(DOWNLOAD_DETAIL_LABEL_WIDTH))
                                .flex_none()
                                .text_size(px(TEXT_LABEL))
                                .line_height(px(LINE_HEIGHT_LABEL))
                                .text_color(theme.text_muted)
                                .child(algorithm.label()),
                        )
                        .child(
                            div()
                                .debug_selector(move || selector.into())
                                .flex_1()
                                .min_w_0()
                                .font_family(UI_MONO_FONT_FAMILY)
                                .text_size(px(TEXT_META))
                                .line_height(px(LINE_HEIGHT_LABEL))
                                .text_color(theme.text)
                                .child(value),
                        )
                        .child(
                            Button::new(id)
                                .debug_selector(move || id.into())
                                .label(if copied { "已复制" } else { "复制" })
                                .outline()
                                .xsmall()
                                .on_click(move |_, _, cx| {
                                    let owner = copy_owner.clone();
                                    cx.defer(move |cx| {
                                        let _ = owner.update(cx, |view, cx| {
                                            view.copy_download_file_hash(task_id, algorithm, cx);
                                        });
                                    });
                                }),
                        ),
                );
            }
        }
        DownloadFileHashPhase::Failed(message) => {
            section = section.child(div().debug_selector(|| "download-hash-error".into()).child(
                download_detail_line_with_color(theme, "失败", message.clone(), theme.danger),
            ));
        }
        DownloadFileHashPhase::Idle | DownloadFileHashPhase::Computing => {}
    }

    let expected_input = hash_view.expected_input;
    let clear_expected_input = expected_input.clone();
    let expected_group = InputGroup::new("download-expected-hash-group")
        .input(
            Input::new(&expected_input)
                .small()
                .aria_label("预期文件校验值"),
        )
        .when(!hash_view.expected_value.is_empty(), |group| {
            group.addon(
                InputGroupAddon::new("download-expected-hash-clear-addon")
                    .align(InputGroupAddonAlignment::InlineEnd)
                    .child(
                        InputGroupButton::new("download-expected-hash-clear")
                            .icon(Icon::new(MaterialIcon::Close))
                            .accessibility_label("清除预期校验值")
                            .tooltip("清除预期校验值")
                            .on_click(move |_, window, cx| {
                                clear_expected_input
                                    .update(cx, |input, cx| input.replace_all("", window, cx));
                            }),
                    ),
            )
        });

    section
        .child(
            div()
                .debug_selector(|| "download-hash-expected-row".into())
                .flex()
                .items_center()
                .gap(px(SPACING_8))
                .child(
                    div()
                        .w(px(DOWNLOAD_DETAIL_LABEL_WIDTH))
                        .flex_none()
                        .text_size(px(TEXT_LABEL))
                        .line_height(px(LINE_HEIGHT_LABEL))
                        .text_color(theme.text_muted)
                        .child("预期值"),
                )
                .child(div().flex_1().min_w_0().child(expected_group))
                .when_some(comparison_badge, |row, badge| row.child(badge)),
        )
        .into_any_element()
}

pub(crate) fn download_timeline_detail(
    theme: Theme,
    detail: Option<&DownloadTaskDetail>,
    detail_error: Option<&str>,
) -> AnyElement {
    let Some(detail) = detail else {
        return detail_error.map_or_else(
            || {
                progress_state(
                    theme,
                    "download-detail-log-progress",
                    "正在加载任务日志",
                    "正在读取该任务的有界事件时间线。",
                )
                .into_any_element()
            },
            |error| {
                inline_error_state(
                    theme,
                    "download-detail-log-error",
                    "任务日志加载失败",
                    error.to_owned(),
                )
                .into_any_element()
            },
        );
    };
    if detail.timeline.is_empty() {
        return empty_state(
            theme,
            "download-detail-log-empty",
            MaterialIcon::History,
            "暂无任务日志",
            "任务产生状态变化后会在这里显示有界事件。",
        )
        .into_any_element();
    }
    let mut rows = div().flex().flex_col();
    for (index, entry) in detail.timeline.iter().enumerate() {
        rows = rows.child(
            div()
                .debug_selector(move || format!("download-detail-marker-{index}"))
                .w_full()
                .flex_none()
                .child(
                    Marker::new()
                        .alignment(MarkerAlignment::Start)
                        .with_variant(MarkerVariant::Border)
                        .items_start()
                        .py_1()
                        .content(
                            MarkerContent::new()
                                .w(px(64.0))
                                .flex_none()
                                .text_color(theme.text_muted)
                                .child(
                                    div()
                                        .debug_selector(move || {
                                            format!("download-detail-marker-time-{index}")
                                        })
                                        .child(format_download_log_time(entry.occurred_at_unix_ms)),
                                ),
                        )
                        .content(
                            MarkerContent::new()
                                .flex_1()
                                .text_color(theme.text_secondary)
                                .child(
                                    div()
                                        .debug_selector(move || {
                                            format!("download-detail-marker-message-{index}")
                                        })
                                        .whitespace_normal()
                                        .child(download_timeline_label(entry)),
                                ),
                        ),
                ),
        );
    }
    rows.into_any_element()
}

pub(crate) fn download_detail_section(
    theme: Theme,
    title: &'static str,
    rows: Vec<(String, String)>,
) -> AnyElement {
    let section = div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(SPACING_4))
        .child(
            div()
                .pb(px(SPACING_4))
                .text_size(px(TEXT_LABEL))
                .line_height(px(LINE_HEIGHT_LABEL))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child(title),
        );
    section
        .child(
            DescriptionList::horizontal()
                .columns(1)
                .small()
                .bordered(false)
                .label_width(px(100.0))
                .children(
                    rows.into_iter()
                        .map(|(label, value)| download_detail_line_owned(theme, label, value)),
                ),
        )
        .into_any_element()
}

pub(crate) fn download_detail_field(
    _theme: Theme,
    selector: &'static str,
    label: &'static str,
    value: String,
    value_color: gpui_kit::Rgba,
) -> AnyElement {
    let label_selector = format!("{selector}-label");
    let value_selector = format!("{selector}-value");
    div()
        .debug_selector(move || selector.into())
        .min_w_0()
        .child(
            DescriptionList::horizontal()
                .columns(1)
                .small()
                .bordered(false)
                .label_width(px(DOWNLOAD_DETAIL_LABEL_WIDTH + 8.0))
                .item(
                    div()
                        .debug_selector(move || label_selector.clone())
                        .child(label)
                        .into_any_element(),
                    div()
                        .debug_selector(move || value_selector.clone())
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_sm()
                        .text_color(value_color)
                        .child(value)
                        .into_any_element(),
                    1,
                ),
        )
        .into_any_element()
}

pub(crate) fn download_detail_line(theme: Theme, label: &'static str, value: String) -> AnyElement {
    download_detail_line_with_color(theme, label, value, theme.text)
}

pub(crate) fn download_detail_line_owned(
    theme: Theme,
    label: String,
    value: String,
) -> DescriptionItem {
    DescriptionItem::new(
        div()
            .debug_selector(|| "download-detail-owned-label".into())
            .w_full()
            .whitespace_normal()
            .text_sm()
            .text_color(theme.text_muted)
            .child(label)
            .into_any_element(),
    )
    .value(
        div()
            .debug_selector(|| "download-detail-owned-value".into())
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .text_sm()
            .text_color(theme.text)
            .child(value)
            .into_any_element(),
    )
}

pub(crate) fn download_detail_line_with_color(
    theme: Theme,
    label: &'static str,
    value: String,
    value_color: gpui_kit::Rgba,
) -> AnyElement {
    div()
        .when(label == "错误", |line| {
            line.debug_selector(|| "download-task-detail-error".into())
        })
        .min_w_0()
        .child(
            DescriptionList::horizontal()
                .columns(1)
                .small()
                .bordered(false)
                .label_width(px(DOWNLOAD_DETAIL_LABEL_WIDTH + 8.0))
                .item(
                    div()
                        .text_color(theme.text_muted)
                        .child(label)
                        .into_any_element(),
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_sm()
                        .text_color(value_color)
                        .child(value)
                        .into_any_element(),
                    1,
                ),
        )
        .into_any_element()
}

pub(crate) fn masked_request_header_value(name: &str, value: &str) -> String {
    let name = name.trim().to_ascii_lowercase();
    let normalized = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>();
    if matches!(
        name.as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "x-api-key" | "api-key"
    ) || name.contains("auth")
        || name.contains("token")
        || name.contains("secret")
        || name.ends_with("-key")
        || normalized.contains("apikey")
    {
        "已设置（内容已隐藏）".into()
    } else {
        value.to_owned()
    }
}

pub(crate) fn download_origin_label(origin: RequestOrigin) -> &'static str {
    match origin {
        RequestOrigin::Ui => "界面",
        RequestOrigin::Cli => "CLI",
        RequestOrigin::Browser => "浏览器",
        RequestOrigin::Internal => "内部",
    }
}

pub(crate) fn download_segment_state_label(state: DownloadSegmentState) -> &'static str {
    match state {
        DownloadSegmentState::Waiting => "等待",
        DownloadSegmentState::Active => "下载中",
        DownloadSegmentState::Completed => "完成",
    }
}

pub(crate) fn download_segment_color(theme: Theme, state: DownloadSegmentState) -> gpui_kit::Rgba {
    match state {
        DownloadSegmentState::Waiting => theme.text_muted,
        DownloadSegmentState::Active => theme.accent,
        DownloadSegmentState::Completed => theme.success,
    }
}

pub(crate) fn download_timeline_label(entry: &DownloadTaskTimelineEntry) -> String {
    match entry.event {
        DownloadTaskTimelineEvent::TaskCreated => "任务已创建".into(),
        DownloadTaskTimelineEvent::StatusChanged { status } => {
            format!("状态变更为 {}", download_status_log_label(status))
        }
        DownloadTaskTimelineEvent::TransferPlanChanged { segment_count } => {
            format!("传输计划更新 · {segment_count} 个分段")
        }
    }
}

pub(crate) fn download_status_log_label(status: DownloadStatus) -> &'static str {
    match status {
        DownloadStatus::Created => "已创建",
        DownloadStatus::Probing => "探测中",
        DownloadStatus::Waiting => "等待",
        DownloadStatus::Downloading => "下载中",
        DownloadStatus::Paused => "已暂停",
        DownloadStatus::Finalizing => "正在完成",
        DownloadStatus::Verifying => "正在校验",
        DownloadStatus::Completed => "已完成",
        DownloadStatus::Failed => "失败",
        DownloadStatus::Cancelled => "已取消",
    }
}

pub(crate) fn format_download_timestamp(timestamp: i64) -> String {
    DateTime::from_timestamp_millis(timestamp).map_or_else(
        || "无效时间".into(),
        |timestamp| {
            timestamp
                .with_timezone(&Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        },
    )
}

pub(crate) fn format_download_created_compact(timestamp: i64) -> String {
    DateTime::from_timestamp_millis(timestamp).map_or_else(
        || "--".into(),
        |timestamp| {
            let timestamp = timestamp.with_timezone(&Local);
            if timestamp.date_naive() == Local::now().date_naive() {
                timestamp.format("%H:%M").to_string()
            } else {
                timestamp.format("%m-%d").to_string()
            }
        },
    )
}

pub(crate) fn format_download_log_time(timestamp: i64) -> String {
    DateTime::from_timestamp_millis(timestamp).map_or_else(
        || "--:--:--".into(),
        |timestamp| {
            timestamp
                .with_timezone(&Local)
                .format("%H:%M:%S")
                .to_string()
        },
    )
}

pub(crate) fn format_duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let seconds = seconds % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

pub(crate) fn download_status_presentation(
    theme: Theme,
    status: DownloadStatus,
) -> (&'static str, gpui_kit::Rgba) {
    match status {
        DownloadStatus::Created => ("已创建", theme.text_muted),
        DownloadStatus::Probing => ("解析中", theme.accent),
        DownloadStatus::Waiting => ("等待", theme.text_secondary),
        DownloadStatus::Downloading => ("下载中", theme.accent),
        DownloadStatus::Paused => ("已暂停", theme.text_secondary),
        DownloadStatus::Finalizing => ("正在完成", theme.accent),
        DownloadStatus::Verifying => ("正在校验", theme.accent),
        DownloadStatus::Completed => ("已完成", theme.success),
        DownloadStatus::Failed => ("失败", theme.danger),
        DownloadStatus::Cancelled => ("已取消", theme.text_muted),
    }
}

pub(crate) fn format_download_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * KIB;
    const GIB: f64 = 1024.0 * MIB;
    let bytes = bytes as f64;
    if bytes >= GIB {
        format!("{:.2} GB", bytes / GIB)
    } else if bytes >= MIB {
        format!("{:.1} MB", bytes / MIB)
    } else if bytes >= KIB {
        format!("{:.1} KB", bytes / KIB)
    } else {
        format!("{} B", bytes as u64)
    }
}

pub(crate) fn format_download_transfer(downloaded: u64, total: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * KIB;
    const GIB: f64 = 1024.0 * MIB;
    let downloaded = downloaded as f64;
    let total = total as f64;
    if total >= GIB {
        format!(
            "{}/{} GB",
            format_compact_transfer_value(downloaded / GIB),
            format_compact_transfer_value(total / GIB)
        )
    } else if total >= MIB {
        format!(
            "{}/{} MB",
            format_compact_transfer_value(downloaded / MIB),
            format_compact_transfer_value(total / MIB)
        )
    } else if total >= KIB {
        format!(
            "{}/{} KB",
            format_compact_transfer_value(downloaded / KIB),
            format_compact_transfer_value(total / KIB)
        )
    } else {
        format!("{}/{} B", downloaded as u64, total as u64)
    }
}

pub(crate) fn format_download_rate(bytes_per_second: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * KIB;
    const GIB: f64 = 1024.0 * MIB;
    let rate = bytes_per_second as f64;
    if rate >= GIB {
        format!("{} GB/s", format_compact_transfer_value(rate / GIB))
    } else if rate >= MIB {
        format!("{} MB/s", format_compact_transfer_value(rate / MIB))
    } else if rate >= KIB {
        format!("{} KB/s", format_compact_transfer_value(rate / KIB))
    } else {
        format!("{bytes_per_second} B/s")
    }
}

pub(crate) fn format_download_remaining(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours == 0 {
        format!("{minutes:02}:{:02}", seconds % 60)
    } else if hours < 100 {
        format!("{hours}h{minutes:02}m")
    } else {
        "99h+".into()
    }
}

pub(crate) fn format_compact_transfer_value(value: f64) -> String {
    if value >= 100.0 || value.fract().abs() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

pub(crate) fn download_table_header(
    theme: Theme,
    sort: DownloadSortState,
    columns: DownloadListColumnConfig,
    main_window: Entity<MainWindow>,
) -> AnyElement {
    let name_header = download_sort_header_cell(
        theme,
        "名称",
        DownloadSortKey::Name,
        sort,
        main_window.clone(),
    )
    .min_w_0()
    .flex_1()
    .pl_9();
    let progress_header = div()
        .debug_selector(|| "download-transfer-header".into())
        .w(ordinary_rem(DOWNLOAD_PROGRESS_COLUMN_WIDTH))
        .flex_none()
        .flex()
        .items_center()
        .child(
            download_sort_header_cell(
                theme,
                "进度",
                DownloadSortKey::Progress,
                sort,
                main_window.clone(),
            )
            .w(ordinary_rem(DOWNLOAD_TRANSFERRED_COLUMN_WIDTH))
            .flex_none(),
        )
        .child(
            div()
                .debug_selector(|| "download-speed-header".into())
                .w(ordinary_rem(DOWNLOAD_SPEED_COLUMN_WIDTH))
                .flex_none()
                .child("速度"),
        )
        .child(
            div()
                .debug_selector(|| "download-remaining-header".into())
                .w(ordinary_rem(DOWNLOAD_REMAINING_COLUMN_WIDTH))
                .flex_none()
                .child("剩余"),
        );
    let status_header = download_sort_header_cell(
        theme,
        "状态",
        DownloadSortKey::Status,
        sort,
        main_window.clone(),
    )
    .w(ordinary_rem(DOWNLOAD_STATUS_COLUMN_WIDTH))
    .flex_none();
    div()
        .id("download-table-header")
        .debug_selector(|| "download-table-header".into())
        .h(ordinary_rem(DOWNLOAD_TABLE_HEADER_HEIGHT))
        .px_2()
        .border_b_1()
        .border_color(theme.border_subtle)
        .bg(theme.surface)
        .flex()
        .items_center()
        .gap_2()
        .text_size(ordinary_rem(TEXT_META))
        .text_color(theme.text_muted)
        .child(name_header)
        .when(columns.is_visible(DownloadListColumn::Category), |header| {
            header.child(
                div()
                    .debug_selector(|| "download-category-header".into())
                    .w(ordinary_rem(DOWNLOAD_CATEGORY_COLUMN_WIDTH))
                    .flex_none()
                    .child("分类"),
            )
        })
        .when(columns.is_visible(DownloadListColumn::Progress), |header| {
            header.child(progress_header)
        })
        .child(status_header)
        .when(columns.is_visible(DownloadListColumn::Created), |header| {
            header.child(
                download_sort_header_cell(
                    theme,
                    "添加时间",
                    DownloadSortKey::Created,
                    sort,
                    main_window.clone(),
                )
                .w(ordinary_rem(DOWNLOAD_CREATED_COLUMN_WIDTH))
                .flex_none(),
            )
        })
        .when(columns.is_visible(DownloadListColumn::SavePath), |header| {
            header.child(
                div()
                    .debug_selector(|| "download-save-path-header".into())
                    .w(ordinary_rem(
                        DownloadListColumn::SavePath
                            .width()
                            .unwrap_or(DOWNLOAD_SAVE_PATH_COLUMN_WIDTH),
                    ))
                    .flex_none()
                    .child("保存路径"),
            )
        })
        .when(
            columns.is_visible(DownloadListColumn::CompletedAt),
            |header| {
                header.child(
                    div()
                        .debug_selector(|| "download-completed-header".into())
                        .w(ordinary_rem(
                            DownloadListColumn::CompletedAt
                                .width()
                                .unwrap_or(DOWNLOAD_COMPLETED_COLUMN_WIDTH),
                        ))
                        .flex_none()
                        .child("完成时间"),
                )
            },
        )
        .when(columns.is_visible(DownloadListColumn::Duration), |header| {
            header.child(
                div()
                    .debug_selector(|| "download-duration-header".into())
                    .w(ordinary_rem(
                        DownloadListColumn::Duration
                            .width()
                            .unwrap_or(DOWNLOAD_DURATION_COLUMN_WIDTH),
                    ))
                    .flex_none()
                    .child("耗时"),
            )
        })
        .into_any_element()
}

pub(crate) fn download_sort_header_cell(
    theme: Theme,
    label: &'static str,
    key: DownloadSortKey,
    sort: DownloadSortState,
    main_window: Entity<MainWindow>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let active = sort.key == key;
    let accessible_name = if active {
        format!(
            "按{label}排序，当前{}",
            if sort.descending { "降序" } else { "升序" }
        )
    } else {
        format!("按{label}排序")
    };
    let label = if active {
        format!("{label} {}", if sort.descending { "↓" } else { "↑" })
    } else {
        label.to_owned()
    };
    div()
        .id(("download-sort-header", key as usize))
        .debug_selector(move || format!("download-sort-header-{}", key.diagnostic_name()))
        .h_full()
        .flex()
        .items_center()
        .child(
            Button::new(("download-sort-header-button", key as usize))
                .ghost()
                .xsmall()
                .compact()
                .accessibility_label(accessible_name)
                .w_full()
                .h_full()
                .p_0()
                .text_color(if active {
                    theme.accent_text
                } else {
                    theme.text_muted
                })
                .child(
                    div()
                        .w_full()
                        .text_size(ordinary_rem(TEXT_META))
                        .child(label),
                )
                .on_click(move |_event, _window, cx| {
                    main_window.update(cx, |window, cx| {
                        if set_download_sort(&mut window.download_sort, key, true) {
                            window
                                .download_list_scroll
                                .scroll_to_item(0, ScrollStrategy::Top);
                            persist_download_sort(window, cx);
                            cx.notify();
                        }
                    });
                }),
        )
}

/// Persists the current task-list sort so the next launch restores it. Both
/// the context-menu sort and the table-header sort must route through this —
/// a header-only click used to change the view without persisting.
pub(crate) fn persist_download_sort(window: &mut MainWindow, cx: &mut Context<MainWindow>) {
    let application = window.downloads.clone();
    let sort_key = window.download_sort.key.diagnostic_name().to_owned();
    let sort_descending = window.download_sort.descending;
    cx.defer(move |cx| {
        let _ = application.update(cx, |application, cx| {
            application.set_task_list_sort(Some(sort_key), Some(sort_descending), cx);
        });
    });
}

pub(crate) fn persist_download_columns(window: &mut MainWindow, cx: &mut Context<MainWindow>) {
    let application = window.downloads.clone();
    let columns = if window.download_columns == DownloadListColumnConfig::default() {
        None
    } else {
        Some(window.download_columns.to_saved())
    };
    cx.defer(move |cx| {
        let _ = application.update(cx, |application, cx| {
            application.set_task_list_visible_columns(columns, cx);
        });
    });
}

#[cfg(test)]
mod p1_columns_and_tray_tests {
    use super::*;
    use gpui_kit::TestAppContext;

    #[test]
    fn p1_download_columns_defaults_lock_and_persistence() {
        let mut config = DownloadListColumnConfig::default();
        assert!(config.is_visible(DownloadListColumn::Name));
        assert!(config.is_visible(DownloadListColumn::Category));
        assert!(config.is_visible(DownloadListColumn::Progress));
        assert!(config.is_visible(DownloadListColumn::Status));
        assert!(config.is_visible(DownloadListColumn::Created));
        assert!(!config.is_visible(DownloadListColumn::SavePath));
        assert!(!config.is_visible(DownloadListColumn::CompletedAt));
        assert!(!config.is_visible(DownloadListColumn::Duration));

        // Locked required columns cannot be hidden.
        assert!(!config.set_visible(DownloadListColumn::Name, false));
        assert!(!config.set_visible(DownloadListColumn::Status, false));
        assert!(config.is_visible(DownloadListColumn::Name));
        assert!(config.is_visible(DownloadListColumn::Status));

        // Optional columns toggle cleanly and roundtrip through saved IDs.
        assert!(config.set_visible(DownloadListColumn::SavePath, true));
        assert!(config.set_visible(DownloadListColumn::Duration, true));
        assert!(config.set_visible(DownloadListColumn::Category, false));
        let mut saved = config.to_saved();
        saved.push("unknown_future_column".into());
        let restored = DownloadListColumnConfig::from_saved(Some(&saved));
        assert_eq!(restored, config);
        assert!(restored.is_visible(DownloadListColumn::Name));
        assert!(restored.is_visible(DownloadListColumn::Status));

        // Widths are shared and positive for every fixed-width column.
        for column in DownloadListColumn::ALL {
            if column == DownloadListColumn::Name {
                assert!(column.width().is_none());
            } else {
                assert!(column.width().is_some_and(|w| w > 0.0));
            }
        }
    }

    #[gpui_kit::test]
    fn p1_tray_download_menu_state_dedup_and_speed_limit_toggle(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = nxtools_download::DownloadEngine::open_in_memory().expect("engine");
        let notifications =
            cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
        let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
        let config_path = dir.path().join("config.json");
        let mut config = nxtools_core::AppConfig::default();
        config.system.close_to_tray = true;
        config.save_to(&config_path).expect("save config");

        let application = cx.update(|cx| {
            cx.new(|cx| {
                DownloadApplication::new(
                    engine.clone(),
                    Rc::new(platform),
                    notifications,
                    crate::downloads::DownloadRuntimeContext {
                        fallback_default_directory: dir.path().to_path_buf(),
                        config,
                        config_path: config_path.clone(),
                        log_directory: dir.path().join("logs"),
                        database_path: dir.path().join("downloads.sqlite3"),
                        ffmpeg_install_directory: dir.path().join("ffmpeg"),
                    },
                    cx,
                )
            })
        });

        application.update(cx, |app, cx| {
            let initial = app.tray_download_menu_state();
            assert!(!initial.speed_limit_enabled);
            app.toggle_speed_limit_from_tray(uuid::Uuid::new_v4(), cx);
            let enabled = app.tray_download_menu_state();
            assert!(enabled.speed_limit_enabled);
            assert!(!enabled.speed_limit_label.is_empty());

            app.toggle_speed_limit_from_tray(uuid::Uuid::new_v4(), cx);
            let disabled = app.tray_download_menu_state();
            assert!(!disabled.speed_limit_enabled);

            // Column preference persists cleanly to AppConfig.
            let custom = vec!["name".into(), "status".into(), "save_path".into()];
            app.set_task_list_visible_columns(Some(custom.clone()), cx);
            assert_eq!(app.task_list_visible_columns(), Some(custom.as_slice()));
        });

        let reloaded = nxtools_core::AppConfig::load_from(&config_path).expect("reload config");
        assert_eq!(
            reloaded.download.task_list_visible_columns,
            Some(vec!["name".into(), "status".into(), "save_path".into()])
        );
    }
}

#[cfg(test)]
#[path = "download_average_tests.rs"]
mod download_average_tests;

#[cfg(test)]
pub(crate) mod projection_tests;

#[cfg(test)]
mod detail_async_tests;
