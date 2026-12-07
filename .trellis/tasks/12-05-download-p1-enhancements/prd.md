# 任务书：NxTools.Next 下载子系统 P1 增强（7 个分片）

> 目标：在 P0（失效链接刷新续传、下载全屏静默、主列表已完成文件拖出、扩展悬浮/拦截/403 兜底、新建下载剩余空间）已完成的基础上，按分片落地 P1 的 7 项下载体验与能力增强。  
> 适用对象：新对话直接按本文档执行，无需回溯历史聊天上下文。

---

## 一、开工前必读与硬性约束

开始写任何代码前，先按 `AGENTS.md` 阅读以下规范文档：
1. `.trellis/spec/index.md` 及对应层规范（`shared/engineering.md`、`shared/ui-component-selection.md`、`nxtools-download/backend/index.md`、`nxtools-desktop/backend/index.md`、`browser-extension/index.md`）。
2. `docs/reference-code/gpui-kit-component-table.md`、`docs/reference-code/gpui-kit-0120.md`、`docs/reference-code/download.md`。

执行全程必须遵守的边界：
- **三层职责边界**：Rust 拥有状态与布局，C#（`PlatformHost`）拥有 Windows 原生 API（托盘/Shell/OLE），GPUI 仅负责渲染。
- **GPUI 实体租借安全**：实体回调内禁止同步更新可能写回当前借用实体的跨实体对象（含缓存命中路径），跨实体写操作统一 `cx.defer` / `window.defer` 推迟到下一轮；耗时磁盘 I/O（目录迁移、哈希计算、远程 ZIP 探测）必须在 `cx.background_executor()` 或 engine 后台线程完成，不阻塞 UI 线程。
- **GPUI 组件规范**：桌面端必须优先使用官方 `gpui_kit 0.12.0` 控件（`Button`、`Input`、`Select`、`Checkbox`、`Switch`、`Dialog`、`Popover`、`Alert`、`Tabs` 等），不得手绘普通控件替代品，不得修改 vendor 补丁文件。
- **配置与协议向后兼容**：新增 `nxtools-core` 配置字段和 `nxtools-protocol` / `nxtools-download` 协议字段一律加 `#[serde(default)]`（可选字段加 `skip_serializing_if`），保证旧版 `config.json` 与 SQLite 数据库无损升级。
- **日志隐私与诊断契约**：所有新增用户交互与跨进程操作必须带 `correlation_id` 记录受理/终态/耗时/原生错误码；严禁在日志中输出 URL、文件路径、代理凭据、Cookie、Header 或剪贴板内容。
- **Windows 编译约束（极其重要）**：
  - 本机所有 Cargo 命令必须显式设置：
    `$env:CARGO_BUILD_JOBS='1'; $env:CARGO_INCREMENTAL='0'; $env:RUSTFLAGS='-C codegen-units=256'`
  - **严禁并发运行多个 Cargo 构建/测试命令**，必须串行执行，避免提交内存耗尽导致 `0xc0000409`。
  - 每次编辑 `.cs` 文件后确保保留 **CRLF (`\r\n`)** 换行符（`NxTools.PlatformHost.Tests` 中存在字面 `\r\n` 源码检查）。
  - 浏览器扩展须遵守单文件行数限制（`content-script.js <= 1600` 行、`content/*.js <= 400` 行、`popup.css` 禁止裸 hex/rgba 颜色、`popup/*.js` 中所有 `getElementById` 必须与 `popup.html` 精确匹配）。
- **交付边界**：未收到用户明确指令前，**不要执行安装包打包或 `git push`**。
- **已知无关基线（供对照，勿误判为本次回归）**：
  - `nxtools-desktop` 存在 4 项与本次任务无关的既有基线失败：`main_window::tests::download_workspace_is_one_filter_strip_flat_table_and_docked_inspector`（`download_batch_toolbar` 内已有 `Button::new`）、`downloads::new_download_view::overlay_rem_tests::audit06_overlay_media_long_last_item_wheel_and_release_keep_original_selection`、`downloads::settings_view::category_extensions::tests::category_extension_tags_add_enter_cancel_escape_and_saving_keep_original_owners`、`downloads::settings_view::settings_task_rem_tests::user_feedback_default_solid_settings_navigation_preserves_visible_regions`。

---

## 二、推荐执行顺序

按独立性与风险从低到高建议依次实施，每完成一个分片即跑该分片测试变绿再进入下一片：

1. **P1-4**：文件哈希校验（MD5 / SHA-256）——纯桌面详情页 + 后台流式计算，零协议/数据库变更。
2. **P1-6**：浏览器扩展三项补齐（外挂字幕 + 图片筛选页签 + 私有协议解包）——纯 JS 扩展与 Node 单测，反馈最快。
3. **P1-1**：按站点代理规则 + SOCKS5——`nxtools-core` + `nxtools-network` + 网络设置页。
4. **P1-2**：已暂停/失败任务移动目录 & 下载中延迟重命名——下载引擎状态机、SQLite 事务与桌面菜单/对话框。
5. **P1-3**：下载完成后联动内置 `nxtools-archive`——完成动作与完成窗/右键菜单打通全局 `ArchiveApplication`。
6. **P1-5**：托盘下载快捷项 + 主下载列表列显隐——C# 托盘 + 协议扩展 + 主下载表头配置。
7. **P1-7**：远程 ZIP 按 HTTP Range 局部预览与单文件下载——独立协议/流式解压模块，最后实施。

---

## 三、分片详细规格

### P1-1：按站点代理规则（直连 / 走代理）+ SOCKS5

**目标**
- 在全局代理模式中新增 SOCKS5 支持（`ManualSocks5` 或统一代理协议枚举，支持 `socks5h://` 远端 DNS 解析）。
- 支持按站点域名/通配符（`example.com`、`*.example.com`）配置分流规则：`Direct`（直连）、`UseProxy`（走手动代理）或 `System`（走系统代理），典型场景如 GitHub 走代理、国内镜像直连。

**代码落点**
- `Cargo.toml`：`reqwest` features 增加 `"socks"`（先确认本地离线缓存/lock 状态；若需拉取新 crate 无法联网则及时回报）。
- `rust/crates/nxtools-core/src/lib.rs`：扩展 `NetworkProxyMode`（新增 `ManualSocks5`）、在 `NetworkSettings` / `NetworkProxySettings` 下增加 `#[serde(default)] pub site_rules: Vec<NetworkSiteProxyRule>`（`pattern`、`action`、`enabled`）。
- `rust/crates/nxtools-network/src/lib.rs`：
  - `NetworkOperationSnapshot` 支持解析目标 URL 主机并匹配站点规则（精确域名 + `*.domain` 通配符；优先精确匹配，其次最长后缀匹配；无规则回退全局模式）。
  - 保留 `build_client` 兼容调用，同时新增按目标 URL 解析路由或带自定义 `reqwest::Proxy::custom(...)` 路由决策器的客户端构建，保证重定向跳转跨域也能按目标主机路由，且 `route_key()` 包含规则指纹以便连接池安全复用/失效。
  - 代理凭据（若配置）不得进入日志和 `route_key` 明文。
- `rust/apps/nxtools-desktop/src/network_settings.rs`（及相关设置页）：增加 SOCKS5 选项与紧凑的站点规则管理区（官方 `Select` / `Input` / `Button`），保存时通过 `NetworkPolicy::update` 立即生效于后续下载与探测。

**关键不变式**
- 正在进行中的单次下载仍使用启动时冻结的 `NetworkOperationSnapshot`，中途修改配置不破坏已开启请求。
- 旧版 `config.json` 无 `site_rules` 时反序列化为默认空列表，行为与原全局代理完全一致。
- 非法模式/空主机/非法端口在 `normalize_and_validate` 中明确拒绝并返回可读中文错误。

**必过测试**
- `nxtools-core`：`NetworkSettings` 旧 JSON 兼容与 `ManualSocks5` + `site_rules` 往返测试。
- `nxtools-network`：通配符/精确域名/大小写/优先级路由单元测试 + `ManualSocks5` endpoint 校验 + `route_key` 变更测试。
- `nxtools-download`：`http_client_contract` 或单元测试验证规则命中直连绕过全局代理、命中代理走向代理。

---

### P1-2：已暂停/失败任务移动目录 & 下载中延迟重命名

**目标**
- **移动目录（MoveDirectory）**：允许 `Paused`（用户暂停）、`Failed`、`Created`、`Waiting`（非活跃传输）任务更换目标保存目录；若已有 `.nxtools-part` 临时文件，安全迁移（同卷 `rename`，跨卷复制校验字节数后再删旧文件，失败时清理半成品并回滚），并在 SQLite 事务中原子更新 `request.save_directory`、`save_directory_explicit = true` 与 `temporary_path`。
- **延迟重命名（Rename）**：
  - 非活跃任务（`Created` / `Waiting` / `Paused` / `Failed`）：校验 Windows 安全文件名后直接更新 `request.file_name`（及对应目标路径）。
  - 下载中任务（`Downloading` / `Probing`）：允许编辑目标文件名并持久化到任务状态，**不中断当前分片写入与 `.nxtools-part` 句柄**，在最终 `commit` 阶段自动落地为新文件名（如新文件名冲突仍复用既有 `DestinationExists` 冲突处理）。
  - 已完成任务（`Completed`）：不在本命令强行覆盖，或明确提示走本地文件重命名/保持只读边界。

**代码落点**
- `rust/crates/nxtools-download/src/message.rs`：扩展 `DownloadTaskAction` 或新增 `DownloadCommand::MoveTaskDirectory { task_id, target_directory }` 与 `DownloadCommand::RenameTaskFile { task_id, file_name }`（带 `#[serde(default)]` 兼容旧协议）。
- `rust/crates/nxtools-download/src/storage.rs`：新增原子持久化方法更新任务 `request`（`save_directory` / `file_name`）与 `temporary_path`。
- `rust/crates/nxtools-download/src/engine/`：新增 `task_mutation.rs`（或置于对应子模块），执行状态守卫、Windows 文件名合法性检查（复用 `is_safe_windows_file_name`）、跨卷拷贝迁移、剩余空间校验（`DownloadStorageRequirement`）及 SQLite 原子提交；下载中重命名时确保 `final_path` 派生在 `commit_prepared` / 分片完成提交阶段读取最新 `request.file_name`。
- `rust/crates/nxtools-download-ipc/src/lib.rs`：透传新命令。
- `rust/apps/nxtools-desktop/src/main_window/download_page.rs` & `rust/apps/nxtools-desktop/src/downloads/`：
  - 主列表单选右键菜单增加「重命名文件…」「移动保存目录…」（仅在状态合法时展示，遵循 `download_task_context_menu` 仅 `batch_busy` 才 `.disabled()` 的既有契约）。
  - 目录选择复用现有 `DownloadDirectoryPickerRequest` / `PlatformCommand::PickDirectory` 异步边界；重命名使用官方 `Dialog` + `Input`。

**关键不变式**
- 跨卷移动 `.nxtools-part` 期间不得阻塞 UI 线程，不得在目标空间不足或目标目录不可写时删除源 `.nxtools-part`。
- 下载中延迟重命名不得打断正在传输的 `SegmentWriter` 偏移或引发 `FileChanged` 误报。
- 媒体任务（HLS/DASH）若不支持中途变更临时目录，需明确在引擎守卫与右键能力矩阵中同步排除。

**必过测试**
- `nxtools-download` 集成测试：
  - 暂停任务带 `.nxtools-part` 迁移目录（含同目录幂等、目标不可写回滚、迁移后继续下载完成并字节一致）。
  - 下载中延迟重命名并在完成提交时写入新文件名，原文件名不存在；非法 Windows 文件名（`..`、`CON`、`/`、空串）被拒绝。
- `nxtools-desktop`：右键菜单能力矩阵测试（不同状态显示/隐藏正确）与重命名弹窗提交测试。

---

### P1-3：下载完成后联动内置 `nxtools-archive`（完整性校验 / 一键解压）

**目标**
- 识别常见压缩包成品（`.zip`、`.7z`、`.rar`、`.tar`、`.tar.gz`/`.tgz`、`.tar.xz`/`.txz`、`.tar.bz2`/`.tbz2`、`.tar.zst`、`.gz`、`.xz`、`.zst`）。
- 在 3 个入口与现有 `ArchiveApplication`（`rust/apps/nxtools-desktop/src/archive.rs`）无缝联动：
  1. **完成任务窗 & 主列表已完成压缩包右键菜单**：新增「在压缩包中查看」与「解压到当前目录 / 文件夹…」（通过 `archive::open_internal` / `archive::extract_from_window` 延迟触发）。
  2. **任务/全局完成动作**：扩展 `DownloadCompletionAction` 或下载完成设置，增加可选「压缩包下载完成后自动解压到同名目录」（或完成通知卡片附带「一键解压」动作按钮）。
  3. **压缩包完整性检查**：对已完成压缩包可触发只读测试/校验（复用 `nxtools-archive` 现有测试能力或 `ArchiveApplication` 入口），结果通过现有 `NotificationCenter` 反馈。

**代码落点**
- `rust/apps/nxtools-desktop/src/archive.rs` & `rust/apps/nxtools-desktop/src/archive/application.rs`：确认并暴露（如尚未公开）面向下载模块调用的「按路径浏览」「按路径一键解压」「按路径测试完整性」安全入口（全部走 `cx.defer`，不重入 `DownloadApplication`）。
- `rust/apps/nxtools-desktop/src/downloads/completion_actions.rs` & `completion_shutdown_impl.rs`：接入完成后的压缩包自动解压策略（受全屏静默约束，不打断全屏，且若同时配置了关机/休眠倒计时，需先等解压完成或明确互斥，不得在解压中途关机）。
- `rust/apps/nxtools-desktop/src/downloads/task_window.rs` & `rust/apps/nxtools-desktop/src/main_window/download_page.rs`：仅对 `Completed` 且 `has_final_artifact` 且扩展名命中支持压缩格式的任务展示「查看压缩包 / 解压」入口。

**关键不变式**
- 非压缩包任务零 UI 变化；已完成任务窗口按钮不得超出固定窗口宽度/高度预算。
- 跨模块调用 `ArchiveApplication` 必须通过 `cx.defer` 与 `WeakEntity` 保护，避免与 `DownloadApplication` 循环借用。
- 自动解压仅在文件真实存在且未被外部删除时执行，跳过已存在冲突时遵循 `nxtools-archive` 原有冲突安全策略，不静默覆盖用户已有文件。

**必过测试**
- 压缩包扩展名识别单元测试（覆盖复合后缀 `.tar.gz`、大小写、普通 `.bin` 不误判）。
- `nxtools-desktop`：已完成 `.zip` 任务右键菜单与完成窗出现压缩包操作、普通 `.bin` 不出现；点击触发 `ArchiveApplication` 入口而不重入 `DownloadApplication`。

---

### P1-4：文件哈希校验（MD5 / SHA-256）

**目标**
- 在主下载列表下方详情面板的「校验」区域（`rust/apps/nxtools-desktop/src/main_window/download_page.rs` 现有 ETag / Range 校验展示处），为已完成且本地文件存在的任务增加：
  - 算法选择或一键计算 **SHA-256** 与 **MD5**（后台流式分块读取，不一次性读入内存，支持切换任务/关闭详情时通过 generation + `AtomicBool` 取消计算）。
  - 结果展示与一键复制按钮。
  - 「预期校验值」输入框：粘贴任意大小写、带空格/连字符或 `sha256:` / `md5:` 前缀的预期哈希后，按长度（32 位 hex 自动判定 MD5，64 位 hex 自动判定 SHA-256）实时比对，展示明确「一致（通过）」/「不一致（校验失败）」状态。

**代码落点**
- `Cargo.toml` & `rust/apps/nxtools-desktop/Cargo.toml`：`sha2 = "0.10.9"` 已在工作区可用；MD5 若离线环境不方便新增 `md-5` crate，可在桌面端内部写一个约 80 行、带 RFC 1321 测试向量的纯 Rust 流式 `Md5Hasher`（无 `unsafe`），零新增外部依赖。
- `rust/apps/nxtools-desktop/src/downloads/`：新增 `file_hash.rs`（纯流式 `compute_file_hashes(path, cancel_flag)` + 预期哈希规范化与比对函数 + 单元测试）。
- `rust/apps/nxtools-desktop/src/main_window.rs` & `rust/apps/nxtools-desktop/src/main_window/download_page.rs`：在 `MainWindow` 持有当前任务哈希计算状态（绑定 `task_id` + `final_path` + `generation` + `Arc<AtomicBool>` 取消令牌），切换选中任务或关闭详情面板立即取消旧计算并丢弃过期回调；在 `download_task_detail` 校验区渲染官方 `Button` / `Input` / 状态标签。

**关键不变式**
- 绝不在 UI 线程执行文件读取或哈希计算；大文件（数 GB）内存占用恒定（如 `256 KiB` 缓冲）。
- 文件被删除/移动或读取失败时显示友好提示，不得 panic 或卡死在「计算中」。
- 切换选中任务后，旧任务迟到的计算结果必须被 `generation` 丢弃，不能写到新任务详情里。

**必过测试**
- `file_hash.rs` 单元测试：空文件、多块文件 SHA-256 & MD5 与标准 RFC 1321 / FIPS 180-4 向量一致；取消令牌触发立即中止；预期哈希规范化（大小写、空格、`sha256:` 前缀、长度自动识别、不匹配检测）。
- `main_window/tests.rs`：已完成任务详情页触发计算并完成比对，切换任务后旧结果不串入。

---

### P1-5：托盘快捷项（暂停全部 / 切换限速）与列表列显隐

**目标**
- **系统托盘下载快捷项**：在现有托盘右键菜单（「打开 NxTools」「退出」）之间增加下载常用项：
  - 「暂停全部下载」/「继续全部下载」（动态或独立菜单项，按桌面端下发状态更新）
  - 「限速开关」（显示当前是否启用全局限速及速率摘要，点击快速切换启用/禁用全局限速）
  - 「新建下载…」
- **主下载列表列显隐**：
  - 在 `DownloadSettings` 中持久化可见列配置（`#[serde(default)]` 默认保持当前已有列集合不变，额外可选列：`保存路径`、`完成时间`、`耗时`）。
  - 在主下载表头右键菜单或表头右侧紧凑列配置 `Popover` 中勾选显隐列（`文件名` 和 `状态` 为必选锁定列，避免表格为空）。

**代码落点**
- `rust/crates/nxtools-protocol/src/lib.rs`：
  - 扩展 `TrayAction` 枚举（`PauseAllDownloads`、`ResumeAllDownloads`、`ToggleDownloadSpeedLimit`、`OpenNewDownload`）。
  - 扩展 `ConfigureTrayCommand`（向后兼容 `#[serde(default)]` 字段，如 `download_menu_state: Option<TrayDownloadMenuState>`，含活跃任务数、暂停任务数、限速是否启用及显示标签）。
- `csharp/NxTools.PlatformHost/Protocol/PlatformCommandParser.cs`、`PlatformEventEnvelopeFactory.cs`、`Windows/DesktopTrayController.cs`、`Windows/WindowsPlatformAdapter.cs`：
  - 在托盘菜单中挂载新项并支持热更新菜单项文本/勾选/可用态（不重建 `NotifyIcon` 避免托盘闪烁）；点击后发出对应 `TrayActionRequested`。
  - 记得保留所有 `.cs` 文件 CRLF 换行，并在 `NxTools.PlatformHost.Tests` 补充对应测试及 `TestEffects.cs` 登记。
- `rust/apps/nxtools-desktop/src/main.rs` & `rust/apps/nxtools-desktop/src/downloads.rs`：处理新增 `TrayAction` 并在任务状态/限速变化时去抖同步托盘菜单状态（状态未变化时不重发命令）。
- `rust/crates/nxtools-core/src/lib.rs` & `rust/apps/nxtools-desktop/src/main_window/download_page.rs`：新增列显隐配置持久化及表头/行单元格联动渲染，保证所有可见列宽度之和与表头严格对齐、窄宽下不溢出裁切。

**关键不变式**
- 托盘状态更新绝不可销毁/重建 `NotifyIcon`；禁用托盘图标或退出时仍需完整释放 `ContextMenuStrip` 与句柄。
- `DownloadSettings` 默认列配置与现有 UI 完全一致，不破坏既有列布局测试（`download_workspace_is_one_filter_strip_flat_table_and_docked_inspector` 中 `DOWNLOAD_CATEGORY_COLUMN_WIDTH` 等断言）。
- 列表表头与虚拟化行共享同一套列宽计算函数，禁止双份硬编码宽度。

**必过测试**
- `nxtools-protocol`：新增 `TrayAction` 与 `ConfigureTrayCommand`（含旧 JSON 缺省字段）往返测试。
- C# `NxTools.PlatformHost.Tests`：托盘菜单项解析、热更新、事件发送与资源释放测试。
- `nxtools-desktop`：列显隐切换后表头与数据行同步增减列且配置持久化生效。

---

### P1-6：浏览器扩展补齐（外挂字幕抓取 + 图片筛选页签 + 私有协议解包）

**目标**
1. **外挂字幕抓取**：
   - 内容脚本依托 [content/constants.js](file:///d:/Code/NxTools.Next-main/browser_extension/nxtools-interceptor/content/constants.js) 已有的 `track[src]` 采集 `<video><track>`（过滤 `kind="metadata"` / `chapters` / 雪碧图缩略图轨道），并在后台 `webRequest` 响应/请求监听中识别页面加载的 `.vtt`、`.srt`、`.ass`、`.ssa`、`.ttml` 外挂字幕文件。
   - 字幕资源归类为 `subtitle`（或在弹窗中与视频关联显示「字幕」芯片/筛选可见），支持单条或随视频一起交给桌面端下载（附带正确 Cookie/Referer）。
2. **图片筛选页签**：
   - `popup.html` 筛选栏（当前为 `全部 / 流媒体 / 视频 / 音频 / 文件`）新增独立「图片」（`image`）筛选按钮，过滤展示页面已嗅探到的 `img[src]`、`srcset`、Blob 图片及按需采集的 CSS `backgroundImage`，配合已有缩略图预览与批量发送。
3. **私有协议链接解包**：
   - 支持将 `thunder://`（Base64 解码后剥离首尾 `AA` / `ZZ`）、`flashget://`（剥离 `&...` 后 Base64 解码并剥离首尾 `[FLASHGET]`）、`qqdl://`（Base64 解码）解包为标准 `http://` / `https://` URL。
   - 在扩展链接采集（`bg/link-collection.js`）、右键「用 NxTools 下载链接」以及桌面端新建下载/剪贴板预填（`rust/apps/nxtools-desktop/src/downloads/clipboard_prefill.rs`）双向支持解包，只接受解包后合法的 `http(s)://` URL，拒绝 `javascript:` / `file:` / 非法协议。

**代码落点**
- `browser_extension/nxtools-interceptor/content/constants.js`、`content/runtime.js`、`content-script.js`（注意 `content-script.js <= 1600` 行、`content/*.js <= 400` 行限制，新逻辑优先放入 `content/runtime.js` 或新模块并在 `manifest.json` / 测试中同步登记）。
- `browser_extension/nxtools-interceptor/bg/capture.js`、`bg/link-collection.js`、`bg/context-menu.js`、`capture-policy.js`。
- `browser_extension/nxtools-interceptor/popup.html`、`popup/dom.js`、`popup/render.js`、`popup/actions.js`（确保 `popup.css` 无裸色值、`getElementById` 全匹配、`tests/popup-fixture.js` 同步新增按钮节点）。
- `rust/apps/nxtools-desktop/src/downloads/clipboard_prefill.rs`：补充 `decode_legacy_download_scheme(raw: &str) -> Option<String>` 供桌面端剪贴板/新建下载粘贴复用。

**关键不变式**
- 外挂字幕与图片严格遵守现有 `cookieStoreId` / 隐私窗口隔离与秘密脱敏契约（不在 popup 或持久化缓存中暴露 Cookie/Authorization）。
- 私有协议解包必须做严格 Base64 容错 + UTF-8 校验 + `http/https` scheme 白名单校验，绝不把任意解码字节透传给引擎。

**必过测试**
- Node 扩展测试全量通过（`Get-ChildItem browser_extension/nxtools-interceptor/tests -Recurse -Filter '*.test.js'` -> `node --test`），新增：
  - 外挂字幕 `<track>` + `.vtt/.srt/.ass/.ttml` 捕获及缩略图轨道排除测试；
  - 弹窗 `image` 筛选页签过滤与契约测试；
  - `thunder://`、`flashget://`、`qqdl://` 正常解包与恶意 scheme（如解包出 `javascript:` / `file://`）拒绝测试。
- Rust `clipboard_prefill` 单元测试覆盖上述 3 种私有协议解包与拒绝用例。

---

### P1-7：远程 ZIP 按 HTTP Range 局部预览并只下载其中文件（对标 MDM `#1775`）

**目标**
- 针对支持 HTTP `Range` 的远程 `.zip` 链接，在不下载整个压缩包的情况下：
  1. 仅用 1–2 次尾部 Range 请求读取 EOCD（含 ZIP64 EOCD）与 Central Directory，解析出压缩包内文件列表（路径、压缩前/后大小、压缩方式、是否加密、本地头偏移）。
  2. 在新建下载确认窗口（探测发现是 `.zip` 且支持 Range 时提供「预览压缩包内文件…」入口）展示有界文件树/列表供用户勾选部分文件。
  3. 确认后仅按勾选成员的 Local File Header + 压缩数据区偏移发起 Range 请求，支持 `Stored (0)` 与 `Deflate (8)`（复用工作区已有 `flate2` `zlib-rs`），流式解压写入目标目录并校验 CRC-32（加密成员或不支持压缩算法给出明确提示，不静默产出坏文件）。

**代码落点**
- `rust/crates/nxtools-download/src/remote_zip.rs`（新模块，导出必要 DTO 与方法）：
  - `RemoteZipPreview` / `RemoteZipEntry`（严格有界：最大 EOCD 搜索窗口 `66 KiB`、最大 Central Directory `16 MiB`、最大条目数如 `10_000`、防 Zip-Slip 路径穿越清洗、防 zip bomb 校验声明解压大小与实际流式字节一致）。
  - `HttpDownloadClient::probe_remote_zip(&self, request, probe)`：利用 `probe.total_bytes` + `probe.supports_ranges` + `If-Range` 校验资源一致性后拉取尾部索引。
  - `HttpDownloadClient::extract_remote_zip_entries(...)`：针对所选条目按精确字节范围拉取并流式解压（`Stored` / `Deflate`）+ CRC-32 验证 + 原子落盘（临时文件完成后重命名）+ 进度与暂停/取消信号响应。
- `rust/crates/nxtools-download/src/message.rs` & `engine/`：
  - 暴露只读探测命令（`ProbeRemoteZip`）与选择性下载提交/执行路径（或复用 `DownloadRequest` 可选扩展字段 `#[serde(default, skip_serializing_if = "Option::is_none")] pub remote_zip_entries: Option<Vec<String>>`），保持普通下载零额外开销。
- `rust/apps/nxtools-desktop/src/downloads/new_download_view.rs`：
  - 当已确认探测结果为 `.zip` 且 `probe.supports_ranges && probe.total_bytes.is_some()` 时，展示官方 `Button`「预览包内文件…」，弹出有界官方 `Dialog` 列出成员（带搜索框、全选/反选、已选体积合计），提交后走选择性远端 ZIP 提取流程。

**关键不变式**
- **安全性**：严格拒绝 `..`、绝对路径、驱动器号、非法 Windows 文件名（Zip-Slip 防护）；校验 CRC-32 与声明未压缩大小，流式输出超过声明大小立即中止并清理临时文件。
- **一致性**：所有 Range 请求必须携带探测阶段的 `If-Range`（ETag / Last-Modified），远端 ZIP 中途变化时返回 `FileChanged` 而不是写入错位损坏数据。
- **不破坏普通下载**：未点击预览/未勾选部分文件时，`.zip` 仍按普通高速多线程直链下载，零额外网络请求。

**必过测试**
- `nxtools-download` 集成测试（本地真实 HTTP Range 测试服务器托管真实生成的含 Stored + Deflate + 多目录 + ZIP64 + 加密条目的 `.zip`）：
  - 仅发送尾部 Range 请求即可列出全部条目（断言服务端收到的总请求字节远小于整个 ZIP 体积）。
  - 勾选 1–2 个成员下载后内容与原文件逐字节一致且 CRC-32 校验通过。
  - 篡改 CRC / 远端 ETag 变化 / 含 `../evil.txt` 路径穿越条目 / 非 Range 服务器 / 加密条目均被清晰拒绝且不落盘污染目标目录。
- `nxtools-desktop`：确认 `.zip` 且支持 Range 时显示「预览包内文件…」入口，普通非 ZIP 或不支持 Range 时不显示。

---

## 四、明确范围外（请勿自行扩充）

以下能力已明确暂不跟进，执行 P1 期间不要引入：
- BitTorrent / 磁力链客户端
- 内嵌 `yt-dlp` 或站点专属爬虫适配
- Android / macOS / Linux 跨端适配、跨设备互传、二维码扫链
- 单任务多镜像源（Mirrors）
- aria2 RPC / Click'n'Load / 本地开放 HTTP API Key 服务
- 浏览器 TLS 指纹伪造引擎 / 复古皮肤系统

---

## 五、全量验收命令清单（串行执行）

```powershell
# 1. Rust 环境（每条 Cargo 命令均须携带，禁止并发）
$env:CARGO_BUILD_JOBS='1'; $env:CARGO_INCREMENTAL='0'; $env:RUSTFLAGS='-C codegen-units=256'

# 2. 核心与网络/协议/下载/IPC 单元测试与合同测试
cargo test -p nxtools-core
cargo test -p nxtools-network
cargo test -p nxtools-protocol
cargo test -p nxtools-download --test http_client_contract --test b4_paused_url_contract --test message_contract
cargo test -p nxtools-download --lib
cargo test -p nxtools-download-ipc

# 3. 桌面端编译与针对性回归（要求零编译警告）
cargo test -p nxtools-desktop --bin nxtools-desktop p1_
cargo test -p nxtools-desktop --bin nxtools-desktop p0_
cargo test -p nxtools-desktop --bin nxtools-desktop notifications::

# 4. C# PlatformHost 测试（确保 .cs 均为 CRLF）
dotnet run --project csharp/NxTools.PlatformHost.Tests -- --fixtures "tray" "notification window" "desktop management drag" "fullscreen"

# 5. 浏览器扩展测试
$extensionTests = (Get-ChildItem browser_extension/nxtools-interceptor/tests -Recurse -Filter '*.test.js').FullName
node --test $extensionTests

# 6. 架构契约检查
python tests/architecture/spec-contracts.py
python tests/architecture/gpui-release-contracts.py
python tests/architecture/gpui-component-catalog.py
python tests/architecture/markdown-editor-contracts.py
```
