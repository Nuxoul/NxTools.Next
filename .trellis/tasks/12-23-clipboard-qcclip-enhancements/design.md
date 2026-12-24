# Technical design: Clipboard enhancements (QcClip-inspired)

## 1. Cross-Layer Ownership & Data Flow

```text
[User / OS Input]
  ├── C# PlatformHost (Windows APIs, STA/OLE, hotkeys, UIA, SendInput, HWND bounds/styles)
  │     ├── WindowsPasteCoordinator -> PasteKeyMode (Ctrl+V vs Shift+Insert) + elevated helper
  │     ├── ClipboardCapturePause + SelectedTextReader -> queue selection collection (no history echo)
  │     └── Native window placement/noactivate/bounds -> main popup, passive preview, queue capsule, sticky notes
  │
  ├── nxtools-protocol (Typed versioned IPC wire)
  │     ├── Paste{Text,Files,Image,NativeFormats}Command (+ optional paste_key_mode, target_process_name)
  │     ├── ConfigureClipboardCommand (+ optional queue hotkeys)
  │     └── CollectSelectionForQueueCommand / SelectionCollectedForQueueEvent
  │
  ├── nxtools-core (Section-owned persisted config)
  │     └── ClipboardSettings (+ preview_trigger, paste_key_mode, card_density, list_time_format,
  │            status_borders, paste_queue, heat_scrollbar_enabled, cleanup_rules)
  │
  ├── nxtools-clipboard (Pure domain + worker-owned SQLite)
  │     ├── search_snippet.rs (context snippet + UTF-8 highlight spans)
  │     ├── color.rs (strict color literal parser -> RGBA + conversions)
  │     ├── word_split.rs (regex entities + icu_segmenter + smart join)
  │     ├── cleanup_rules.rs (declarative predicates + dry-run preview + missing-files check)
  │     └── tags.rs & additive schema (clipboard_tags, clipboard_item_tags, clipboard_items.note)
  │
  └── nxtools-desktop (GPUI Kit 0.12.0 views & deferred application controllers)
        ├── ClipboardApplication (sole owner of popup, preview, paste_queue, capsule, sticky registry)
        ├── ClipboardPanel (search highlight, swatches, multi-select bar, card presets, tag popover, heat rail)
        ├── PasteQueueCapsuleWindow (single reused non-activating top-edge HWND)
        └── StickyNoteWindow (independent top-most interactive windows + word split view)
```

All cross-entity state updates follow the existing deferred-turn rule: view callbacks mutate local view state only and schedule `ClipboardApplication` or `clipboard_worker` work via `cx.defer` / `cx.spawn`, guarding every completion against current `session_id`, `generation`, and `window_handle`.

---

## 2. Phase-by-Phase Technical Design

### Phase 1 — Search Snippets, Color Swatches, Preview Trigger & Terminal Paste Key

#### 2.1 Search context snippet (`nxtools-clipboard/src/search_snippet.rs` + `query.rs`)
- Extend `ClipboardItemSummary` with an additive `search_match: Option<SearchSnippet>` field (`snippet: String`, `highlight_ranges: Vec<Range<usize>>`, `source: SnippetSource::{Body, Note}`).
- Register a deterministic SQLite scalar function `nxt_clip_search_snippet(text, query)` beside `nxt_clip_summary` in `rust/crates/nxtools-clipboard/src/query.rs:61-77`, or extract the snippet in Rust directly inside `map_summary` when `query` is non-empty by projecting `nxt_clip_match_window(text, query)` (keeping full multi-megabyte strings out of IPC/UI memory).
- Algorithm:
  1. Perform Unicode-safe case-insensitive search (ASCII fast-path + lowercased char-boundary mapping so highlight byte ranges always land on valid UTF-8 boundaries in the original text).
  2. When matched, walk back on the same line up to `12` characters (stopping at `\n`), then slice up to `300` characters forward, adding leading/trailing `…` only where trimmed.
  3. Recompute all case-insensitive match byte spans inside the trimmed snippet (capped at 16 spans per row to keep `StyledText` runs bounded).
  4. When query is empty or matched only metadata (`source_process_name`, `source_window_title`, `image_path`), `search_match` is `None` and the existing 400-char `nxt_clip_summary` path runs unchanged.
- In `ui/history.rs`, when `search_match` is `Some`, render literal `StyledText::new(snippet).with_highlights(...)` using the active Kit theme's selection/accent highlight token instead of `markdown_document` re-parsing, guaranteeing search hits are never lost or altered by formatting.

#### 2.2 Color literal recognition & swatch (`nxtools-clipboard/src/color.rs`)
- Implement a zero-IO pure parser `pub fn parse_color_literal(text: &str) -> Option<ParsedColor>` (`rgba: [u8; 4]`, `has_alpha: bool`):
  - Reject empty, > 96-byte, multiline, or non-ASCII inputs immediately.
  - Support `#RGB`/`#RGBA`/`#RRGGBB`/`#RRGGBBAA`, `rgb`/`rgba`/`hsl`/`hsla` (supporting space/slash CSS Color 4 syntax and unitless `%` on S/L), `hwb`, `oklch` (converted cleanly to sRGB clamped `[0, 1]`), standard CSS named colors (`transparent` + 148 CSS Level 4 names via static sorted lookup table), and bare `R, G, B` / `R G B` triplets (`0..=255`).
  - Explicitly reject `NaN`, `inf`, trailing punctuation, or mixed prose (`#ff0000 text` -> `None`).
  - No mandatory new crate is required; if `csscolorparser` is evaluated later, keep it optional behind a separate dependency review (pure Rust implementation for these formats is ~250 LOC and zero extra build weight).
- Reuse `parse_color_literal` in `quick_actions.rs` so `ColorHexToRgb` / `ColorRgbToHex` work seamlessly across the expanded inputs without changing existing outputs for `#hex` and `rgb(...)`.
- Render a `14×14` DIP rounded swatch chip (with neutral 1 px border and 4 px checkerboard cells when `rgba[3] < 255`) inline beside the color text in `ui/history.rs` and `ui/preview.rs`.

#### 2.3 Preview trigger (`nxtools-core`, `clipboard.rs`, `ui/mod.rs`)
- Add `ClipboardPreviewTrigger { Hover, Space, Off }` (`#[default] Hover`) to `ClipboardSettings` (`#[serde(default)]`).
- In `ClipboardPanel` (`ui/mod.rs`):
  - `Hover`: existing stationary-pointer guarded `on_mouse_enter` -> 800 ms `PreviewSession` path unchanged.
  - `Space`: do not schedule hover-delay preview; record the hovered item ID + bounds locally. On `Space` keydown:
    - Ignore if IME is composing, if any modal/category/note editor is open, or if search `InputState` is non-empty and focused for text entry.
    - When list navigation owns focus (or search is empty and no pending composition), toggle the existing `ClipboardApplication` preview session for the hovered-or-selected item immediately (0 ms delay, same generation/bounds/passive-HWND chain).
  - `Off`: reject preview entry and immediately call `hide_preview_window()` on config transition.

#### 2.4 Terminal-aware paste key selection (`nxtools-core`, `nxtools-protocol`, `PlatformHost`)
- Add `ClipboardPasteKeyMode { Auto, CtrlV, ShiftInsert }` (`#[default] Auto`) to `ClipboardSettings`.
- Add `#[serde(default)] pub paste_key_mode: PasteKeyMode` and `#[serde(default, skip_serializing_if = "Option::is_none")] pub target_process_name: Option<String>` to `Paste{Text,Files,Image,NativeFormats}Command` in `nxtools-protocol` (fully backward-compatible with older JSON envelopes).
- Resolution helper in Rust (shared with tests) and mirrored/validated in C# `WindowsPasteCoordinator.cs`:
  - `CtrlV` -> `VK_CONTROL + VK_V`.
  - `ShiftInsert` -> `VK_SHIFT + VK_INSERT`.
  - `Auto` -> if `clipboard_hotkey` equals `Ctrl+V`, choose `ShiftInsert`; else if `target_process_name` stem matches `{putty, kitty, mintty, xshell, securecrt, mobaxterm}` (case-insensitive), choose `ShiftInsert`; else `CtrlV`.
- Extend `IPasteNativeOperations.SendPasteShortcut(PasteShortcutKind kind)` and the elevated input helper request so both ordinary and administrator terminal windows send the resolved 4-event `SendInput` sequence with full step-by-step logging (`paste.send_input_step`, `shortcut_kind = "ctrl_v" | "shift_insert"`).

---

### Phase 2 — Top-Edge Paste Queue Capsule, Multi-Select Merge & Card Ergonomics

#### 2.5 Upgraded `SequentialPasteQueue` & selection collection
- Evolve `rust/apps/nxtools-desktop/src/clipboard/paste_queue.rs` into a full state machine:
  - Entry representation: `QueueEntry { uid: u64, source_item_id: Option<i64>, snapshot: QueuePayload, preview: String, byte_len: usize }`.
  - Enforce hard caps: `MAX_QUEUE_ITEMS = 100`, `MAX_QUEUE_BYTES = 128 * 1024 * 1024`.
  - Cursor model: `items: Vec<QueueEntry>`, `cursor: usize` (`0..=items.len()`), `reverse: bool` (FIFO vs LIFO insertion), `loop_paste: bool`, `keep_completed: bool`, `allow_duplicates: bool`.
  - Operations: `enqueue`, `enqueue_batch` (atomic all-or-nothing on cap/duplicate rejection), `target_for(Next | Previous | Repeat)`, `commit_paste_success(uid, cmd)` (ONLY advances cursor after confirmed C# `CommandResult::success`), `move_item(from, to)` (adjusts `cursor` cleanly across pasted/pending boundary), `reverse_pending`, `swap_next_two`, `reset_cursor`, `edit_entry_plain_text(uid, text)`, `remove(uid)`, `clear`.
  - Retention timer: when `!loop_paste && !keep_completed && cursor == items.len()`, arm a cancellable 30 s generation-guarded clear timer (paused while inline editor or drag is active).
- Active selection collection (`CollectSelectionForQueue`):
  - C# `PlatformHost` handles `CollectSelectionForQueueCommand` on a detached STA/MTA path:
    1. Try existing `SelectedTextReader` (UIA `TextPattern` with `IsPassword` skip).
    2. If `selection_unsupported` and target is not a terminal process, acquire `ClipboardCapturePause`, snapshot clipboard sequence + common formats, send `Ctrl+C`, wait up to `250 ms` for sequence increment, capture payload, and restore capture monitoring cleanly without emitting a history item (unless `record_history = true`).
    3. Empty selection returns typed `empty_selection` without falling back to stale clipboard contents.

#### 2.6 Top-edge capsule window lifecycle (`clipboard/queue_capsule.rs` + `ui/queue_capsule.rs`)
- Follow the exact passive auxiliary window contract proven by `clipboard/link_placement.rs` and `clipboard_preview_presentation.rs`:
  1. Single reused GPUI window owned by `ClipboardApplication` (`QueueCapsuleSession { handle, native_hwnd, form, generation, display_snapshot, settled }`).
  2. Created hidden (`show: false, focus: false`), configured via C# `SetWindowNoActivate(true)` + `SetWindowTopmost(true)` + device-pixel `SetWindowBounds` (top-center of active `CursorMonitorSnapshot.work_area`, clamped to `work_area` with `10 DIP` side margin), confirmed ready before reveal (`SW_SHOWNA`).
  3. Dimensions (logical DIP, scaled by monitor DPI):
     - `Minimal`: `(72..120) × 28` (auto-sized to digit count + loop/done icon).
     - `Compact`: `312 × 44` (shows order icon, progress pill, next-item single-line preview).
     - `Expanded`: `376 × (130 + clamp(len, 3, 6) * 38)` (toolbar + scrollable item list + inline edit slot).
  4. Motion: when `UiMotionPreferences` allows motion, interpolate logical size toward target on `on_next_frame` (preserving position/velocity on mid-flight reversal) and send clamped top-center bounds through the existing single native resize owner; when reduced-motion is active or unknown, apply final bounds in one step.
  5. Idle GPU/CPU rule: on settling into `Minimal`, stop frame callbacks cleanly (zero background polling/timers); when queue empties or display mode is `HotkeysOnly`, hide immediately and retire idle surface after grace period (mirroring `12-12` HUD retirement rules).
  6. Focus rule: clicking paste/reorder/reverse/swap/reset/fold/close never activates the capsule window; entering inline edit explicitly activates for text input and restores the captured foreground HWND on blur/save/cancel.

#### 2.7 Multi-select mode & batch merge (`ui/mod.rs`, `ui/history.rs`, `clipboard.rs`)
- Track `selected_ids: Vec<i64>` (preserving user click order) and `selection_anchor_id: Option<i64>` inside `ClipboardPanel`.
- `Ctrl+Click` toggles membership; `Shift+Click` computes contiguous slice between anchor and clicked ID across currently loaded rows; ordinary click without modifiers when `selected_ids.is_empty()` runs the original single-item action.
- Batch merge preparation runs asynchronously via `clipboard_worker` (`hydrate_items_ordered(ids)`):
  - Rejects if any required item was purged or if combined byte size exceeds `max_text_bytes` / `128 MiB`.
  - Produces one typed command (`PasteTextCommand` / `PasteFilesCommand`) with pre-armed echo suppression and single pending-operation guard; clears multi-selection only after confirmed success.

#### 2.8 Card density presets & scroll-to-top (`ui/history.rs`, `ui/mod.rs`)
- Add `ClipboardCardDensity { Standard, Compact, Pure }` and `ClipboardTimeFormat { Relative, Absolute }` + `show_status_borders: bool` to `ClipboardSettings`.
- Adjust `history_row` layout cleanly inside the existing stateless Kit `ListItem` (preserving `entry.id`-keyed `FocusHandle`, `text_card_max_height`, 400-char summary / search snippet, and `ListState` remeasure on preset change).
- Render a compact Kit `Button` (`arrow_upward`, XSmall outline/secondary) floating in the bottom-right corner of the list container only when `scroll_offset_y < -48 DIP`, with safe inset above the bottom batch bar when visible.

---

### Phase 3 — Per-Item Tags & Notes, Sticky Notes + Word Split, Heat Scrollbar & Cleanup Rules

#### 2.9 Additive SQLite schema for tags & notes (`nxtools-clipboard/src/lib.rs`, `tags.rs`, `query.rs`, `archive.rs`)
- Additive DDL inside `ClipboardHistory::open` (non-breaking for existing databases):
  ```sql
  CREATE TABLE IF NOT EXISTS clipboard_tags (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL COLLATE NOCASE UNIQUE,
      color_token TEXT NOT NULL DEFAULT 'neutral',
      sort_order INTEGER NOT NULL DEFAULT 0,
      created_at_unix_ms INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS clipboard_item_tags (
      clipboard_item_id INTEGER NOT NULL,
      tag_id INTEGER NOT NULL,
      PRIMARY KEY (clipboard_item_id, tag_id)
  );
  CREATE INDEX IF NOT EXISTS idx_clipboard_item_tags_tag
      ON clipboard_item_tags(tag_id, clipboard_item_id);
  ```
- Additive column via existing `ensure_column`: `clipboard_items.note TEXT NOT NULL DEFAULT ''`.
- `ClipboardHistoryFilter` adds `tag_ids: Vec<i64>` and `note_only: bool`, keeping a single SQL `FILTER` predicate shared by count, offset, and cursor pagination. Parse leading `tag:` / `note:` tokens in a shared pure parser `parse_clipboard_search_query` so list matching and SQL filtering never drift.
- Duplicate revival (`capture_payload`) preserves existing `note` and `clipboard_item_tags` rows.
- `.nxtclip` archive export/import adds optional `tags: Vec<ArchiveTag>` and per-item `note` + `tag_names` fields with `#[serde(default)]`, remaining 100% compatible with v1 archives.

#### 2.10 Sticky notes & ICU word split (`nxtools-clipboard/src/word_split.rs`, `desktop/clipboard/sticky.rs`, `ui/sticky_note.rs`)
- **Word split engine (`word_split.rs`):**
  - Pure Rust module in `nxtools-clipboard` using `regex` (already in workspace) + `icu_segmenter` (verify lock/crate reuse or lightweight workspace addition before Phase 3 start; if adding `icu_segmenter`, record license/size impact in Phase 3 gate).
  - Entity pass preserves URLs (trimming trailing Chinese/ASCII sentence punctuation), emails, Windows drive/UNC paths, and compound numbers/dates before segmenting remaining runs into `TokenKind::{Word, Number, Link, Email, Path, Symbol}`.
  - Hard cap `MAX_TOKENS = 50_000` with explicit `truncated: bool` banner in UI.
  - `join_tokens(selected, JoinSeparator::{Smart, None, Space, Newline})`: `Smart` joins adjacent CJK characters without spaces and inserts spaces between Latin/number tokens across same-line selections and `\n` across lines.
- **Sticky note window registry (`StickyNoteRegistry` owned by `ClipboardApplication`):**
  - Completely separate from `PreviewSession`; opening an already-pinned `item_id` focuses/flashes the existing sticky window instead of creating a duplicate.
  - Interactive top-most GPUI window (`Root` + official Kit `Textarea`, `Button`, `Popover`, `Tooltip`, `Scrollable`).
  - Supports collapse-to-capsule (`168×30` DIP) storing `expanded_size` for restore, 5 opacity levels (`100/90/80/65/50%`), debounced persistence of open sticky geometry in local state file (independent of `AppConfig` settings), and cleanup on data-directory migration or item purge.

#### 2.11 Heat scrollbar & custom cleanup rules (`ui/heat_scrollbar.rs`, `nxtools-clipboard/src/cleanup_rules.rs`)
- **Heat scrollbar:**
  - Worker computes a lightweight vector of up to `256` quantized `HeatBucket { start_index, end_index, max_use_count, total_use_count }` alongside count/query snapshots (only when `heat_scrollbar_enabled` and `total > 20`).
  - Canvas rail (`20 DIP` hit strip on right edge, painted `4 DIP` idle -> `10 DIP` hovered) uses 7 subtle theme-derived opacity/semantic levels; click/drag maps ratio -> item index -> existing `ListState` / cursor-page jump.
- **Custom cleanup rules:**
  - `CleanupRule` persisted under `ClipboardSettings.cleanup_rules` with validation (`valid()` rejects invalid regex, zero/negative duration, or empty non-all-history condition list).
  - Worker exposes `preview_cleanup_rule_async(rule) -> CleanupRulePreview { match_count, estimated_reclaimable_bytes, protected_skipped }` and `execute_cleanup_rule_async(rule, correlation_id) -> ClipboardCleanupReport` (always soft-deleting through the existing retention/reference-safe path, never bypassing grace period or deleting shared live assets).
  - `preview_missing_file_items_async` / `cleanup_missing_file_items_async` checks filesystem existence off the UI thread with bounded per-path timeout and skips pinned/favorite/tagged/noted items according to explicit confirmation flags.

---

## 3. Mandatory GPUI Kit 0.12.0 Component Selection Table

Verified against `.trellis/spec/shared/ui-component-selection.md`, `docs/reference-code/gpui-kit-0120.md`, and `docs/reference-code/gpui-kit-component-index.md`.

| Surface / Feature | Requested visual shape | Official Kit 0.12.0 compound / leaf | Visible variant / size | Parent adaptation & exception check |
| --- | --- | --- | --- | --- |
| Search match highlight (P1) | Inline highlighted literal text in card body | `gpui_kit::StyledText` inside existing stateless `ListItem` | Theme foreground + accent/selection highlight span | Preserves existing `ListItem` focus/selection; no HTML/Markdown re-parse. |
| Color swatch chip (P1) | Compact `14×14` color preview beside literal text | Narrow layout `div` swatch + `Label` | 1 px `theme.border`, 3 px radius; checkerboard only when `a < 255` | **Narrow exception:** Kit `ColorPicker` is an input control, not a read-only inline swatch; no custom interactive button repainted. |
| Clipboard settings additions (P1–P3) | Rows inside existing Clipboard Settings page | `Settings` -> `SettingPage` -> `SettingGroup` -> `SettingItem` + `Select`/`Switch`/`Button` | Medium 32 DIP controls; outlined `Button` for rule create/preview/clean actions | Place outlined buttons directly in `SettingItem` / `Toolbar::content`, NEVER inside `Toolbar::child` (which forces `ghost().compact()`). |
| Paste queue capsule (P2) | Top-edge `Minimal` / `Compact` / `Expanded` floating shell | Window `Root` + `Toolbar::content` + `Button` (XSmall ghost/outline) + `Tag` + `Textarea` (inline edit) + `Tooltip` + `Kbd` | Compact XSmall controls (`24 DIP`), official popover border/shadow | **Narrow exception:** Outer top-edge capsule bounds/spring host is a dedicated passive HWND (in-window `Popover`/`Sheet` cannot float outside main popup). |
| Multi-select batch bar (P2) | Bottom docked bar inside existing `300×440` popup | `StatusBar` / `Toolbar::content` + `Button` (XSmall icon+tooltip, one primary/outlined merge action) + `Tag` count | XSmall `24 DIP` buttons with explicit `Tooltip` and accessible names | Avoid `Toolbar::child` on outlined primary action; keep bar height `<= 36 DIP` so list remains scrollable. |
| Scroll-to-top button (P2) | Subtle bottom-right overlay trigger when scrolled | `Button::new("clipboard-scroll-top").icon(...).outline().xsmall()` + `Tooltip` | XSmall `24 DIP` outlined | Single click owner; positioned with `occlude()` and safe bottom inset above batch bar. |
| Tag filter & assignment (P3) | Searchable color-tag picker anchored to popup | `Popover` + `Input` (search) + `Tag` / `Toggle` chips + `Button` (`+` / manage); optional `Dialog` + `Form`/`Field` for tag/note edit | Small/XSmall chips, Medium 32 DIP dialog footer buttons | Reuse existing `Root` overlay/Escape ownership; optional external companion tag window reuses passive placement guard without breaking main popup dismissal. |
| Sticky note & word split (P3) | Top-most editable note + token chip grid | Window `Root` + `Toolbar::content` + `Textarea` + `Toggle`/`Button` chips + `Select` (separator) + `Tooltip` + `Alert` (truncation/unsaved warning) | Small `28 DIP` header actions, `Toggle` chips for token selection | Independent interactive HWND; never reuses passive hover preview HWND. |
| Heat scrollbar (P3) | Thin right-edge frequency overview rail | Custom GPUI `canvas` overlay bound to existing `ListState` | 7 restrained theme-tinted levels; `4 -> 10 DIP` hover expansion | **Narrow exception:** Kit `Scrollable`/`Scrollbar` has no heatmap bucket painting API; preserves existing `ListState` as sole scroll owner. |
| Cleanup rule editor & preview (P3) | Multi-condition rule builder + match preview confirmation | `Dialog` (`DialogContent`/`Header`/`Footer`) + `Form`/`Field` + `Select` + `Input` + `Checkbox` + `Alert` (dry-run summary) + `AlertDialog` | Medium 32 DIP dialog controls; explicit Preview / Cancel / Confirm Soft-Delete | Dry-run count must come from live worker query; destructive action uses danger variant and never bypasses soft-delete grace. |

---

## 4. Lifecycle, Focus, Cancellation & Compatibility Invariants

1. **Primary popup & passive preview untouched in core contract:**
   - Default `300×440` client, user resize persistence, single reusable popup, single passive preview HWND, and `WS_EX_NOACTIVATE` remain authoritative.
   - `Space` preview reuses the exact `PreviewSession` generation/bounds/frame-before-reveal chain; it never creates a second preview window or activates the preview HWND.
2. **Capsule vs Sticky vs Preview separation:**
   - Passive preview = 1 non-activating read-only auxiliary HWND.
   - Paste queue capsule = 1 non-activating top-edge HWND (temporarily activating ONLY while inline text editor is active, with guaranteed focus restoration on blur/close).
   - Sticky notes = `N` independent interactive top-most HWNDs owned by `StickyNoteRegistry`, never colliding with `PreviewSession` or `PopupLifecycle`.
3. **Failure & retry honesty:**
   - Failed paste (ordinary, terminal `Shift+Insert`, merged multi-select, or queue step) keeps the panel/queue state intact and never increments `use_count` or advances `queue.cursor`.
   - Disconnecting `PlatformHost` retires pending queue/capsule/preview transitions cleanly and disables native actions until reconnect.
4. **Zero vendor patches:**
   - No edits to `vendor/gpui-component-0120`, `vendor/gpui-base-0120`, `vendor/gpui-pre-0315`, `vendor/gpui-pre-windows-0315`, or `vendor/gpui-kit-markdown-editor-051`.

---

## 5. Diagnostic Events & Privacy Contract

Every new cross-boundary or user-facing operation emits structured events carrying `correlation_id`, `elapsed_ms`, counts/enums, and owner-side native error codes only:

| Event prefix | Stages recorded | Forbidden fields (strict) |
| --- | --- | --- |
| `clipboard.paste_key` | `resolved` (`mode`, `resolved_key`, `reason`: `explicit`/`hotkey_conflict`/`terminal_allowlist`/`default`) | Window title, clipboard text, file paths |
| `clipboard.preview.trigger` | `space_toggle_requested`, `suppressed` (`reason`: `ime`/`editor`/`search_text`/`off`), `shown`, `hidden` | Item text, note, preview content |
| `clipboard.queue` | `collect_started`, `collect_completed`/`collect_failed` (`capture_source`, `byte_len`, `queue_len`), `step_started`, `step_completed`/`step_failed` (`cmd`, `cursor_before`, `cursor_after`, `win32_error`), `capsule_transition` (`from_form`, `to_form`, `display_id`) | Captured text, entry previews, per-frame animation logs, pointer coordinates |
| `clipboard.batch` | `merge_started`, `merge_completed`/`merge_failed` (`selected_count`, `result_kind`, `byte_len`, `elapsed_ms`) | Selected payloads, file paths |
| `clipboard.tags` / `clipboard.note` | `updated`, `filtered` (`tag_count`, `has_note_filter`, `elapsed_ms`) | Tag names, note body, search text |
| `clipboard.sticky` | `opened`, `saved`, `collapsed`, `closed`, `word_split_completed` (`token_count`, `truncated`, `elapsed_ms`) | Sticky body text, token text, file paths |
| `clipboard.cleanup_rule` | `preview_started`, `preview_completed` (`match_count`, `protected_skipped`, `reclaimable_bytes`), `execute_completed`/`execute_failed` (`soft_deleted_count`, `elapsed_ms`) | Rule regex text, matched item contents, file paths |
