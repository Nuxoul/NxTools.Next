# Desktop management verification

## Outcome
Desktop management is connected to Other Tools with multiple named, directory-backed edge baskets. Rust owns durable metadata, directory snapshots and placement; GPUI owns the retained official-component drawers; PlatformHost owns native file movement, OLE, monitor facts and window effects.

Multi-display placement uses stable device names, per-display device-pixel work areas/DPI and normalized anchors. A missing preferred display gets a temporary primary fallback; reconnect restores the saved binding. Cancellation after a topology change recomputes current geometry without persisting the fallback. Collapsed clients equal their visible tabs; expanded clients stay inside their own work area, including shared seams.

Content remains ordinary user-owned files outside software storage, using short 8-character lowercase hex GUID folder names decoupled from UI display names. Disable, exit, unregister and software-data migration preserve it. Removal is empty-only; restoring and removing a nonempty basket moves each item back to its recorded original parent folder (falling back to Desktop when missing or unrecorded) across sequential native Shell batches and removes metadata only after all batches complete and the directory is confirmed empty.

Explicit creation atomically persists an enabled basket and publishes its same-name collapsed edge tab through the native policy/client/material/frame/reveal barrier. Existing disabled baskets expose 显示标签. Failed creation preserves disabled state and removes only its newly created empty directory; failed presentation can be explicitly retried.

收纳筐内嵌设置面板支持独立面板宽高（`±40 px`步进）、占位大小（小`72×68` / 中`92×84` / 大`116×104` DIP）、自动适配行列（默认开启，宽面板自动增加列数并保持居中紧凑格子，关闭时保留1–8列×1–8行手动配置）、停靠边缘、背景不透明度与自动收回行为持久化。Wheel, Small compact Pagination and keyboard navigation share one page owner; finite 180ms horizontal transitions follow reduced-motion policy. Selection and native file vectors retain full path identity across pages; outgoing pages are passive and icon demand follows the current page.

## Executed verification
| Owner | Command / selection | Result |
| --- | --- | --- |
| Desktop | `cargo test -p nxtools-desktop --bin nxtools-desktop desktop_management -- --test-threads=1` | 82 passed, 0 failed, 0 ignored |
| Desktop layout | `cargo test -p nxtools-desktop --bin nxtools-desktop rem_tests -- --test-threads=1` | 84 passed, 0 failed, 0 ignored |
| Core | `cargo test -p nxtools-core --test desktop_management -- --test-threads=1` | 14 passed, 0 failed |
| Protocol | `cargo test -p nxtools-protocol desktop_management -- --test-threads=1` (unchanged since Release 128) | 12 passed, 0 failed |
| IPC | `human_shell_commands` filter (unchanged since Release 128) | 2 lifecycle tests passed |
| PlatformHost | `desktop management` reviewed Fixture selection (unchanged since Release 128) | 31 passed, 0 skipped, 1 isolated-desktop failure (`ReadOnlyEnvironmentQuery` `GetCursorPos` access denied in non-interactive `exebox` desktop) |
| Native drag compatibility | `native file drag` reviewed Fixture selection (unchanged since Release 128) | 6 selected, 6 passed, 0 skipped, 0 failed |
| C# compilation | PlatformHost & PlatformHost.Tests (unchanged desktop management contract since Release 128) | 0 warnings, 0 errors |
| Rust lint | `cargo clippy -p nxtools-core -p nxtools-desktop --bin nxtools-desktop --tests -- -D warnings` | Passed (0 warnings) |
| Source contracts | `spec-contracts.py`, `gpui-release-contracts.py`, `markdown-editor-contracts.py`, `desktop-material-backgrounds.py`, `product-version.tests.py` | Passed |
| Scoped formatting/diff | Task-owned Rust `rustfmt --edition 2024` and `git diff --check` | Passed |
| Signed Release package | Sequence 130 (`268f1014-427d-481b-adeb-fd0c679009b8`), `-SkipVerification`, `PACKAGING.md` §6 independent finalization | RSA3072-PSS/SHA256 verified, 109/109 manifest members, 5/5 Rust outputs, 96/96 extension files, 8 third-party archive worker files; local installation not executed (installed workstation remains at sequence 129) |

Rust verification uses one Cargo process with `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0` and `RUSTFLAGS=-C codegen-units=256`.

Release 130 storage, UX, alignment and restore improvements (on top of Release 129):
- **Short unique GUID folder decoupling**: `storage.rs` allocates 8-character lowercase hex GUID directories independent of display names; display names allow characters like `/` and `:`, and renaming only updates metadata without renaming directories.
- **Directory open fix (`ShellOpenAction::Open`)**: `management.rs::open_directory` uses `ShellOpenAction::Open` (`UseShellExecute = true`) instead of `OpenInExplorer`, resolving third-party file manager (`E_NOINTERFACE`) failures.
- **Redesigned Desktop Management window**: Enlarged to `560×460` resizable (`min 460×360`) in `main_window/tools_page.rs`, with a compact header bar (`存储目录` + `新建收纳筐`), single-row basket cards displaying human-readable screen/edge labels (`主屏 · 顶部停靠`) and `展开` / `打开目录` / official `PopupMenu` (`更多`) actions, and removed the duplicate standalone `大小与布局` dialog.
- **Collapsed edge-tab tooltip removal & in-panel panel sizing**: Removed the clipped `.tooltip` on `desktop-drawer-tab` while preserving `.accessibility_label`, and moved `面板宽度` / `面板高度` (`±40 px` steppers) into each drawer's in-panel Settings view (`view/settings_panel.rs`).
- **Centered grids in drawers and Other Tools**: Centered the tile grid block and short tile labels (`.max_w_full().text_center().truncate()`) in `view/pages.rs` & `view.rs`, and centered `tools-grid` inside `tools-content` in `main_window/tools_page.rs`.
- **Per-item original-folder restore on basket deletion**: Added backward-compatible `item_origins: BTreeMap<String, PathBuf>` on `DesktopBasket`, recording original parent directories on move-in and preserving external origins across basket-to-basket transfers. Removing a nonempty basket restores items in sequential native Shell batches grouped by original directory (falling back to Desktop if the original directory no longer exists or is unrecorded), aborting safely without removing metadata on any non-`Moved` batch outcome.

Current evidence logs: packaging evidence `.diagnostics/packaging/20261130-190324-7c467d7a/`.

## Acceptance coverage
| PRD criterion | Executable evidence |
| --- | --- |
| AC1 | Core stable-ID changed-leaf persistence, stale/conflict preservation, tile-size/preference/`item_origins` serde defaults/validation, application creation/order and placement-save tests |
| AC2 | 18 pure placement cases plus production four-edge view geometry and exact native client/material/frame/reveal lifecycle |
| AC3 | Surrounding-display snap, mixed-DPI geometry, fallback/reconnect, one-save/duplicate/cancel and topology-during-gesture cancellation cases |
| AC4 | Actual no-UI IFileOperation fixtures move owned ordinary files, opaque shortcuts and complete nonempty folders; protocol and COM fixtures retain vectors |
| AC5 | Original Shell open/icon adapter (`ShellOpenAction::Open` compatibility), same-basket metadata order, exactly-once basket transfer preserving original external directory, native Move/Copy data-object cases and drawer open-completion auto-collapse tests |
| AC6 | Released ExternalPaths resize/window-transition probes, production offer-exit/cancel cleanup, held-pointer enqueue, deferred adoption, outside-click dismissal and current terminal identity |
| AC7 | Empty-only removal, failed commit, per-item multi-batch original-folder restore with Desktop fallback, partial-restore abort, unregister retention, disable/disconnect and stale-listing cases |
| AC8 | Actual same-volume Shell conflicts/held-file partial/cancel-after-commit/late-collision cases; retained native cancellation and drainage |
| AC9 | Exact client/DPI/visibility readback, one serialized multi-window apply slot, real test-window frame/focus/keyboard paging and original command-reader responsiveness |
| AC10 | Fresh direct-child refresh, distinct read error, external-content software-data migration retention and original download COPY compatibility |
| Named-tab creation | Default-disabled Create allocates a short unique GUID directory, commits enabled state and completes native preparation to a visible collapsed tab; failed commit leaves no basket/surface/content directory; explicit failed preparation retries |
| Panel size, grid & in-panel settings | In-panel `面板宽度`/`面板高度` steppers, Settings `ToggleGroup`/`Switch` persistence, centered compact auto-grid flow, centered Other Tools grid (`rem_tests`), pinned footer visibility and legacy 3×2 defaults/changed-leaf merge |
| Horizontal pages | Actual wheel burst/clamp/partial-page and bounds tests, official Pagination buttons, cross-page Ctrl/Shift/keyboard selection, full native selection vector, passive outgoing page, finite/cancelled/reduced motion and later-page icon demand |

IPC retains native move, tab-move and exact client-bounds requests until actual return or disconnect. A machine deadline cannot release the native geometry slot. Queries/cancel receipts keep their original finite policy; no native operation is replayed on reconnect.

Diagnostics use the same operation/preparation correlation through Rust and IPC into the owning native boundary. Production events record admission, start, terminal outcome, elapsed time and native codes without file payloads. Progress/topology publication is coalesced; no pointer/frame/byte-tick logging or DEBUG probes remain in this feature.

## Use
- Open 其他工具 → 桌面管理 → 管理. Manage alone does not enable desktop presentation.
- 新建收纳筐 creates a named basket backed by a short unique GUID folder under the resolved Documents `NxTools\Baskets` root (or an explicitly chosen independent directory), saves enabled state and shows its same-name edge tab. Renaming changes only the display name. Desktop presentation is toggled via the top-level 启用桌面管理 switch.
- Click the edge tab to expand (or drag external files onto a collapsed tab). Clicking outside an unpinned drawer or double-clicking/opening an item inside automatically retracts the drawer once complete. Pin retains an expanded basket across outside clicks, item opens, and switching to another basket.
- Click the gear icon (`收纳筐设置`) in any expanded drawer header to adjust panel width/height (`±40 px`), tile footprint (`小/中/大`), auto-fit grid vs manual columns/rows, docked edge, background opacity, outside-click auto-collapse, open-completion auto-collapse, or reset panel size to `360×320`. Drag the tab or panel title to another edge/display, and drag any interior edge or corner of an expanded panel to resize it live.
- Drop shortcuts, files, selections or whole folders to move originals into the directory while recording each item's original parent directory. Use Ctrl/Shift selection and native drag-out for reorder, transfer or an external destination.
- Use the wheel or page buttons to slide horizontally; the page footer shows current/total pages when entries span multiple pages.
- Inside an expanded drawer, arrows/Home/End reveal the cursor page, PageUp/PageDown change pages, Ctrl+A selects all, Enter opens and scoped Escape closes settings first or collapses the drawer. Official action Buttons retain their own Enter/Space activation. Explicit collapse returns focus to the initiating window.
- Refresh/reopen reconciles real directory entries. Open Directory remains available while disabled. Nonempty removal offers 还原文件并移除… (restoring each item to its recorded original directory, or Desktop if unavailable) or 取消登记（保留目录）….

## Limitations and remaining acceptance
| Item | Status / prerequisite |
| --- | --- |
| Physical Explorer/system OLE gesture routing, default Move versus explicit Copy and capture/Escape behavior | NOT_RUN; requires separately authorized disposable Desktop/Explorer fixtures |
| Physical 100/125/150% and mixed-DPI moves, taskbar work-area changes, adjoining-screen click-through, unplug/reconnect and foreground HWND during hover | NOT_RUN; requires the actual devices and native-interaction authorization |
| Actual cross-volume Shell move | NOT_RUN; no second authorized owned volume root supplied |
| Actual GPUI Light/Dark/constrained screenshots and user visual acceptance | NOT_RUN; isolated component layout/focus tests are not visual acceptance |
| Release/package/install/uninstall/service acceptance | PARTIAL; formal Release 130 signed package built and independently verified (`268f1014-427d-481b-adeb-fd0c679009b8`, 109 manifest members); Release 130 installation, interactive desktop launch, user visual acceptance, uninstall and indexer idle-CPU acceptance remain NOT_RUN (workstation currently still has Release 129 installed) |

The released incoming external-drop transport displays a COPY cursor; the target explicitly says 移入 and performs an actual Shell move. It never requests a second source deletion. External filesystem changes require Refresh/reopen; continuous watching is not enabled. Current-page Shell icons use bounded pending/cache state; official file/folder fallback icons remain available while extraction is pending or unavailable.
