use crate::icons::MaterialIcon;
pub(super) use nxtools_extensions::workflow::WorkflowActionKind as Kind;
use nxtools_extensions::workflow::{
    NotificationLevel, TextBinding, TextComparison, ValueBinding, WorkflowAction,
    WorkflowDefinition, WorkflowDownloadOperation, WorkflowRole, WorkflowStep, WorkflowTextSource,
    WorkflowValue,
};

pub(super) trait Catalog {
    fn label(self) -> &'static str;
    fn category(self) -> &'static str;
    fn icon(self) -> MaterialIcon;
    fn show_in_palette(self) -> bool;
    fn help(self) -> &'static str;
    fn fresh(self) -> WorkflowStep;
    fn fresh_for(self, role: WorkflowRole) -> WorkflowStep;
}

impl Catalog for Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Trim => "去除首尾空白",
            Self::Replace => "替换文字",
            Self::UniqueLines => "删除重复行",
            Self::Uppercase => "转换为大写",
            Self::Lowercase => "转换为小写",
            Self::Copy => "复制到剪贴板",
            Self::DerivedHistory => "保存为历史记录",
            Self::Notify => "显示通知",
            Self::Delay => "等待",
            Self::Concat => "拼接文本",
            Self::Split => "分割文本",
            Self::Join => "合并文本列表",
            Self::Find => "查找文字",
            Self::Extract => "提取中间文本",
            Self::UrlEncode => "URL 编码",
            Self::UrlDecode => "URL 解码",
            Self::GetText => "获取文本",
            Self::SetVariable => "设置变量",
            Self::If => "如果 · 文本条件",
            Self::IfVariable => "如果 · 变量条件",
            Self::Else => "否则",
            Self::EndIf => "结束条件",
            Self::Repeat => "重复执行",
            Self::EndRepeat => "结束重复",
            Self::ReadClipboard => "读取指定剪贴板记录",
            Self::ReadDownload => "查询下载任务当前信息",
            Self::DownloadOperation => "下载任务操作",
            Self::Open => "打开目标",
            Self::Program => "运行程序",
            Self::BindVariable => "绑定值到变量",
            Self::IfValue => "如果 · 类型化值条件",
            Self::JoinValues => "合并列表值",
        }
    }

    fn category(self) -> &'static str {
        match self {
            Self::Trim
            | Self::Replace
            | Self::UniqueLines
            | Self::Uppercase
            | Self::Lowercase
            | Self::Concat
            | Self::Split
            | Self::Join
            | Self::JoinValues
            | Self::Find
            | Self::Extract
            | Self::UrlEncode
            | Self::UrlDecode => "文本处理",
            Self::Copy | Self::DerivedHistory | Self::GetText | Self::ReadClipboard => "剪贴板",
            Self::Open
            | Self::Program
            | Self::Notify
            | Self::ReadDownload
            | Self::DownloadOperation => "系统与宿主",
            _ => "流程与变量",
        }
    }

    fn icon(self) -> MaterialIcon {
        match self {
            Self::Trim
            | Self::Replace
            | Self::UniqueLines
            | Self::Uppercase
            | Self::Lowercase
            | Self::Concat
            | Self::Split
            | Self::Join
            | Self::JoinValues
            | Self::Extract => MaterialIcon::TextFields,
            Self::Find => MaterialIcon::Search,
            Self::UrlEncode | Self::UrlDecode => MaterialIcon::Language,
            Self::Copy => MaterialIcon::ContentCopy,
            Self::GetText | Self::ReadClipboard => MaterialIcon::ContentPaste,
            Self::DerivedHistory => MaterialIcon::History,
            Self::Notify => MaterialIcon::Info,
            Self::Delay => MaterialIcon::ProgressActivity,
            Self::Open => MaterialIcon::OpenInNew,
            Self::Program => MaterialIcon::Terminal,
            Self::ReadDownload | Self::DownloadOperation => MaterialIcon::Download,
            Self::SetVariable | Self::BindVariable => MaterialIcon::DataObject,
            Self::If
            | Self::IfVariable
            | Self::IfValue
            | Self::Else
            | Self::EndIf
            | Self::Repeat
            | Self::EndRepeat => MaterialIcon::Dashboard,
        }
    }

    fn show_in_palette(self) -> bool {
        !matches!(self, Self::EndIf | Self::EndRepeat)
    }

    fn help(self) -> &'static str {
        match self {
            Self::Trim => "去除文本首尾空白。例如，把「  hello  」转换为「hello」。",
            Self::Replace => "替换所有字面匹配，不使用正则表达式。查找文字不能为空。",
            Self::UniqueLines => "删除重复的整行，保留每行首次出现的位置，使用换行符连接。",
            Self::Uppercase => "把文本转换为大写。例如，「Hello」变成「HELLO」。",
            Self::Lowercase => "把文本转换为小写。例如，「Hello」变成「hello」。",
            Self::Copy => "写入系统剪贴板，收到实际完成回执后才算成功。",
            Self::DerivedHistory => {
                "保存为活动历史记录的派生记录，保留原记录。与原文相同不会新增记录。"
            }
            Self::Notify => "显示信息、成功或错误通知，沿用全局通知位置、样式和时长。",
            Self::Delay => "等待指定的毫秒数。正在等待时可以停止执行。",
            Self::Concat => {
                "将两份文本按顺序拼接，中间可加入分隔文字。两份文本都可绑定变量或前一步结果。"
            }
            Self::Split => {
                "按字面分隔符分割文本，保留空项。将结果映射到文本列表变量，可用合并节点继续处理。"
            }
            Self::Join => "读取文本列表变量，使用指定分隔符连接各项，输出文本。",
            Self::Find => {
                "查找第一次字面匹配。输出是否找到、匹配文字和从零开始的字符位置；未找到时位置为 -1。"
            }
            Self::Extract => {
                "提取第一组起始、结束标记之间的文字，不包含标记。没有匹配时输出空文本和未找到。"
            }
            Self::UrlEncode => {
                "按 UTF-8 编码 URL 参数值，空格变为 %20。不会把完整网址当成已经编码的参数。"
            }
            Self::UrlDecode => "解码百分号形式的 UTF-8 文本。加号保持为加号；无效编码会报告失败。",
            Self::GetText => {
                "明确选择功能输入、当前系统剪贴板或外部窗口选中文本。取选中文本只使用只读文本选择接口；不支持时报告失败，不模拟 Ctrl+C。来源未提供网址时，来源网址为空。"
            }
            Self::SetVariable => {
                "把指定的固定值写入同类型变量。变量名称可修改，引用始终使用稳定标识。"
            }
            Self::If => {
                "判断文本是否相等、不相等、包含指定文字或为空。条件不成立时跳到否则或结束条件。需要配对的结束条件节点。"
            }
            Self::IfVariable => {
                "比较变量与同类型固定值，可判断布尔成功标志、数字、文本或列表。需要配对的结束条件节点。"
            }
            Self::Else => "条件不成立时执行这一分支。与前面的如果和后面的结束条件配对。",
            Self::EndIf => "结束最近一层如果／否则。结构不完整时不能运行，但草稿仍可继续编辑。",
            Self::Repeat => {
                "重复执行到结束重复之间的步骤，次数为 1–100。最多嵌套 8 层，一次运行最多执行 4096 个步骤；每轮都可以停止。"
            }
            Self::EndRepeat => {
                "结束最近一层重复执行。循环内使用变量保留和更新结果，不使用任意跳转。"
            }
            Self::ReadClipboard => {
                "按明确记录 ID 主动查询。文本、文件列表或图片尺寸由记录类型决定；不读取图片像素。"
            }
            Self::ReadDownload => {
                "按任务 ID 查询当前任务状态、来源链接、文件名与保存目录；与事件调用快照区分。"
            }
            Self::DownloadOperation => {
                "对明确的已有任务发出暂停、继续或取消命令。实际受理回执不等于最终任务状态。"
            }
            Self::Open => "通过已有原生打开入口打开目标，等待实际回执。",
            Self::Program => "使用已有程序启动入口，填写可执行文件、参数和工作目录。",
            Self::BindVariable => "从同类型的固定值、本次上下文、具体步骤输出或变量赋值。",
            Self::IfValue => "比较两个同类型值，可直接判断步骤成功标志；需要配对的结束条件。",
            Self::JoinValues => "直接合并上下文或步骤输出的文本列表，不要求中转变量。",
        }
    }

    fn fresh(self) -> WorkflowStep {
        let text = TextBinding::Input;
        let action = match self {
            Self::Trim => WorkflowAction::Trim { text },
            Self::Replace => WorkflowAction::Replace {
                text,
                find: String::new(),
                replace: String::new(),
            },
            Self::UniqueLines => WorkflowAction::UniqueLines { text },
            Self::Uppercase => WorkflowAction::Uppercase { text },
            Self::Lowercase => WorkflowAction::Lowercase { text },
            Self::Copy => WorkflowAction::Copy { text },
            Self::DerivedHistory => WorkflowAction::DerivedHistory { text },
            Self::Notify => WorkflowAction::Notify {
                level: NotificationLevel::Info,
                title: "流程通知".into(),
                message: text,
            },
            Self::Delay => WorkflowAction::Delay { milliseconds: 1000 },
            Self::Concat => WorkflowAction::Concat {
                text,
                other: TextBinding::Literal {
                    value: String::new(),
                },
                separator: String::new(),
            },
            Self::Split => WorkflowAction::Split {
                text,
                separator: "\n".into(),
            },
            Self::Join => WorkflowAction::Join {
                variable_id: uuid::Uuid::nil(),
                separator: "\n".into(),
            },
            Self::Find => WorkflowAction::Find {
                text,
                find: String::new(),
            },
            Self::Extract => WorkflowAction::Extract {
                text,
                start: String::new(),
                end: String::new(),
            },
            Self::UrlEncode => WorkflowAction::UrlEncode { text },
            Self::UrlDecode => WorkflowAction::UrlDecode { text },
            Self::GetText => WorkflowAction::GetText {
                source: WorkflowTextSource::InputHistory,
            },
            Self::SetVariable => WorkflowAction::SetVariable {
                variable_id: uuid::Uuid::nil(),
                value: WorkflowValue::Text(String::new()),
            },
            Self::If => WorkflowAction::If {
                text,
                comparison: TextComparison::Equals,
                value: String::new(),
            },
            Self::IfVariable => WorkflowAction::IfVariable {
                variable_id: uuid::Uuid::nil(),
                equals: WorkflowValue::Boolean(true),
            },
            Self::Else => WorkflowAction::Else {},
            Self::EndIf => WorkflowAction::EndIf {},
            Self::Repeat => WorkflowAction::Repeat { count: 2 },
            Self::EndRepeat => WorkflowAction::EndRepeat {},
            Self::ReadClipboard => WorkflowAction::ReadClipboard {
                item_id: ValueBinding::Literal {
                    value: WorkflowValue::Number(0),
                },
            },
            Self::ReadDownload => WorkflowAction::ReadDownload { task_id: text },
            Self::DownloadOperation => WorkflowAction::DownloadOperation {
                task_id: text,
                operation: WorkflowDownloadOperation::Pause,
            },
            Self::Open => WorkflowAction::Open { target: text },
            Self::Program => WorkflowAction::Program {
                executable: text,
                arguments: Vec::new(),
                working_directory: String::new(),
            },
            Self::BindVariable => WorkflowAction::BindVariable {
                variable_id: uuid::Uuid::nil(),
                binding: ValueBinding::Literal {
                    value: WorkflowValue::Text(String::new()),
                },
            },
            Self::IfValue => WorkflowAction::IfValue {
                binding: ValueBinding::Literal {
                    value: WorkflowValue::Boolean(true),
                },
                equals: WorkflowValue::Boolean(true),
            },
            Self::JoinValues => WorkflowAction::JoinValues {
                items: ValueBinding::Literal {
                    value: WorkflowValue::TextList(Vec::new()),
                },
                separator: "\n".into(),
            },
        };
        WorkflowStep {
            id: uuid::Uuid::new_v4(),
            name: self.label().into(),
            comment: String::new(),
            enabled: true,
            post_delay_ms: 0,
            action,
            outputs: Vec::new(),
            failure_policy: Default::default(),
        }
    }

    fn fresh_for(self, role: WorkflowRole) -> WorkflowStep {
        let mut step = self.fresh();
        use nxtools_extensions::workflow::ContextField as F;
        let primary = match role {
            WorkflowRole::ClipboardAction => Some(F::ClipboardText),
            WorkflowRole::DownloadResolve => Some(F::DownloadCurrentUrl),
            WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider => Some(F::Query),
            WorkflowRole::ToolsAction => Some(F::ManualText),
            _ => None,
        };
        for binding in step.action.bindings_mut() {
            if matches!(binding, TextBinding::Input) {
                *binding = primary.map_or_else(
                    || TextBinding::Literal {
                        value: String::new(),
                    },
                    |field| TextBinding::Context { field },
                );
            }
        }
        match &mut step.action {
            WorkflowAction::ReadClipboard { item_id }
                if matches!(
                    role,
                    WorkflowRole::ClipboardAction | WorkflowRole::ClipboardCommitted
                ) =>
            {
                *item_id = ValueBinding::Context {
                    field: F::ClipboardItemId,
                }
            }
            WorkflowAction::ReadDownload { task_id }
            | WorkflowAction::DownloadOperation { task_id, .. }
                if role.is_download_event() =>
            {
                *task_id = TextBinding::Context {
                    field: F::DownloadTaskId,
                }
            }
            _ => {}
        }
        if self == Kind::GetText && role != WorkflowRole::ClipboardAction && !role.calculates() {
            step.action = WorkflowAction::GetText {
                source: WorkflowTextSource::CurrentClipboard,
            };
        }
        step
    }
}

fn short_preview(raw: &str, max_chars: usize) -> String {
    let single: String = raw
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .take(max_chars)
        .collect();
    if raw.chars().count() > max_chars {
        format!("{single}…")
    } else {
        single
    }
}

/// Quicker-style concise inline summary shown on each step row (`StepNode.StepInfo`).
pub(super) fn step_summary(
    step: &WorkflowStep,
    definition: &WorkflowDefinition,
    _role: WorkflowRole,
) -> Option<String> {
    let comment = step.comment.trim();
    if !comment.is_empty() {
        return Some(short_preview(comment, 36));
    }
    let var_name = |id: uuid::Uuid| -> String {
        definition
            .variables
            .iter()
            .find(|v| v.id == id)
            .map_or_else(|| "未选变量".to_owned(), |v| v.name.clone())
    };
    match &step.action {
        WorkflowAction::Replace { find, replace, .. } => {
            if find.is_empty() {
                Some("请填写查找文字".into())
            } else {
                Some(format!(
                    "「{}」→「{}」",
                    short_preview(find, 12),
                    short_preview(replace, 12)
                ))
            }
        }
        WorkflowAction::Concat { separator, .. } => {
            if separator.is_empty() {
                Some("直接拼接两段文本".into())
            } else {
                Some(format!("分隔符「{}」", short_preview(separator, 10)))
            }
        }
        WorkflowAction::Split { separator, .. } => Some(format!(
            "按「{}」分割",
            if separator == "\n" {
                "换行".into()
            } else {
                short_preview(separator, 10)
            }
        )),
        WorkflowAction::Join {
            variable_id,
            separator,
        } => Some(format!(
            "合并「{}」（分隔「{}」）",
            var_name(*variable_id),
            if separator == "\n" {
                "换行".into()
            } else {
                short_preview(separator, 8)
            }
        )),
        WorkflowAction::JoinValues { separator, .. } => Some(format!(
            "分隔符「{}」",
            if separator == "\n" {
                "换行".into()
            } else {
                short_preview(separator, 8)
            }
        )),
        WorkflowAction::Find { find, .. } => {
            if find.is_empty() {
                Some("请填写查找文字".into())
            } else {
                Some(format!("查找「{}」", short_preview(find, 16)))
            }
        }
        WorkflowAction::Extract { start, end, .. } => {
            if start.is_empty() && end.is_empty() {
                Some("请填写起止标记".into())
            } else {
                Some(format!(
                    "「{}」…「{}」",
                    short_preview(start, 10),
                    short_preview(end, 10)
                ))
            }
        }
        WorkflowAction::Notify { title, .. } => {
            let trimmed = title.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(format!("标题「{}」", short_preview(trimmed, 18)))
            }
        }
        WorkflowAction::Delay { milliseconds } => Some(format!("等待 {milliseconds} ms")),
        WorkflowAction::Repeat { count } => Some(format!("重复执行 {count} 次")),
        WorkflowAction::If {
            comparison, value, ..
        } => {
            let op = match comparison {
                TextComparison::Equals => "等于",
                TextComparison::NotEquals => "不等于",
                TextComparison::Contains => "包含",
                TextComparison::IsEmpty => "为空",
            };
            if *comparison == TextComparison::IsEmpty {
                Some("条件：文本为空".into())
            } else {
                Some(format!("条件：{op}「{}」", short_preview(value, 14)))
            }
        }
        WorkflowAction::IfVariable {
            variable_id,
            equals,
        } => Some(format!(
            "{} == {}",
            var_name(*variable_id),
            short_preview(&super::variables::value_summary(equals), 14)
        )),
        WorkflowAction::IfValue { equals, .. } => Some(format!(
            "== {}",
            short_preview(&super::variables::value_summary(equals), 14)
        )),
        WorkflowAction::SetVariable { variable_id, value } => Some(format!(
            "{} = {}",
            var_name(*variable_id),
            short_preview(&super::variables::value_summary(value), 16)
        )),
        WorkflowAction::BindVariable { variable_id, .. } => {
            Some(format!("写入「{}」", var_name(*variable_id)))
        }
        WorkflowAction::DownloadOperation { operation, .. } => Some(
            match operation {
                WorkflowDownloadOperation::Pause => "暂停任务",
                WorkflowDownloadOperation::Resume => "继续任务",
                WorkflowDownloadOperation::Cancel => "取消任务",
            }
            .into(),
        ),
        WorkflowAction::Program { arguments, .. } if !arguments.is_empty() => {
            Some(format!("{} 个启动参数", arguments.len()))
        }
        WorkflowAction::Else {} => Some("条件不成立时执行".into()),
        WorkflowAction::EndIf {} => Some("结束（如果）".into()),
        WorkflowAction::EndRepeat {} => Some("结束（重复）".into()),
        _ => None,
    }
}
