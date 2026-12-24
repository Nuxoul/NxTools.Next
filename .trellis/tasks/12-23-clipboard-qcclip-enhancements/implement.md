# Ordered implementation and verification plan

## Prerequisites & Workstation Rules

- Keep canonical phase order: **Phase 1 -> Phase 2 -> Phase 3**. Do not pull later-phase work forward without updating this plan and receiving user approval.
- Before each UI slice, re-read `.trellis/spec/shared/ui-component-selection.md`, `docs/reference-code/gpui-kit-0120.md`, and `docs/reference-code/clipboard-qcclip.md`.
- Add red-capable regression tests at the real owner boundary **before** changing production code in every step.
- Workstation Cargo memory rules (mandatory on every Rust build/test command):
  - `CARGO_BUILD_JOBS=1`
  - `CARGO_INCREMENTAL=0`
  - `RUSTFLAGS=-C codegen-units=256`
- C# test harness isolation: run `dotnet run --project csharp/NxTools.PlatformHost.Tests/NxTools.PlatformHost.Tests.csproj --no-restore -- --fixtures` (never invoke `--native --authorize-native` or touch live user clipboard/history without separate explicit user authorization).
- Do not modify any `vendor/` crate or install unapproved dependencies without explicit approval.

---

## Phase 1 — Search Clarity, Color Swatches, Preview Trigger & Terminal Paste Ergonomics

### Step 1.1 — Search context snippet & keyword highlighting (`nxtools-clipboard` -> `nxtools-desktop`)
- **Targets:**
  - New `rust/crates/nxtools-clipboard/src/search_snippet.rs`
  - `rust/crates/nxtools-clipboard/src/lib.rs`, `query.rs`
  - `rust/apps/nxtools-desktop/src/ui/history.rs`
- **Red-first tests:**
  - `nxtools-clipboard`: CJK/ASCII/emoji case-insensitive hits at offset > 1000, `<= 12` same-line leading chars, `<= 300`-char cap with ellipsis, UTF-8 char-boundary safety, empty query returning `None`, metadata-only hits leaving snippet `None`, cursor-page parity.
  - `nxtools-desktop`: card renders literal highlighted snippet on search match and reverts to original summary when search clears.
- **Verify:**
  - `cargo test -p nxtools-clipboard --lib search_snippet`
  - `cargo test -p nxtools-desktop --lib history`

### Step 1.2 — Color literal recognizer & inline swatch (`nxtools-clipboard` -> `nxtools-desktop`)
- **Targets:**
  - New `rust/crates/nxtools-clipboard/src/color.rs`
  - `rust/crates/nxtools-clipboard/src/quick_actions.rs`
  - `rust/apps/nxtools-desktop/src/ui/history.rs`, `ui/preview.rs`
- **Red-first tests:**
  - `nxtools-clipboard`: all supported formats (`#RGB`/`#RGBA`/`#RRGGBB`/`#RRGGBBAA`, `rgb`/`rgba`/`hsl`/`hsla` with/without `%`, `hwb`, `oklch`, CSS named colors, bare `R,G,B`/`R G B`), rejections (mixed text, `NaN`, `inf`, out-of-range, > 96 bytes), existing HEX↔RGB quick-action compatibility.
  - `nxtools-desktop`: swatch element presence on color card/preview, alpha checkerboard branch for `a < 255`, absence on non-color text.
- **Verify:**
  - `cargo test -p nxtools-clipboard --lib color`
  - `cargo test -p nxtools-desktop --lib clipboard_preview`

### Step 1.3 — Preview trigger modes (`Hover` / `Space` / `Off`) (`nxtools-core` -> `nxtools-desktop`)
- **Targets:**
  - `rust/crates/nxtools-core/src/lib.rs` (`ClipboardPreviewTrigger`, default `Hover`)
  - `rust/apps/nxtools-desktop/src/clipboard.rs`, `ui/mod.rs`, `main_window/clipboard_page.rs`
- **Red-first tests:**
  - `nxtools-core`: legacy JSON without `preview_trigger` deserializes to `Hover`; round-trip persistence.
  - `nxtools-desktop`: `Space` mode suppresses 800 ms hover timer and toggles passive preview on Space; Space is NOT hijacked during IME composition, open category/text editor, or non-empty search input; `Off` immediately hides open preview; settings Select updates via deferred section save.
- **Verify:**
  - `cargo test -p nxtools-core --lib clipboard`
  - `cargo test -p nxtools-desktop --lib preview`

### Step 1.4 — Terminal-aware paste shortcut (`Auto` / `Ctrl+V` / `Shift+Insert`) (`nxtools-core`, `nxtools-protocol`, `PlatformHost`, `nxtools-desktop`)
- **Targets:**
  - `rust/crates/nxtools-core/src/lib.rs` (`ClipboardPasteKeyMode`)
  - `rust/crates/nxtools-protocol/src/lib.rs` (optional `paste_key_mode`, `target_process_name` on `Paste*Command`)
  - `csharp/NxTools.PlatformHost/Windows/WindowsPasteCoordinator.cs`, `Protocol/PlatformCommandParser.cs`, `Windows/WindowsPlatformAdapter.cs`
  - `rust/apps/nxtools-desktop/src/clipboard.rs`, `main_window/clipboard_page.rs`
- **Red-first tests:**
  - `nxtools-protocol`: backward-compatible JSON decode without new fields + round-trip with `ShiftInsert`.
  - `NxTools.PlatformHost.Tests`: `Auto` chooses `Shift+Insert` for `putty`/`mintty`/`xshell`/`mobaxterm` and `Ctrl+V` hotkey conflict, chooses `Ctrl+V` for ordinary apps; explicit overrides win; `SendInput` incomplete count still fails without false success; correlated logs record `shortcut_kind` without payload text.
- **Verify:**
  - `cargo test -p nxtools-protocol --lib`
  - `dotnet build csharp/NxTools.PlatformHost/NxTools.PlatformHost.csproj --no-restore`
  - `dotnet run --project csharp/NxTools.PlatformHost.Tests/NxTools.PlatformHost.Tests.csproj --no-restore -- --fixtures`

---

## Phase 2 — Top-Edge Paste Queue Capsule, Multi-Select Merge & Card Ergonomics

### Step 2.1 — Upgraded `SequentialPasteQueue` & active selection collection
- **Targets:**
  - `rust/crates/nxtools-core/src/lib.rs` (`PasteQueueSettings`)
  - `rust/crates/nxtools-protocol/src/lib.rs` (`CollectSelectionForQueueCommand` / event / hotkey fields)
  - `csharp/NxTools.PlatformHost/Windows/` (selection collection reusing `SelectedTextReader` + `ClipboardCapturePause`, terminal safe skip)
  - `rust/apps/nxtools-desktop/src/clipboard/paste_queue.rs`, `clipboard.rs`
- **Red-first tests:**
  - Pure queue state tests: FIFO/LIFO insertion, `Next`/`Previous`/`Repeat`, loop wrap, `swap_next_two`, `reverse_pending`, `move_item` across cursor boundary, 100-item / 128 MiB caps, atomic batch enqueue, failed paste preserving cursor and item.
  - C# fixture tests: UIA selection hit, safe paused-clipboard fallback without history echo, empty selection rejection, terminal exclusion.
- **Verify:**
  - `cargo test -p nxtools-desktop --lib paste_queue`
  - C# `--fixtures` paste-queue collection tests.

### Step 2.2 — Top-edge three-form capsule window (`Minimal` / `Compact` / `Expanded`)
- **Targets:**
  - New `rust/apps/nxtools-desktop/src/clipboard/queue_capsule.rs`
  - New `rust/apps/nxtools-desktop/src/ui/queue_capsule.rs`
  - `rust/apps/nxtools-desktop/src/clipboard.rs`, `main_window/clipboard_page.rs`
- **Red-first tests:**
  - Placement math across negative-coordinate multi-monitor `work_area` and 100/125/150% DPI (top-center invariant, clamping, mid-flight reversal continuity).
  - Lifecycle: single reused HWND, `WS_EX_NOACTIVATE` preserved for non-input interactions, inline edit focus handback on blur/save/cancel, reduced-motion snap, idle draw stop on settled `Minimal`, retirement on empty/disable/disconnect.
- **Verify:**
  - `cargo test -p nxtools-desktop --lib queue_capsule`

### Step 2.3 — Multi-select mode, batch bar & mixed merge paste
- **Targets:**
  - `rust/apps/nxtools-desktop/src/ui/mod.rs`, `ui/history.rs`
  - `rust/apps/nxtools-desktop/src/clipboard.rs`, `clipboard_worker.rs`
- **Red-first tests:**
  - `Ctrl+Click` toggle order, `Shift+Click` range selection, `Esc` exit, single-item hover actions suppressed during multi-select.
  - Merge synthesis: text-only join, files-only deduplicated `CF_HDROP`, mixed text+files path normalization, single pending command + echo suppression, failure leaves selection intact for retry.
- **Verify:**
  - `cargo test -p nxtools-desktop --lib multi_select`

### Step 2.4 — Card density presets, status borders & scroll-to-top
- **Targets:**
  - `rust/crates/nxtools-core/src/lib.rs` (`ClipboardCardDensity`, `ClipboardTimeFormat`, `show_status_borders`)
  - `rust/apps/nxtools-desktop/src/ui/history.rs`, `ui/mod.rs`, `main_window/clipboard_page.rs`
- **Red-first tests:**
  - `Standard`/`Compact`/`Pure` layout bounds & remeasure on preset change, `Relative`/`Absolute` formatting, keyboard focus identity preserved (`entry.id`-keyed), scroll-to-top visibility threshold and non-occlusion above batch bar.
- **Verify:**
  - `cargo test -p nxtools-desktop --lib history`

---

## Phase 3 — Per-Item Tags & Notes, Sticky Notes + Word Split, Heat Scrollbar & Cleanup Rules

### Step 3.1 — Per-item color tags & notes (storage, archive, query & UI)
- **Targets:**
  - New `rust/crates/nxtools-clipboard/src/tags.rs`
  - `rust/crates/nxtools-clipboard/src/lib.rs`, `query.rs`, `archive.rs`
  - `rust/apps/nxtools-desktop/src/clipboard_worker.rs`, `ui/mod.rs`, `ui/history.rs`, new `ui/tags_popover.rs`
- **Red-first tests:**
  - Additive migration on legacy SQLite fixture; `clipboard_categories` source grouping remains unaffected; tag CRUD; duplicate revival retains tags/note; `tag:`/`note:` combined cursor/count parity; `.nxtclip` v1 read compatibility and v2 round-trip.
  - GPUI `Popover` focus/Escape/outside-dismissal and batch-tag wiring from Phase 2 multi-select bar.
- **Verify:**
  - `cargo test -p nxtools-clipboard --lib`
  - `cargo test -p nxtools-desktop --lib tags`

### Step 3.2 — Pin-to-screen sticky notes & ICU word split (`拆词复制`)
- **Targets:**
  - New `rust/crates/nxtools-clipboard/src/word_split.rs`
  - New `rust/apps/nxtools-desktop/src/clipboard/sticky.rs`
  - New `rust/apps/nxtools-desktop/src/ui/sticky_note.rs`
  - `rust/apps/nxtools-desktop/src/clipboard.rs`, `ui/history.rs`, `ui/preview.rs`
- **Red-first tests:**
  - `word_split`: URL/email/Windows-path/compound-number entity preservation, CJK dictionary segmentation, character mode, symbol toggle, `50_000`-token truncation flag, `Smart`/`None`/`Space`/`Newline` join behavior.
  - `sticky`: duplicate `item_id` focuses existing window instead of spawning a second HWND; independent from `PreviewSession`; dirty-edit save back through worker + unsaved close guard; collapse/expand geometry restoration; cleanup on item deletion or storage migration.
- **Verify:**
  - `cargo test -p nxtools-clipboard --lib word_split`
  - `cargo test -p nxtools-desktop --lib sticky`

### Step 3.3 — Usage heat scrollbar & custom previewable cleanup rules
- **Targets:**
  - New `rust/crates/nxtools-clipboard/src/cleanup_rules.rs`
  - New `rust/apps/nxtools-desktop/src/ui/heat_scrollbar.rs`
  - `rust/apps/nxtools-desktop/src/clipboard_worker.rs`, `ui/mod.rs`, `main_window/clipboard_page.rs`
- **Red-first tests:**
  - `cleanup_rules`: validation (invalid regex, non-positive age, empty conditions), predicate matching (`Kind`, `Time`, `Source`, `Pastes`, `Text`, `Note`, `Tag`), protection flags (`keep_pinned`/`keep_favorites`/`keep_tagged`/`keep_noted`), dry-run preview count equals soft-deleted count, shared-asset safety, `missing_files` skips existing or protected rows.
  - `heat_scrollbar`: bucket quantization, hidden when unscrollable, click/drag index mapping within bounded window.
- **Verify:**
  - `cargo test -p nxtools-clipboard --lib cleanup_rules`
  - `cargo test -p nxtools-desktop --lib heat_scrollbar`

---

## Verification & Acceptance Gates

### Static documentation & contract gates (run after every doc or code phase)
- `python tests/architecture/spec-contracts.py`
- `python tests/architecture/gpui-component-catalog.py`
- `python tests/architecture/gpui-release-contracts.py`
- `python tests/architecture/markdown-editor-contracts.py`
- `git --no-optional-locks diff --check`

### Compiled verification (per phase, respecting memory contract)
- Scoped `cargo test` for modified crates (`nxtools-core`, `nxtools-protocol`, `nxtools-clipboard`, `nxtools-desktop`) with `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, `RUSTFLAGS=-C codegen-units=256`.
- `dotnet build csharp/NxTools.PlatformHost/NxTools.PlatformHost.csproj --no-restore` and `--fixtures` tests whenever C# files change.
- Scoped `cargo clippy` on affected targets before phase closeout.

### Separate Native / Visual / User Acceptance (NOT satisfied by unit tests or static gates)
- **Light & Dark + 100/125/150% DPI manual inspection:** search highlight contrast, translucent color swatch checkerboard legibility, card density presets, tag popover, sticky note readability, and top-edge capsule clamping across negative-coordinate multi-monitor setups.
- **Live Windows interaction checks (when separately authorized):**
  - Real `Space` preview toggle with Chinese IME active vs inactive.
  - Real `Shift+Insert` paste into PuTTY / mintty / Windows Terminal and elevated windows.
  - Real `Ctrl+Shift+C` selection collection across editors/browsers/terminals verifying zero clipboard-history echo and zero focus theft on the top-edge capsule.
  - Real sticky note persistence across restart and word-split copy/paste.
  - Real custom cleanup rule dry-run preview and soft-delete recovery on an isolated test data directory (never live user history).
