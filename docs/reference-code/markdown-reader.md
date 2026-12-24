# Markdown Reader reference

Current framework lookup follows [Kit0.10.0/defaultpre0.3.12](gpui-kit-0100.md): Component `vendor/gpui-component-0100`, Windows `vendor/gpui-pre-windows-0312`. Earlier versioned examples/source lines below are dated evidence, not active pins. Reader layout, source bytes, selection/focus, deferred owners and native lifecycle remain unchanged; API availability is not adoption or acceptance.

## Behavior source: mdview Pro 2.0.21

Local input: `D:\Program Files (x86)\mdview\mdview.exe`, PE32+ x64, version resource mdview Pro 2.0.21, no CLR directory. Read-only binary inspection identified Rust/Tauri/Wry/WebView2 markers, resources and source-path strings, not reconstructed proprietary source. The local welcome window exposed single-document and multi-tab modes; runtime evidence is limited to that window.

| Surface | Verified evidence and boundary |
| --- | --- |
| Reading and tabs | [Homepage](https://www.mdview.cn/) describes quiet reading, local images, outline jumps and active section, duplicate-open activation and per-tab scroll. Binary strings include `src/server/tabs.rs`, `src/server/filetree.rs`, `src/watcher.rs`, `findbar.prev/next` and `settingsPanel.scReload`. |
| Editing | [Help](https://www.mdview.cn/help/index.html) and [changelog](https://www.mdview.cn/changelog.html) describe F2 in-place editing, F3 synchronized split view and save without losing edit state. NxTools edits through labeled Code/Split modes; Preview remains read-only. No mode shortcuts or implicit saves. |
| Export | Homepage and help describe PDF and single-file HTML with inlined images. Strings include `src/export_pdf.rs`, `PrintToPdf unsuccessful`, and `src/export_html.rs`. [Microsoft PrintToPdfAsync](https://learn.microsoft.com/en-us/dotnet/api/microsoft.web.webview2.core.corewebview2.printtopdfasync) and [Runtime distribution](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution) document an independent Windows adapter route. |
| Versions | Homepage describes local SQLite history, automatic snapshots, naming, comparing two versions and a pre-restore version. Binary strings include `src/history.rs`, `src/server/history.rs` and `src/server/diffview.rs`. Exact transaction, retention and source-save internals are not inspected. |

Legacy `D:\Code\NxTools` reader candidate search covered `Tools`, `Views`, `ViewModels`, `Controls`, `Services`, `README.md` and `NxTools.csproj`. `Views\MainWindow.axaml.cs` and `ViewModels\MainWindowImageViewModel.cs::CopyImagePathAsync` copy Markdown image syntax; they do not open a Markdown document. No independent legacy reader was found in those sources.

## Implementation reference: locked GPUI Kit and NxTools

- Kit 0.8.0 [upstream example](https://github.com/longbridge/gpui-kit/blob/1676826d9d49b90f4d7b6808b69924f58796f6f1/examples/markdown/src/main.rs): `main` → `gpui_component_story::create_new_window` → `Example::view` → `Example::new` creates stable `EditorState`, `TextViewState` and find field. `on_action_open` → `prompt_for_paths` → `read_to_string` → editor state. That example picker is not an NxTools ownership contract. `highlight_matches` and `paint_matches` search committed `rendered_text`, verify exact view revision, set range highlights, and call `reveal_range`. Its rendering uses selectable/scrollable `TextView`, theme style and local image support through Base. Its math plugins and demo data are not reader dependencies.
- Published Base 0.8.0 `text/state.rs` exports `rendered_text`, `set_range_highlights` and `reveal_range`; `text/range_highlight.rs` exports `RenderedText::range_for_source`; `text/text_view.rs::TextView::image_source` supplies a local resolver seam. Component 0.8.0 `text/compat.rs` exposes the styled `TextView` facade; `button/button.rs` exposes `outline`, `Selectable::selected` and `toggled`, the last controlling pressed accessibility metadata only. `toolbar.rs::ToolbarItem::sized` forces `ghost().compact()` on `Button` through sized child adaptation; use direct official outlined buttons in the header.
- NxTools entry: [Tools grid](../../rust/apps/nxtools-desktop/src/main_window/tools_page.rs) → existing catalog cell layout. [Caption helpers](../../rust/apps/nxtools-desktop/src/ui/components/titlebar.rs) keep native drag and window controls separate from document actions. [Owned picker](archive-picker.md#shared-human-selection-contract) traces authenticated source HWND, detached result routing, STA ownership and native modal return. [Unified Markdown editor](markdown-editor.md) records the pinned rich editor and original-byte boundary; [Clipboard edit adapter](../../rust/apps/nxtools-desktop/src/ui/markdown_edit.rs) demonstrates separate original/source/rich baselines, not a file editing owner. The reader must not alter the passive preview authorities.

### Native open selection reference

The shared ordinary-command chain is [`CommandRouter::enqueue`](../../rust/crates/nxtools-ipc/src/lib.rs) (pending command without the machine deadline) → [`PlatformPipeClient.ReadLoopAsync`](../../csharp/NxTools.PlatformHost/Protocol/PlatformPipeClient.cs) (`ValidatePickerPeer` against `GetNamedPipeServerProcessId`) → [`PlatformCommandSequenceDispatcher`](../../csharp/NxTools.PlatformHost/Protocol/PlatformCommandSequenceDispatcher.cs) → [`BoundedStaOperationRunner.TryRun`](../../csharp/NxTools.PlatformHost/Windows/BoundedStaOperationRunner.cs) → [`StaDialogRunner.RunInline`](../../csharp/NxTools.PlatformHost/Windows/StaDialogRunner.cs) → [`PickerOwner.Run`](../../csharp/NxTools.PlatformHost/Windows/PickerOwner.cs) → WinForms `OpenFileDialog.ShowDialog(original owner)`. The file-dialog configuration and modal-return pattern are observable in the [extension manifest picker](../../csharp/NxTools.PlatformHost/Windows/ExtensionManifestPicker.cs); the [archive source-file picker](../../csharp/NxTools.PlatformHost/Windows/ArchiveJobPicker.cs) demonstrates `Multiselect` and complete-vector return. Neither feature owns the Markdown chooser.

Preserve native placement/focus (no explicit activation), the exact HWND/peer before and after modal return, and the owner-loss timer/session close path. The one STA reservation lasts through actual modal exit and cleanup; human selection has no elapsed deadline. Native user Cancel returns an empty selection; owner/session retirement and native failures never publish selected paths. Filter `.md` / `.markdown`, and validate and bound the whole result before publishing rather than returning a prefix.

`pick_markdown_document` returns the existing `platform_command_result` correlated to the request ID. The successful `data` string encodes `{"paths":[...]}` (empty array on user Cancel). Accept at most 32 paths and 128 KiB of aggregate UTF-8 path bytes, leaving space for JSON escaping within the existing 1 MiB frame.

### Native export path

The reader freezes the current source (including a draft) before `pick_markdown_export`. The same authenticated owner and detached modal lane return a plain path or successful empty data on Cancel. Rust writes offline GFM HTML in a sibling staging directory. C# [MarkdownPdfPrinter](../../csharp/NxTools.PlatformHost/Windows/MarkdownPdfPrinter.cs) uses one dedicated STA and WebView2 with no script or network navigation, then returns a separate correlated `print_markdown_pdf` result for the staged PDF. Rust checks the result and publishes on the same filesystem. The selected target is never passed to the renderer. Missing runtime does not affect HTML, reading, editing or history.

### Reader-owned history

SQLite stores exact committed UTF-8 bytes and metadata by canonical document path; consecutive equal bytes are not captured again. `markdown-versions.sqlite3` lives in the existing app-data directory. Keep the latest 32 unnamed versions per document and retain named versions. Restore commits a recoverable before-state before the guarded file replacement. An ordinary save or successful restore reports history recording failure separately from the completed file operation.

## Tool configuration and Explorer reference

- Local registry inspection: merged class `.md` names `MdView`; `MdView\shell\open\command` is the quoted installed `mdview.exe` followed by quoted `%1`. `.markdown` did not have a merged class default at inspection. Both extensions have other Open With candidates. This is read-only registration evidence, not a live double-click or restoration test.
- NxTools current pattern: `tools_page::render_tools` and `floating_assistant_settings::render_card` reuse the 180×160 `ListItem`, shared `tool_status` and Small outlined Configure action. `open_tool_settings_window` reuses the feature window; `feature_settings_window` keeps enablement in its first body row, not in the caption. The Markdown preview's labeled editing buttons are separate document controls.
- Locked Kit Base `tree.rs::TreeState::render` uses `uniform_list`; Component `tree.rs::Tree` uses the caller's `ListItem`. `Reader::render_document` passed the bare wrapping heading via `ListItem.child`, allowing the measured label to outgrow the fixed row. Constrain only the existing outline rows and keep one original Tree/selection/navigation owner.
- [Current Windows association reference](https://learn.microsoft.com/en-us/windows/win32/shell/fa-file-types) documents Open With ProgIDs and Shell association notifications. NxTools' [archive shell reference](archive-shell.md) traces per-user registration and the fixed [Default Apps opener](../../csharp/NxTools.PlatformHost/Windows/DefaultAppsSettingsOpener.cs). Markdown uses system-owned default selection and readback, not archive-specific direct claim logic. Existing archive startup [parser](../../rust/apps/nxtools-desktop/src/archive_launch.rs), [entry point](../../rust/apps/nxtools-desktop/src/main.rs) and [IPC listener handoff](../../rust/crates/nxtools-ipc/src/desktop_archive_intent.rs) show the established quoted-path, cold start, warm forwarding and instance-race boundaries. No legacy NxTools standalone Markdown reader or preference owner was identified.
- Win11's [documented per-user Default Apps link](https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-default-apps-settings) uses the escaped value name from `HKCU\Software\RegisteredApplications`. Markdown's `open_defaults` action opens its registered application page on Windows 11, falling back to the general page for older Windows or missing registration. `opened` is a Settings launch receipt, not a default selection result. On return the reader's settings query projects each effective association separately. The existing Archive Settings action still opens the general page.
- Settings operation feedback follows the [existing notification contract](notifications.md), not reader-local Alerts. `settings.rs::save` completes after Core's section transaction; `association_request` and `platform_notification` match the original command UUID before applying a result. Capture the settings window at the explicit action, retain it through completion, and defer `notifications::current` / `NotificationCenter::push` with an invocation-specific `AppNotification::in_window`. Explicit refresh reports its result; constructor/activation queries remain silent. Keep observed per-extension state on the page. Duplicate or superseded receipts cannot publish, and opening Default Apps never implies a selected default. Existing `ui/mod.rs::set_operation_status_for` and `archive/forms.rs` demonstrate deferred, source-bound ingress; official Kit NotificationList remains the sole presentation/lifetime owner.
- Explorer foreground trace: `main.rs::relaunch_protected_desktop_when_current` preserves the typed arguments and operation ID while handing off to the protected executable. `runtime.rs::forward_running_markdown` forwards through the authenticated listener when an instance exists. `markdown_launch.rs::start` acknowledges `open_external` admission, not an applied window outcome. `tools/markdown_reader/mod.rs::show_window` creates a normal cold window and uses `activate_window` for reuse. Locked `vendor/gpui-pre-windows-039/src/window.rs::activate` detaches restore/focus/foreground work and does not return foreground readback to the reader. These are confirmed gaps in what the program verifies, not a reproduction of the reported foreground failure.

## Winc Markdown presentation reference

Local source snapshot: `D:\Code\Winc-dev`, `VERSION` 0.1.796, Apache-2.0/NOTICE, no Git metadata. Winc uses a native Rust renderer, not HTML/CSS. The reviewed code flow is `crates/winc-app/src/app/preview/markdown.rs` (per-document preview state and preparation) → `crates/winc-preview/src/markdown.rs` (parser and source mapping) → `crates/winc-typeset/src/{lib,block,code,table}.rs` (block rendering) → `crates/winc-app/src/view/preview/markdown.rs::draw` (viewport, hit regions and scroll). `app/preview/images.rs::set_preview_mode` owns transitions; `app/preview/markdown/scroll.rs::sync_markdown_scroll` owns source/preview alignment. The source includes manual Light/Dark Preview/Split screenshot fixtures in `app/snapshot/preview/markdown.rs::shoot_markdown_preview`; they were not run. Winc application pixels are not verified by this source review.

| Verified Winc presentation | Transfer to the NxTools reader |
| --- | --- |
| `app/preview/markdown/laid.rs`: standard/wide width caps 880/1240, full width option; padding 32 at viewport width ≥600 and 20 at narrower widths. `view/preview/markdown.rs::draw` centers the column but keeps text left-aligned. | Keep NxTools' current width preferences and use the standard/wide proportions as presentation targets. Keep one centered body column; use narrower gutters in split mode instead of allocating a fixed sidebar there. |
| `winc-typeset/src/block.rs::heading`: heading scales 2.0, 1.5, 1.25, 1.0, 0.875, 0.85 and 1.25 line-height; a 1-pixel rule follows H1/H2. `winc-typeset/src/lib.rs` assigns larger spacing above headings; quotes use a narrow rail. | Keep Kit TextView and the active NxTools theme. Use the public Base `TextView::style` and `TextViewStyle::with_heading` / `with_paragraph_gap` seams for hierarchy and spacing. Do not introduce a palette or edit the Kit sources. |
| `winc-typeset/src/code.rs::code`: subdued rounded code blocks, mono 0.85× body and 1.45 line-height, wrapping, optional nonselectable line numbers; `view/preview/markdown.rs` provides copy on hover. `winc-typeset/src/table.rs::table`: smaller table text, tinted header, thin horizontal separators, local horizontal overflow. | Adopt the quieter code/table contrast, one shared body edge, language/copy affordances through the existing public `code_block_actions` slot, and a table-local horizontal scroll. Verify width, final column, selection and copying with real Kit layout. |
| `view/preview/markdown.rs::draw_toc`: compact left indicator rail shows the active section by scroll position; the list expands on hover, may be pinned, and falls back to the rail when a pinned column crowds the body. | Keep one reader-owned source mapping and Kit Tree/ListItem. Expand the card from the rail in place, with the official pin Button and a separate keyboard path. A click-toggle Popover would change the pointer lifecycle. |

The presentation reference does not change Other Tools configuration, Windows file association, tab identity, draft or editor ownership, HTML/PDF export, or version history. Winc’s math, Mermaid, editor and rendering backends are not part of the visual adaptation.

### Winc Markdown visual acceptance reference

- `winc-app/src/view/preview/markdown.rs::draw` computes the actual pane inset at a 600-DIP breakpoint, centers the 880/1240-DIP body, and shifts the body only when its left start collides with the outline. The reader currently selects 20 DIP for all split panes or below 760 DIP and reserves a separate rail column.
- `winc-typeset/src/block.rs::{body_para,heading,quote}` uses 1.50 body leading, a 1-DIP H1/H2 rule placed 0.30 heading em below the line box, muted H6, and a quote rail rounded from 0.25 body em with a body-em inset. `lib.rs::{margins,blocks}` gives headings 1.5 body em above and 1.0 below and takes the larger adjacent block margin. The reader uses 1.65 body leading, a uniform `0.95rem` paragraph gap and fixed heading-rule padding/margin.
- `winc-typeset/src/code.rs::code` lays out code from one body-em inset with no separate header row. `winc-app/src/view/preview/markdown.rs` draws the copy glyph only on hover over that block. The reader reserves a permanent 36-DIP code header with a language label and text copy button. `winc-typeset/src/table.rs::table` computes density at 0.875 body size, 1.50 leading and proportional cell insets; inspect actual row separators and overflow, not the header tint alone.
- `winc-app/src/app/snapshot/preview/markdown.rs::{shoot_markdown_preview,shoot_rich_markdown}` are ignored manual real-render fixtures; `app/snapshot/mod.rs::shoot` writes PNGs through `WINC_SNAPSHOT_DIR`. The user-provided dark `INSTALL.md` comparison is the primary visual baseline. The reference checkout remains unmodified; use its pinned toolchain in an isolated scratch run if generating additional PNGs.
- The dark `INSTALL.md` comparison shows Winc’s compact title/tab strip and centered article. The additional outline images show that the collapsed marks expand in place into the title card with the pin at the first row's right edge. `draw_source_numbers` and `number_room` both gate the source gutter on `markdown_live()`; it appears in the editable reference screenshot, not in a read-only preview. NxTools keeps its approved read-only Preview without this gutter.

### Winc mode, outline and code-color behavior

- `crates/winc-app/src/app/preview/images.rs::choose_preview_mode` and `set_preview_mode` select Source, Split or Preview; `app/snapshot/preview/markdown.rs::markdown_files_get_the_three_way_switch` checks the left/right split, source-only view and editable preview-only view. The same document and source revision survive the transition, and leaving preview aligns the source to the location currently at the top. Winc also records its chosen default for later tabs.
- `view/preview/markdown.rs::draw_toc` renders the left rail for at least two nonempty headings. The active entry is the last heading at/above the viewport top, the last visible heading at the end, or a just-selected target until the next independent scroll. Delayed hover opens the hierarchy; pinning yields back to the rail if it would crowd the document. `app/preview/markdown/scroll.rs::press_toc` owns pin and jump; `scroll_markdown_to` and `sync_markdown_scroll` map both directions through `laid.rs` source/geometry, not pixel ratios. Verify using the committed viewport and preserve keyboard access rather than relying only on hover.
- `app.rs::set_hover` treats outline marks, card rows/padding and the scrollbar as one region; crossing them does not restart `theme.rs::TOC_HOVER_DELAY` (200 ms). `draw_toc` computes the card origin from the active mark and freezes it while open. It grows the card's clip from the intersection of the marks' hitbox and the final card, then reverses that transition on leave (`app/animation.rs::TOC_FADE`, 160 ms). The closing card is not interactive. `app/preview/markdown/scroll.rs::press_toc` only handles Pin/Heading: a click on `Bars` does nothing. Heading jumps keep the card open and tint the measured target (`TOC_FLASH`, 1200 ms); Winc also glides to the target and interpolates the pin position. When there is not enough room, the pinned list falls back to the rail. The existing reader owns Tree, named XSmall ghost pin Button, source anchors, and a keyboard path; no vendor changes.
- Winc `app/input/mouse/target.rs` resolves the outline hit before `MarkdownText`; `click.rs` dispatches those targets separately. Locked Base0.8.0 `text_selection.rs` installs a window selection layer: its bubbling left down begins the gesture, bubbling mouse move projects an active gesture even without a pressed button, and bubbling mouse up ends it. The reader's floating/pinned outline owns its left-down boundary; heading click must not suppress the release needed by the official Tree and Root. Test this through the same Base Root as `show_window`, including a normal text drag before and after outline navigation.
- Winc fenced code colors are produced by `winc-typeset/src/code.rs::code` through `winc-syntax::find` and per-line lexer state. NxTools' source editor sets `Language::Markdown`. The reader's Base TextView consumes the highlighter installed by Kit `component::text::install_text_view_defaults`; a recognized fence reaches the registered grammar via `component_code_block_highlighter`. A language caption or successful code copy does not prove the renderer painted different token colors. Add source/preview token-color evidence for registered languages and text/copy fallback for unknown or unlabelled fences; do not claim equal parser, grammar or pixel output.
- Locked Kit 0.8.0 `text::editor_host::parse_markdown` uses the TextView parser; top-level source spans pair with the matching committed `rendered_text()` revision and `list_state()`. Logical scroll top, item bounds, viewport and offsets supply real geometry. Source display-map, line height and scroll offset align locations without moving the caret. The Winc hover delay is 200 ms. NxTools Preview remains read-only; Code and Split share the source editor.

### Winc Source and Split layout

- `crates/winc-app/src/app/lifecycle/window.rs::relayout` → `place_split` allocates 50% to the source by default; the stored `preview.split_share` is proportional, with 240 DIP minimum per pane. If the total is under 480 DIP, the right pane is not placed. The one-DIP divider has a nine-DIP hit band. `app/input/mouse/target.rs` resolves this band to `SplitDivider`; `click.rs` starts the drag or resets the share on double-click, and `drag.rs` changes the share using the full pane width.
- `view.rs` → `view/editor.rs::draw_editor` → `area.rs::draw_text_area` and `area/gutter.rs::draw_number` render the editable code surface directly, with monospace code, right-aligned line numbers, emphasized current line number and an 8-DIP text inset. `theme.rs` defaults to 12-DIP source type and a rounded 20/13 line-height ratio. `view/editor/picture.rs::draw_split` uses the same editor background and a one-DIP divider with active accent before drawing the right-side Markdown viewport.
- `view/preview/markdown.rs::draw` computes rendered base text from `app.fonts.code * BASE_RATIO`; `theme.rs::ViewFonts::of` owns the source font input. NxTools uses one requested reader font for source and preview body, with relative heading sizes and 1.5 body/source leading. Its A−/A+ actions must reach the laid-out Editor as well as TextView, not merely change the reader field.
- `app/preview/images.rs::set_preview_mode` returns input focus to source on leaving Preview and restores the source position corresponding to the top of the rendered view. Split reuses the same document and revision. NxTools keeps the approved read-only rendered pane, the existing source draft/undo, and the established scroll-by-source mapping.
- NxTools keeps the same source entity in Code and Split. Locked Kit `component::input::Editor::bordered(false)` plus `Styled` provide a flat source surface without removing the official editor's input, gutter, selection or highlighting. Component `resizable::resize_handle` provides the styled hairline and Base drag/double-click callbacks; grouped `h_resizable` has no public divider reset callback. The reader stores the requested proportion and records `MouseDownEvent::position.x` on the handle before dragging. The original drag payload and drag view are distinct GPUI objects; shared gesture state retains the same pressed coordinate across redraws. Right-pane layout receives the computed pane width rather than subtracting a fixed source width from the window.
- Official file tabs use `component::tab::{TabBar, Tab}` with Folder/Small, truncation and built-in scrolling. A named XSmall ghost suffix Button routes to the original deferred close confirmation. Locked `TabBar::render` adds its list dropdown whenever `menu` is true, independently of actual overflow; leave this option off for the reader. TabBar retains shape, active/hover paint and tab selection without a competing owner.

## NxTools interaction and failure invariants

One activatable, resizable reader window; reopening the tool focuses it. Tab deduplication, per-tab scroll, real user-driven mode switching, captured document revision and one scroll owner per pane. Chooser cancellation is a no-op; retirement cannot install late data into a replacement window. Keep native caption targets and editing controls distinct. A clean tab follows an external save, a dirty tab retains the draft and indicates conflict, and failure never drops the last-good view. Export does not save the source; restore retains the before-state before replacement. Verify actual button click/focus, chooser/native behavior, logical document state and successful output separately.

Owning scope and acceptance: [Markdown Reader task](../../.trellis/tasks/11-18-markdown-reader/prd.md). Native mdview reading/focus/placement internals and NxTools implementation behavior are not verified by this reference.

### Heading click and tree expansion

Winc `app/preview/markdown/scroll.rs::press_toc152-173` handles Pin separately and maps Heading to
scroll/active/flash only. Released Base0.8.0 `tree.rs::on_entry_click441-444` selects and unconditionally
calls toggle_expand; its rendered entry's full-click callback wraps the caller's content. Next's
`outline.rs::outline_tree` supplies a ListItem with its own deferred Reader::jump_outline, while
`mod.rs::outline_items` represents subheadings as expanded TreeItem children. A heading navigation
click must not also invoke the parent Tree's folder toggle. Preserve the original Root release,
Tree keyboard navigation and Reader source-anchor selection; no framework patch or replacement tree.

## Compact feature settings composition

The existing460x320 feature window keeps its common caption, first-body enable row and sole scroll
owner. SettingsView composes official Normal GroupBox reading preferences, then Windows file
association, followed by preview. Small horizontal Form/Field aligns264DIP labels and the elastic
control lane; Switch uses the official default tier and all font/association/preview actions use
Small outlined Buttons without Toolbar.child adaptation. Immediate section saves, four original
association actions, observed .md/.markdown states and deferred notification/source identities
remain. Base control snapshots and actual group/field/action bounds are compiled fixture evidence;
ordinary GPUI Group accessibility is not certified by Base test snapshots or a Windows reader.
[Component and lifecycle contract](../../.trellis/tasks/11-20-settings-lifecycle-feedback/markdown-settings.md).

## Document-link activation

Winc `app/input/mouse/target.rs:485` permits ordinary link clicks in read-only preview;
`app/input/mouse/click.rs:225` dispatches `open_markdown_link`, and
`app/preview/markdown.rs:742,1439` separates heading anchors, local paths and external
URLs. Local targets resolve relative or absolute paths and decode URL escapes before
the original file-open owner. Editable-preview modifier rules do not apply to the
NxTools read-only Preview/Split pane. Legacy NxTools has no standalone reader.

Locked Base0.10.0 `text/inline.rs` delivers a non-selection mouse-up to
`text/text_view.rs::handle_link_click` and the public `TextView::on_link_click`.
Reader `mod.rs::render_document` captures the tab/document identity, defers beyond
the TextView lease, then applies only to the same active tab. `document::link_path`
recognizes explicit Windows drive-rooted paths (`D:/...` or `D:\...`), decodes them
through the existing URL library and otherwise delegates to `relative_path`.
The local document continues through `Reader::open_paths` for eligibility, canonical
identity, deduplication, last-good/error and optional heading reveal. HTTP(S) and
same-document anchors keep their existing handlers. Right click and text drag do not
navigate. The image resolver continues to use `relative_path`; enabling explicit
document clicks does not admit absolute images or automatic resource loading.

`link_tests.rs` uses the production Reader/Root and actual rendered-link pointer
events with synthetic files/TestPlatform URL observations. It covers Preview/Split,
Chinese absolute targets, URL-encoded spaces, duplicate-tab reuse and unchanged source,
as well as web click/right-click/selection. No user document or real browser is used.

### Read-only linked source

The user-approved source-link behavior keeps the original Reader/Folder TabBar and
adds a read-only code presentation for non-Markdown local targets. The terminal
positive `:line` is separated before path resolution, independently of the drive
colon. `document::read_source` shares regular-file/UTF-8/4MiB reading without Markdown
parsing, image resolution or history. `source_preview.rs` uses the original reader
load slot and validates the originating tab before admitting a result. Canonical
source identity reuses the same tab; an explicit new click refreshes its snapshot.

Released Component0.10.0 `input/editor.rs::Editor::readonly(true)` keeps normal
selection/copy, while rejecting user changes. Base `input/base/state.rs` exposes
`EditorState::set_cursor_position`, `visible_row_range` and `range_to_bounds`;
`set_cursor_position` routes through original movement/scroll-to after committed
layout. Use the public editor, line numbers, theme mono font and registered language
name, not custom drawn code rows. Layout observation defers the current-tab jump
outside leases and clamps its one-based row to the current file. Markdown modes,
Save, export, history and rendered-find do not target a source snapshot. No external
editor, execution, native owner, file association or framework patch is introduced.

Both Markdown and source load terminals resume `Reader::continue_pending_opens` on
the original queue, including a retired source origin. `source_preview_tests.rs`
checks actual target-row geometry, readonly input, original dirty Markdown/editor
identity, repeated relative/absolute links, close, failure and queued-open continuation.

## Reader images and formula ownership

Legacy NxTools MainWindowImageViewModel.cs:1241–1248,1939–1946 copies Markdown image syntax but has no independent reader. Winc-dev crates/winc-preview/src/markdown.rs:289,357–364,447,934–939 models pictures as inline objects with alternative text and separates inline and display math. In Next, show_window creates the Reader inside the GPUI Root, material::prepare/present owns the real reveal, and the window close hook defers request_close for unsaved drafts. Keep that activation, close and tab contract. No independent image HWND.

Use locked Kit 0.12.0 Base text/markdown_ext.rs MarkdownPlugin::parse/render, TextView::markdown_extensions and InlineElement for rendered media, matching the source spans in viewport projection. Official Kit Dialog::width/keyboard, DialogFooter and outlined Button controls provide zoom and dismissal. Keep a single document scroll owner and the existing editor. The image-only HTML subset never enables arbitrary HTML. Document-local files, Windows drive/file URLs, embedded data and references share resolution with offline export; no unrequested HTTP, no network shares from explicit remote file URIs. Network approval is per tab, initially off. Use the current NetworkPolicy and retire outdated loads on source replacement, close or permission change. Show placeholder and retry without logging addresses or content. Freeze the export revision and use the same resolved media for both standalone HTML and staged PDF. Ordinary clipboard, quick launch and archive projections do not inherit reader permissions.