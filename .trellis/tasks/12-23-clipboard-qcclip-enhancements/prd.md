# Clipboard enhancements (QcClip-inspired phased plan)

## Goal

Adopt the highest-leverage clipboard workflow, content-organization, and interaction ideas observed in `D:\Code\QcClip-main` (`v1.0.0-beta.10`, Apache-2.0) into NxTools.Next's clipboard experience in three independently verifiable phases, while preserving NxTools.Next's Rust/GPUI Kit 0.12.0/C# `PlatformHost` architecture, native-format fidelity, correlated paste reliability, and restrained Default Light/Dark visual grammar.

## Background and Existing Boundaries

- **Reference authority:** [legacy/current clipboard contract](../../../docs/reference-code/clipboard.md), [QcClip source and UI index](../../../docs/reference-code/clipboard-qcclip.md), and [ClipKeep/TieZ index](../../../docs/reference-code/clipboard-clipkeep-tiez.md).
- **Storage & query owners (`nxtools-clipboard`):**
  - `rust/crates/nxtools-clipboard/src/lib.rs:523-625` owns SQLite tables (`clipboard_items` including `use_count`/`copy_count`/`last_used_at_unix_ms`, `clipboard_item_formats`, `clipboard_categories`, `clipboard_category_sources`, `clipboard_metadata`).
  - `rust/crates/nxtools-clipboard/src/query.rs:13-77` owns `ClipboardHistoryFilter`, unified `FILTER`/`ORDER` predicates, cursor paging, and `nxt_clip_summary` (400-char head truncation).
  - `rust/crates/nxtools-clipboard/src/quick_actions.rs:7-157,340-428` already provides JSON/timestamp/HEX↔RGB quick actions.
  - `rust/crates/nxtools-clipboard/src/archive.rs` and `capacity.rs` own `.nxtclip` portable archives and opt-in byte capacity cleanup.
- **Settings & wire owners (`nxtools-core`, `nxtools-protocol`):**
  - `rust/crates/nxtools-core/src/lib.rs:1550-1610` owns `ClipboardSettings` persisted by locked section update.
  - `rust/crates/nxtools-protocol/src/lib.rs:580-592,755-767,993-1029` owns `ConfigureClipboardCommand` and `Paste{NativeFormats,Text,Files,Image}Command`.
- **Desktop & UI owners (`nxtools-desktop`):**
  - `rust/apps/nxtools-desktop/src/clipboard.rs:162,2041-2055` and `clipboard/paste_queue.rs:1-135` already implement a FIFO `SequentialPasteQueue` surfaced as an inline bar in `ui/mod.rs:1328-1420`.
  - `rust/apps/nxtools-desktop/src/ui/history.rs:1-180` renders stateless GPUI Kit `ListItem` cards with source-icon tinting, `text_card_max_height`, hover management toolbar, and `paste_queue_position` badges.
  - `rust/apps/nxtools-desktop/src/ui/preview.rs:67-90` and `clipboard_preview_presentation.rs:1-120` own the single reusable passive hover preview HWND (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | HWND_TOPMOST`).
  - `rust/apps/nxtools-desktop/src/main_window/clipboard_page.rs` hosts official GPUI Kit `Settings` pages for clipboard configuration.
- **Native Windows owner (`csharp/NxTools.PlatformHost`):**
  - `WindowsPasteCoordinator.cs:114-361` owns clipboard write, foreground activation/verification, modifier release, `SendInput`, elevated helper delegation, and correlated `paste.*` diagnostics.
  - `ClipboardCapturePause.cs` and `SelectedTextReader.cs` own sequence-guarded capture suspension and UIA/safe `Ctrl+C` selection capture.
- **UI component authority:** GPUI Kit 0.12.0 / default `gpui-pre` 0.3.15 (`docs/reference-code/gpui-kit-0120.md`, `.trellis/spec/shared/ui-component-selection.md`, `.trellis/spec/shared/ui-design.md`).

## Canonical Phased Scope

Phases execute in strict canonical order: **Phase 1 -> Phase 2 -> Phase 3**. Each phase is independently shippable and verifiable.

---

### Phase 1 — Search Clarity, Color Swatches, Preview Trigger & Terminal Paste Ergonomics

- **R1.1 — Search context snippet & keyword highlighting:**
  - When a non-empty search query matches a text item (or its note once Phase 3 lands), list summary projection locates the first case-insensitive match and builds a bounded context snippet (`<= 300` Unicode scalar characters, preserving up to `12` leading characters on the same line, prefixed/suffixed with `…` when trimmed) alongside exact UTF-8 byte highlight ranges.
  - Empty queries, metadata-only hits (source process / window title / image path), and full payload retrieval by ID retain their existing behavior unchanged.
  - List cards render matched spans with semantic theme highlight styling while preserving literal text safety (no HTML/Markdown re-interpretation of search highlights).
- **R1.2 — Broad color literal detection & inline swatch preview:**
  - Detect standalone color literals without altering stored text: `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`, `rgb(...)`, `rgba(...)`, `hsl(...)`, `hsla(...)` (including unitless saturation/lightness `%`), `hwb(...)`, `oklch(...)`, CSS named colors, and bare RGB triplets (`R, G, B` / `R G B`). Reject mixed prose, `NaN`, infinity, and out-of-range channels.
  - Render a compact color swatch (with subtle checkerboard backing when `alpha < 1.0`) beside recognized text in both history cards and passive preview.
  - Extend existing `quick_actions.rs` color conversions cleanly so `hsl(...)` / bare RGB can also convert to HEX/RGB without breaking existing `ColorHexToRgb` / `ColorRgbToHex` outputs.
- **R1.3 — Configurable preview trigger (`Hover` / `Space` / `Off`):**
  - Persist `ClipboardSettings.preview_trigger` with default `Hover` (retaining existing 800 ms deliberate-pointer-movement behavior).
  - `Space` mode suppresses automatic hover-delay opening and toggles the existing single passive preview window for the currently hovered or keyboard-selected item when pressing `Space` — strictly excluding active IME composition, focused text/category editors, and non-empty search typing inside `InputState` (only firing when list navigation owns focus or when the search box is empty and `Space` is not editing text).
  - `Off` disables passive preview scheduling and hides any open preview immediately.
- **R1.4 — Terminal-aware paste key selection (`Auto` / `Ctrl+V` / `Shift+Insert`):**
  - Persist `ClipboardSettings.paste_key_mode` with default `Auto`.
  - Under `Auto`, resolve `Shift+Insert` when the captured target foreground process belongs to the known `Ctrl+V`-incompatible terminal allowlist (`putty`, `kitty`, `mintty`, `xshell`, `securecrt`, `mobaxterm`, case-insensitive stem match) or when the configured clipboard hotkey conflicts with `Ctrl+V`; otherwise send `Ctrl+V`. Explicit `CtrlV` and `ShiftInsert` modes override auto-detection.
  - Execution stays strictly inside C# `WindowsPasteCoordinator` (including elevated-target delegation) with existing modifier-release checks, foreground re-verification, `SendInput` count confirmation, and failure-retry semantics.

---

### Phase 2 — Top-Edge Paste Queue Capsule, Multi-Select Merge & Card Ergonomics

- **R2.1 — Top-edge three-form paste queue capsule & active selection collection:**
  - Upgrade `SequentialPasteQueue` to support bounded in-memory snapshots (`<= 100` items, `<= 128 MiB` combined payload), FIFO/LIFO order toggle, forward paste (`Next`), backward paste (`Previous`), repeat current (`Repeat`), loop wrap-around, swap next two, reverse pending slice, reset cursor, drag reorder, inline plain-text copy edit (queue-local only), and post-completion retention (`30 s` default or keep-until-cleared).
  - Add configurable optional hotkeys in `ClipboardSettings.paste_queue`:
    - Collect selection directly into queue (opt-in or default `Ctrl+Shift+C` when conflict-free; C# `PlatformHost` captures via UIA `SelectedTextReader` primary + clipboard-paused safe `Ctrl+C` fallback, excluding terminals, and leaves main clipboard history untouched unless "also record to history" is enabled).
    - Paste next (`Ctrl+Shift+V` optional) and paste previous (`Ctrl+Shift+B` optional).
  - Present a single reusable non-activating top-edge centered capsule window (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | HWND_TOPMOST`) following the active cursor monitor's `work_area` and DPI:
    - **Display modes:** `Capsule` (default when queue is non-empty), `Transient` (brief compact preview after queue actions then hide), `HotkeysOnly` (hidden until manually opened).
    - **Three forms:** `Minimal` (order icon + `done/total` progress + loop/complete badge; zero idle repaint once settled), `Compact` (next-item summary preview shown briefly for ~2 s after collect/paste or after 160 ms hover on Minimal), and `Expanded` (interactive list of 3–6 visible rows with scroll, click-to-paste, drag-handle reorder, add-current-clipboard `+`, reverse, swap, reset, pin, fold, clear, and per-item menu).
    - Non-input actions never steal foreground focus; inline edit restores previous foreground window on blur/save/cancel.
    - **Strict completion invariant:** failed native write/focus/input never advances the queue cursor or discards the failed entry.
- **R2.2 — History multi-select mode & batch/merged paste bar:**
  - Support `Ctrl+Click` toggle and `Shift+Click` contiguous range selection on loaded history rows (plus explicit `Esc` or toolbar clear to exit multi-select). While multi-select is active, ordinary single-item hover actions hide to avoid accidental single paste, and `Enter` / `Delete` operate on the active selection set.
  - Render a compact bottom action bar inside the existing clipboard popup displaying selected count and official GPUI Kit actions: `合并粘贴`, `合并复制`, `加入粘贴队列`, `批量标签` (wired in Phase 3), `批量删除` (soft delete), and `取消选择`.
  - Mixed merge rules (computed in Rust from hydrated full items in explicit selection order):
    - Text-only: join using configurable separator (default `\r\n`).
    - Files-only: deduplicated ordered path list as `CF_HDROP` (`PasteFilesCommand`).
    - Mixed text + files/images: join text and normalized paths for plain text while preserving ordered `CF_HDROP` when only files/images are combined. Every merge action runs through the existing single pending command + echo suppression boundary.
- **R2.3 — History card display density presets & hover polish:**
  - Add `ClipboardSettings.card_density` (`Standard` default, `Compact`, `Pure`) alongside existing `text_card_max_height` (`120–320` DIP) and `list_time_format` (`Relative` default / `Absolute`).
    - `Standard`: current metadata header + body + hover action rail.
    - `Compact`: hides metadata text row at rest, retains source icon + `Ctrl+N` shortcut badge and hover actions.
    - `Pure`: content-focused surface hiding idle chrome until hovered/keyboard-focused.
  - Add optional subtle status edge markers (`pinned_item_border` / `pasted_item_border`) using official theme semantic tokens without repainting custom controls or introducing new palettes.
  - Add a compact in-list scroll-to-top button when scrolled past threshold (`>= 48` DIP), positioned so it never occludes row action targets.

---

### Phase 3 — Per-Item Tags & Notes, Pin-to-Screen Sticky Notes with Word Split, Heat Scrollbar & Cleanup Rules

- **R3.1 — Per-item color tags & notes (independent of source categories):**
  - Keep existing `clipboard_categories` / `clipboard_category_sources` strictly as source-process categories (zero semantic rewrite).
  - Add additive SQLite tables `clipboard_tags` (`id`, `name`, `color_token`, `sort_order`, `created_at_unix_ms`), `clipboard_item_tags` (`item_id`, `tag_id`), and `clipboard_items.note` (`TEXT NOT NULL DEFAULT ''`).
  - Provide tag CRUD (create/rename/color-pick from semantic palette/reorder/delete) and per-item note editing through official GPUI Kit `Popover`/`Dialog`/`Form` surfaces; display assigned tags on a dedicated compact row below card content and support `tag:<name>` / `note:<text>` combined with existing category, source, date, and keyword filters.
  - Include tags and notes in `.nxtclip` archive export/import (additive manifest fields backward-compatible with v1 archives) and preserve them across duplicate revival and item edits.
  - Provide an in-popup tag filter `Popover` by default, plus an optional companion side panel preference that clamps to the active monitor work area and shares dismissal/focus guards with the primary popup.
- **R3.2 — Pin-to-screen sticky notes & ICU word split (`拆词复制`):**
  - Add `贴到屏幕` and `拆词复制` actions in the history item context menu and preview footer.
  - Each pinned sticky item opens an independent top-most interactive GPUI window (explicitly distinct from the single passive hover/Space preview HWND), supporting:
    - Text mode: direct editable `TextareaState` with dirty-state save bar writing back through `clipboard_worker` (preserving original native formats via non-destructive edit metadata or existing text-update contract), blur focus-handback, and unsaved-close guard.
    - Image mode: zoom/pan viewport with original asset backing.
    - File mode: file list with shell open / reveal in Explorer and missing-file indicators.
    - Window controls: topmost toggle, 5-level opacity (`100/90/80/65/50%`), collapse-to-capsule (`168x30` DIP) / expand restore, and persisted open-sticky restoration on restart.
  - Word split view (`拆词复制`): regex pre-pass preserving URLs, emails, Windows paths, and compound numbers/dates, followed by `icu_segmenter` dictionary word segmentation (word vs character granularity, optional symbols, capped at `50_000` tokens with truncation notice), selectable token chips (click / drag-range / select-all / invert / clear), and smart join (`Smart` CJK-no-space / Latin-space, `None`, `Space`, `Newline`) for copy or direct paste.
- **R3.3 — Usage heat scrollbar & custom previewable cleanup rules:**
  - Add an opt-in right-edge **Heat Scrollbar** overlay on the clipboard history list derived from existing `use_count` / `copy_count` metadata (7 quantized levels mapped to restrained theme semantic tints; hidden when unscrollable, expands on rail hover, click/drag jumps cleanly within bounded paging/snapshot bounds).
  - Add a **Custom Cleanup Rules** section in main-window Clipboard Settings (`SettingGroup` + `Dialog` rule editor):
    - Combinable predicates: content kind, age (`older` / `recent` in minutes/hours/days), source process, paste count (`=`, `>`, `<`), text/note substring or regex, tag membership (`in` / `not_in` / `untagged`).
    - Independent protection toggles: `keep_pinned`, `keep_favorites`, `keep_tagged`, `keep_noted`.
    - Mandatory dry-run preview showing exact matching item count and estimated reclaimable managed bytes before confirmation; soft-delete obeys existing grace period and shared-reference cleanup safety.
    - Built-in one-click action: `清理失效文件项` (soft-deletes unprotected `Files` history items whose file paths all no longer exist on disk, after preview confirmation).

## Cross-Cutting Requirements

- **Architecture boundaries:** Rust owns domain state, query/filter/queue/split logic, and logical layout; serialized `clipboard_worker` owns SQLite and managed files; GPUI Kit 0.12.0 owns rendering; C# `PlatformHost` owns Win32 clipboard, hotkeys, focus restoration, `SendInput`, and native window attributes/bounds.
- **GPUI entity safety:** Never synchronously read or update `ClipboardApplication` or another leased entity inside a view render/callback, including cache-hit paths. Defer all cross-entity mutations to the next application turn and guard async completions by generation/session ID.
- **Diagnostics & privacy:** Carry one `correlation_id` across Rust, IPC, and C# for queue collection/paste, terminal shortcut resolution, batch merge, sticky lifecycle, and custom cleanup execution. Record stage start, state transitions, counts, elapsed time, and native error codes. Never log clipboard text, search queries, tags, notes, file paths, URLs, or high-frequency frame/pointer streams.
- **Motion & theme:** Honor system reduced-motion (`SPI_GETCLIENTAREAANIMATION` -> `UiMotionPreferences`) on every transition (capsule resize, heat rail reveal, scroll-to-top, info-row toggle). Keep official GPUI Kit Default Light/Dark themes and existing bundled CJK typography.

## Acceptance Criteria

| Criterion | Phase / Req | Observable outcome |
| --- | --- | --- |
| **AC1** | P1 / R1.1 | Searching a keyword at char offset > 1000 returns a `<= 300`-char context snippet with `<= 12` same-line leading chars, `…` boundaries, and accurate UTF-8 highlight spans for CJK, emoji, and ASCII case-insensitive queries; empty queries and full-by-ID hydration remain unchanged. |
| **AC2** | P1 / R1.2 | Color recognizer parses all supported CSS/HEX/RGB/HSL/HWB/OKLCH/named/triplet formats and rejects mixed text, `NaN`, infinity, and out-of-range numbers; cards and preview render swatches with checkerboard backing for translucent colors; existing HEX↔RGB quick actions remain green. |
| **AC3** | P1 / R1.3 | `PreviewTrigger::{Hover, Space, Off}` persists cleanly in `ClipboardSettings`; `Space` toggles the existing single passive preview without stealing focus and never hijacks Space during IME composition, editor focus, or non-empty search typing; `Off` prevents scheduling and hides active preview. |
| **AC4** | P1 / R1.4 | `PasteKeyMode::{Auto, CtrlV, ShiftInsert}` maps allowlisted terminals and `Ctrl+V`-conflicting hotkeys to `Shift+Insert` in `WindowsPasteCoordinator` (including elevated helper path), retains modifier release, foreground recheck, `SendInput` count verification, and failure retry without advancing usage. |
| **AC5** | P2 / R2.1 | Top-edge capsule reuses one non-activating HWND across `Minimal`/`Compact`/`Expanded` forms clamped to active cursor monitor `work_area` at 100/125/150% DPI; supports FIFO/LIFO, prev/next/repeat/loop/swap/reverse/reorder/edit; selection collect suppresses history echo when configured; failed native paste never advances cursor; reduced-motion snaps without frame loop; settled Minimal stops redraws. |
| **AC6** | P2 / R2.2 | `Ctrl+Click` and `Shift+Click` manage deterministic selection order; bottom action bar executes merged paste/copy, enqueue, and batch soft-delete through existing correlated single-command owners; single-item hover actions stay hidden during multi-select; `Esc` exits cleanly. |
| **AC7** | P2 / R2.3 | `Standard`/`Compact`/`Pure` presets, `Relative`/`Absolute` timestamps, and pinned/pasted status borders render using official GPUI Kit tokens with intact keyboard focus, accessible names, and non-overlapping scroll-to-top control. |
| **AC8** | P3 / R3.1 | `clipboard_tags`, `clipboard_item_tags`, and `clipboard_items.note` migrate additively without altering `clipboard_categories` source behavior; tag CRUD, note edits, `tag:`/`note:` combined cursor search, duplicate revival preservation, and `.nxtclip` round-trip tests pass; tag `Popover`/companion surface keeps primary focus and outside-dismissal invariants. |
| **AC9** | P3 / R3.2 | Sticky note windows support text edit+save, image zoom/pan, file open/reveal, opacity, collapse-to-capsule, restart persistence, and independent lifetime from passive preview; word-split engine preserves URL/email/path/number entities, segments CJK via `icu_segmenter`, caps at `50_000` tokens, and joins selected chips accurately. |
| **AC10** | P3 / R3.3 | Heat scrollbar projects quantized `use_count` buckets, stays hidden when unscrollable, and jumps accurately; custom cleanup rules preview exact matches before soft-delete, honor all four protection flags, preserve shared-asset reference safety, and `清理失效文件项` skips still-existing or protected rows. |
| **AC11** | All | Diagnostics carry `correlation_id` across Rust/IPC/C# with zero sensitive payload leakage; `python tests/architecture/spec-contracts.py`, `gpui-release-contracts.py`, and `markdown-editor-contracts.py` remain green with zero unapproved vendor edits. |

## Out of Scope

- Emoji (Twemoji) picker, special symbol picker, and user image/meme gallery.
- LAN / WebDAV cross-device clipboard synchronization and encrypted cloud packages.
- Custom background-image theming, auto-extracted background palettes, user theme JSON hot-reloading, 4-direction rotatable titlebars, and per-effect animation switches.
- Windows `Win+V` takeover via registry mutation + `taskkill /F /IM explorer.exe`.
- Vendor GPUI / D3D11 real-time element backdrop-blur forks or new external HTML rendering engines.
- Unsolicited changes to Quick Launch, Downloads, Archive Browser, or Indexer behavior.
