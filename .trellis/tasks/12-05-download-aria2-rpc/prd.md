# 任务书：aria2 JSON-RPC 2.0 本地兼容接口

> 目标：在 `NxTools.Next` 现有 `DownloadEngine` 之上增加一层**默认关闭、仅监听本机回环、强制 `token:` 密钥鉴权**的薄 aria2 JSON-RPC 2.0 适配层，让油猴（Tampermonkey）网盘直链脚本、Aria2 推送扩展与 AriaNg 无需修改代码即可直接推送并查看下载任务。

---

## 一、开工前必读与硬性约束

1. 先读 `AGENTS.md`、`.trellis/spec/index.md`、`.trellis/spec/shared/ui-component-selection.md`、`.trellis/spec/nxtools-download/backend/index.md`、`docs/reference-code/gpui-kit-component-table.md` 与 `docs/reference-code/gpui-kit-0120.md`。
2. **零新增第三方 Web 框架依赖**：工作区已有 `tokio`（`net` / `io-util` / `sync` / `time` / `rt`）、`serde_json`、`uuid`、`url`、`sha2`，不要引入 `axum`、`hyper` 或 `tokio-tungstenite`；直接在 `tokio::net::TcpListener` 上实现简洁有界的 HTTP/1.1 + RFC 6455 WebSocket（内置 ~50 行纯 Rust SHA-1 用于 WS 握手，全程禁止 `unsafe_code`）。
3. **单一引擎权威**：aria2 RPC 只是外部入口适配层，**不得复制下载状态、不得直接写 SQLite 或磁盘**，所有读写必须走 `DownloadEngine`（与桌面 UI、CLI、浏览器扩展共享同一份任务、队列、分类、限速、任务窗与全屏静默机制）。
4. **Windows 编译约束**：
   - 每条 Cargo 命令必须显式设置：
     `$env:CARGO_BUILD_JOBS='1'; $env:CARGO_INCREMENTAL='0'; $env:RUSTFLAGS='-C codegen-units=256'`
   - 严禁并发运行多个 Cargo 构建/测试进程。
   - 若另一个会话正在开发 P1，请等 P1 完成后再在干净状态开工。
5. **交付边界**：未收到用户明确指令前，不打包、不 `git push`。

---

## 二、安全与产品边界（不可妥协）

| 约束项 | 规格 |
| --- | --- |
| 默认开关 | **默认关闭（`enabled = false`）**，由用户在下载设置中手动开启，绝不静默占用端口。 |
| 监听地址 | **严格绑定 `127.0.0.1:<port>`**（拒绝非 loopback 来源连接），不开放局域网或 `0.0.0.0`。 |
| 端口配置 | 默认 `6800`，允许配置 `1024..=65535`（防止与本机已装 Motrix / aria2c 冲突）；绑定失败时在设置页显示明确提示（「端口 6800 已被其他程序占用」），不影响主程序正常启动。 |
| 强制密钥 | **必须校验 `token:<secret>`**（恒定时间字节比较），禁止空密钥启动；首次启用若 `secret` 为空则自动生成高熵随机密钥（至少 24 字符安全字母数字）。 |
| CORS 策略 | **默认关闭 `Access-Control-Allow-Origin: *`**（油猴 `GM_xmlhttpRequest` 不受浏览器 CORS 限制，无需开放全网跨域）。仅当用户显式勾选「允许网页前端跨域访问（如 AriaNg）」时才返回 CORS 响应头与 `OPTIONS` 预检。 |
| 请求与连接预算 | HTTP Header 上限 `16 KiB`、单次请求体 / WS 帧上限 `256 KiB`、`system.multicall` 单批最多 `64` 条子调用、并发连接上限 `16`、单请求读超时 `10 s`。 |
| 协议与路径安全 | 仅接受 `http://` / `https://` URI（拒绝 `file://`、`ftp://`、`magnet:` 等）；`dir` 必须为有效绝对目录路径；`out` 必须通过安全文件名校验（或安全相对子路径，严禁 `..`、驱动器号、空字节与 Windows 保留设备名）。 |
| 日志隐私 | 日志仅记录 `correlation_id`、RPC `method`、鉴权成败、HTTP/WS 状态码、错误码与耗时；**严禁记录 `secret` / `token`、URL、Cookie、Authorization、Referer、自定义 Header 或本地路径**。 |

---

## 三、分层设计与代码落点

### 1. 配置层：`rust/crates/nxtools-core/src/lib.rs`

在 `DownloadSettings` 下新增字段（带 `#[serde(default)]`，保证旧 `config.json` 无损加载）：

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadAria2RpcSettings {
    pub enabled: bool,
    pub port: u16,              // 默认 6800，范围 1024..=65535
    pub secret: String,         // 默认空；开启时必须非空（长度 8..=128，禁止空白/控制字符）
    pub allow_origin_all: bool, // 默认 false（对应 aria2 --rpc-allow-origin-all）
}
```

- 在 `DownloadSettings::validate()` 中校验：当 `aria2_rpc.enabled == true` 时，`port >= 1024` 且 `secret` 合法非空；关闭时允许 `secret` 为空。
- 提供纯函数生成高熵随机密钥（例如 32 位十六进制 / Base62，复用 `uuid::Uuid::new_v4()` 组合或操作系统随机源，零新依赖）。

### 2. 服务端与协议适配层：`rust/crates/nxtools-download-ipc/src/aria2_rpc/`

建议放在 `nxtools-download-ipc` 下作为独立子模块（该 crate 已依赖 `nxtools-download`、`tokio`、`serde_json`、`url`、`uuid`、`tracing`，无需修改 workspace member 列表）：

- `mod.rs`：对外暴露 `Aria2RpcServerHandle`（`start(engine, default_directory, settings)`、`reconfigure(settings)`、`status()`、`stop()`），以及 `Aria2RpcRuntimeStatus { Stopped, Listening { port }, Failed { reason } }`。
- `transport.rs`：
  - 基于 `tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))`；
  - 路由仅接受 `/jsonrpc`（其余路径返回 `404`）：
    - `POST /jsonrpc`：解析单条 JSON-RPC 对象或 JSON 数组批量请求；
    - `GET /jsonrpc?method=...&id=...&params=<base64>`：兼容旧客户端/脚本的 GET 调用（注意正确处理 URL-safe / 标准 Base64 及 URL-encoded 参数）；
    - `OPTIONS /jsonrpc`：仅当 `allow_origin_all == true` 返回 `204` + `Access-Control-Allow-Origin: *`、`Access-Control-Allow-Methods: POST, GET, OPTIONS`、`Access-Control-Allow-Headers: Content-Type`，否则返回 `403`；
    - `GET /jsonrpc` 带 `Upgrade: websocket` + `Sec-WebSocket-Key`：完成 RFC 6455 握手，支持接收 JSON-RPC 文本帧、处理 `Ping`/`Pong`/`Close`，并订阅 `DownloadEngine` 事件流向已鉴权（或同连接首个有效带 token 请求通过后）的 WS 客户端推送通知：
      - `aria2.onDownloadStart`
      - `aria2.onDownloadPause`
      - `aria2.onDownloadStop`
      - `aria2.onDownloadComplete`
      - `aria2.onDownloadError`
- `rpc.rs`：JSON-RPC 2.0 帧编解码、常量时间 `token:<secret>` 校验（首参数剥离，兼容 `system.multicall` 内子调用带或不带 token，按 aria2 规则校验）、标准错误码（`-32700` Parse Error、`-32600` Invalid Request、`-32601` Method Not Found、`-32602` Invalid Params、`1` Unauthorized / Engine Rejected）。
- `mapping.rs`：GID、选项与状态双向映射：
  - **GID 编码**：使用 `DownloadTaskId` 的 **32 位小写无连字符 UUID hex**（`task_id.as_uuid().simple().to_string()`），解析时忽略大小写并还原为 `DownloadTaskId`，天然全局唯一且无状态。
  - **支持的方法清单（18 个 + `system.multicall`）**：
    - 写操作：
      - `aria2.addUri`：取 `uris` 中首个合法 `http(s)://` URL（忽略空项，全非法则拒绝），映射选项后调用 `DownloadEngine` 入队/启动，返回 `gid`。
      - `aria2.pause` / `aria2.forcePause`：暂停指定任务，返回 `gid`。
      - `aria2.pauseAll` / `aria2.forcePauseAll`：暂停全部活跃/等待任务，返回 `"OK"`。
      - `aria2.unpause`：恢复指定已暂停/等待任务，返回 `gid`。
      - `aria2.unpauseAll`：恢复全部已暂停任务，返回 `"OK"`。
      - `aria2.remove` / `aria2.forceRemove`：取消并移除活跃/等待/暂停任务，返回 `gid`。
      - `aria2.removeDownloadResult`：从列表移除终态任务（不删本地文件），返回 `"OK"`。
      - `aria2.purgeDownloadResult`：清理全部终态任务记录（不删本地文件），返回 `"OK"`。
      - `aria2.changeGlobalOption`：支持 `max-overall-download-limit`（同步 `DownloadEngine` 全局限速，`0` 为不限速），返回 `"OK"`。
    - 读操作：
      - `aria2.getVersion`：返回 `version`（如 `"1.37.0"` 兼容字段，防止脚本做版本号判断报错，同时在 `enabledFeatures` 仅声明 `["HTTPS", "Async DNS"]`，不虚报 `BitTorrent` / `Metalink`）。
      - `aria2.getGlobalStat`：返回 `downloadSpeed`、`uploadSpeed: "0"`、`numActive`、`numWaiting`、`numStopped`、`numStoppedTotal`（按 aria2 规范全部为十进制字符串）。
      - `aria2.tellStatus`：按 `gid` 返回状态对象（支持可选 `keys` 字段过滤，字段含 `gid`、`status`、`totalLength`、`completedLength`、`uploadLength: "0"`、`downloadSpeed`、`uploadSpeed: "0"`、`connections`、`dir`、`files`（含 `path`、`length`、`completedLength`、`selected: "true"`、`uris`）、`errorCode`、`errorMessage`）。
      - `aria2.tellActive`、`aria2.tellWaiting(offset, num, [keys])`、`aria2.tellStopped(offset, num, [keys])`：支持分页（含 aria2 常见的负 `offset` 倒序语义）与 `keys` 过滤。
      - `aria2.getOption` / `aria2.getGlobalOption`：返回常用映射字段（`dir`、`out`、`split`、`max-connection-per-server`、`max-overall-download-limit`）。
    - 批量与显式拒绝：
      - `system.multicall`：顺序执行子调用（上限 64 条），单条结果按 JSON-RPC 规范包装为 `[result]` 或 `{ code, message }`。
      - `system.listMethods`：返回已实现方法列表。
      - `aria2.addTorrent` / `aria2.addMetalink`：明确返回不支持错误（`"BitTorrent / Metalink is not supported by NxTools"`）。
  - **`aria2.addUri` 选项映射**：
    - `dir` -> `save_directory`（`save_directory_explicit = true`；缺省回退默认保存目录）
    - `out` -> `file_name`（通过 `is_safe_windows_file_name` 校验；若包含合法相对子目录则安全拼接到 `save_directory` 并严格拦截 `..`/绝对路径）
    - `header`（支持 `Vec<String>` 或单个 `String`，每行 `Name: Value`）：
      - `Cookie` -> `request.cookie`
      - `Referer` -> `request.referrer`
      - 其余合法非保留头 -> `request.headers`（复用 `is_download_transport_owned_header` 过滤 `Host`/`Range`/`Content-Length` 等）
    - `referer` -> `request.referrer`（若 `header` 未设）
    - `user-agent` -> 追加为 `User-Agent` Header（若 `header` 未设）
    - `split` / `max-connection-per-server` -> `connection_limit`（clamp 到 `1..=64`）
    - `max-download-limit` -> `speed_limit_bytes_per_second`（支持纯字节、`K`/`KiB`、`M`/`MiB` 解析，`0` 为不限）
    - `pause` -> `"true"` 时以 `DownloadSubmitMode::QueueOnly`（保持暂停或仅入队），否则 `DownloadSubmitMode::StartNow`

### 3. 桌面端接入与设置 UI：`rust/apps/nxtools-desktop/src/downloads.rs` & `settings_view.rs`

- **生命周期（`downloads.rs`）**：
  - `DownloadApplication` 持有 `aria2_rpc: Option<Aria2RpcServerHandle>` 及当前运行态快照 `aria2_rpc_status`。
  - 启动时若 `config.download.aria2_rpc.enabled` 为真，后台拉起监听；配置保存变更时热重启/停用监听（端口/密钥/CORS/开关变化时先干净关闭旧监听器再绑定新配置，避免自冲突）。
  - 桌面端退出（`shutdown` / `Drop`）时先显式关闭监听器并排空连接。
  - 若 `addUri` 通过 RPC 新增了正在下载的任务，按既有 `show_progress_window` 及全屏静默规则统一处理（由现有 `DownloadEngine` 事件流自然驱动，无需另写一套弹窗逻辑）。
- **设置页面（`settings_view.rs`）**：
  - 在 `DownloadSettingsPage::Request`（「请求」页签，与「浏览器扩展」同页）新增官方 `SettingGroup`：「aria2 RPC 兼容接口」，全部使用官方 `gpui_kit 0.12.0` 控件：
    - 开关（`Switch`）：「启用本地 aria2 RPC 接口（油猴脚本 / AriaNg）」（副标题注明仅监听 `127.0.0.1`）
    - 运行状态行：展示「未启用」/「监听中：`http://127.0.0.1:6800/jsonrpc`」/ 失败原因（如端口占用）+ 一键复制 RPC 地址按钮
    - 端口输入（`Input`）：`1024–65535`
    - 密钥行（`Input` 掩码显示或只读展示 + 「重新生成」`Button` + 「复制密钥」`Button`）
    - 开关（`Switch`）：「允许网页前端跨域访问（AriaNg）」（默认关闭，附简短安全提示）
  - 遵守既有设置草稿生命周期（未点击应用不生效、取消丢弃、校验失败提示且保留草稿）。

---

## 四、回归测试清单

1. **`nxtools-core` 单元测试**：
   - 旧版无 `aria2_rpc` 字段的 `config.json` 反序列化默认关闭且 `port == 6800`、`allow_origin_all == false`。
   - 启用态空密钥、非法端口（`< 1024`）、含控制字符密钥均被 `validate()` 拒绝。
2. **`nxtools-download-ipc` aria2 RPC 集成测试**（绑定 `127.0.0.1:0` + 内存 `DownloadEngine` + 本地测试 HTTP 文件服务器）：
   - **鉴权与安全**：缺少 token / 错误 token 返回未授权错误；默认关闭 `allow_origin_all` 时 `OPTIONS` 返回 `403` 且响应无 `Access-Control-Allow-Origin`；开启后返回正确 CORS 头；超 `256 KiB` 请求体被拒绝；`file://`、`../evil.bin`、`addTorrent` 均被拒绝。
   - **核心 RPC 端到端闭环**：模拟油猴脚本发送 `POST /jsonrpc` 的 `aria2.addUri`（带 `dir`、`out`、`header` 含 `Cookie` + `User-Agent`、`referer`、`split`、`max-download-limit`），验证任务在 `DownloadEngine` 中真实下载完成，且 `tellStatus` / `tellActive` / `tellStopped` / `getGlobalStat` 返回字段与字节数一致。
   - **控制与批量**：验证 `pause` / `unpause` / `remove` / `removeDownloadResult` / `changeGlobalOption` / `GET /jsonrpc`（Base64 参数）与 `system.multicall`。
   - **WebSocket**：建立 RFC 6455 WS 连接，发送 `aria2.addUri` 与 `aria2.getVersion`，验证收到 JSON-RPC 应答与 `aria2.onDownloadComplete` 推送事件；停服时干净关闭连接并释放端口。
3. **`nxtools-desktop` 回归测试**：
   - 设置页启用 aria2 RPC 时自动生成密钥、保存后实际拉起监听、关闭后释放端口、端口冲突时给出明确错误提示且不崩溃。
   - 验证 `DownloadSettingsView` 窄宽布局下新增控件不裁切、不破坏既有设置测试。

---

## 五、验收命令（串行执行）

```powershell
$env:CARGO_BUILD_JOBS='1'; $env:CARGO_INCREMENTAL='0'; $env:RUSTFLAGS='-C codegen-units=256'

cargo test -p nxtools-core aria2_rpc
cargo test -p nxtools-download-ipc aria2_rpc
cargo test -p nxtools-desktop --bin nxtools-desktop aria2_rpc

python tests/architecture/spec-contracts.py
python tests/architecture/gpui-release-contracts.py
python tests/architecture/gpui-component-catalog.py
```
