# Desktop Utility Interaction Patterns

Concrete interaction blueprints distilled for Windows productivity suites
(Clipboard, Quick Paste, Paste Queue, Sticky Notes, Downloads, Quick Launch,
Selection Dot, Archive).

## Contents
1. [Cursor-Anchored Hold-to-Pick Popup (Quick Paste)](#cursor-anchored-hold-to-pick-popup)
2. [Tri-State Screen-Edge Capsule](#tri-state-screen-edge-capsule)
3. [Topmost Multi-Instance Desk Surface (Sticky Notes)](#topmost-multi-instance-desk-surface)
4. [Zero-Hop Transfer and Context Actions](#zero-hop-transfer-and-context-actions)
5. [Three-Layer Smart Format Fallback](#three-layer-smart-format-fallback)
6. [Edge-Docking, Companion Bridges and WYSIWYG Settings](#edge-docking-companion-bridges-and-wysiwyg-settings)
7. [Cross-Module Synergy Blueprint](#cross-module-synergy-blueprint)

---

## Cursor-Anchored Hold-to-Pick Popup

Used when the user holds a modifier shortcut (e.g., `Alt+Q`), steps through
recent items, and releases the modifier to commit.

### Safety & Flow Invariants
- **Slot 0 = Cancel / No-Op**: Default initial selection is a compact top row
  labeled "不粘贴 · 取消 (Esc)". Releasing the modifier on slot 0 closes cleanly
  with zero paste side effects, making accidental taps or quick glances safe.
  Stepping once (`Q` / `↓` / wheel down) lands on item #1; stepping back to
  slot 0 or pressing `Esc` cancels.
- **Quadrant-Flip Cursor Placement**: Never use naive edge clamping that pushes
  the popup far from the pointer. Compute against the cursor monitor's physical
  work area:
  1. Prefer `x = cursor_x + offset`, `y = cursor_y + offset` (`offset ≈ 10 DIP`).
  2. If `x + width > work_right`, flip to `cursor_x - offset - width`.
  3. If `y + height > work_bottom`, flip to `cursor_y - offset - height`.
  4. Clamp only as a final safety bound if the window exceeds a tiny display.
- **Pointer-Away Dimming**: Track whether the pointer is inside the popup; when
  outside (e.g., keyboard stepping while reading the target document), lower
  window opacity (~0.25) so the target caret remains visible underneath.
- **Visual Hierarchy**:
  - Top switcher: minimal segmented pill (`历史 | 收藏`).
  - Stacked floating cards: selected card expands to full container width with
    `accent` fill, opaque `accent_foreground` ink, and subtle elevation shadow;
    unselected cards sit slightly inset (~92% width) with soft border.
  - Real thumbnails for images (never bare `"图片 · W×H"` text), color swatches
    for recognized color literals, compact right-side dual badge (index + kind),
    and thin left indicator for pinned/pasted status.

---

## Tri-State Screen-Edge Capsule

Ideal for **Paste Queue** and **Download Progress** — surfaces that represent an
ongoing background workflow.

1. **Resting State (Thin Hairline)**: Docked flush against the top (or chosen)
   screen edge as a `3–4px` progress strip showing only fraction/activity.
   Never blocks window titlebars or document headers.
2. **Peek State (~160ms Hover or State Milestone)**: Expands smoothly into a
   compact pill displaying the single next actionable item (next queued snippet
   or active download speed/ETA) + 1 quick control (advance/pause).
   - For downloads on completion: briefly hold a completion pill offering
     `打开 / 定位 / 直接拖出文件` so the user can drag a finished file straight
     into chat or a browser without ever opening Explorer or the main window.
3. **Expanded Drawer (Click)**: Drops open full interactive controls
   (drag-reorder, inline edit, reverse/swap/loop for queues; per-task pause,
   speed cap, or archive extract for downloads).

---

## Topmost Multi-Instance Desk Surface

Applies to **Sticky Notes** and similar floating reference windows.

- **8-Direction Native Resize Without Header Interference**: Disable system
  thick-frame `is_resizable` on borderless `WindowKind::PopUp`; mount explicit
  4-edge + 4-corner resize hit strips that invoke `BeginWindowResize` with the
  exact `WindowResizeEdge` (`SC_SIZE` `0xF001..0xF008`), kept strictly clear of
  header action buttons.
- **Gesture Ergonomics**:
  - Require a `4px` pointer drag threshold on the title region before emitting
    `BeginWindowMove`, so clicks and double-clicks never jitter the window.
  - Double-click header or collapsed capsule toggles collapse/expand.
  - Support `Ctrl+S` save and `Esc` cancel edit / exit word-split / dismiss.
  - Auto-dismiss inline status notices (`~1.8s`) instead of leaving stale text.
- **Adaptive Single-Hue Paper Palette**:
  - Allow per-note color selection (Follow Theme + 6 muted hues) so 3–4 pinned
    notes are immediately distinguishable by role (todo / error / snippet).
  - Derive background, header, border, ink, muted ink, accent, and opaque
    `accent_foreground` mathematically from the hue for both Light and Dark
    modes, scaling surface alpha proportionally when Acrylic is enabled so the
    frosted backdrop still shows through.
- **Direct Visual-to-Text Loop**:
  - Text notes allow direct text selection/copy in default view and one-click
    switch to structured word-split (BigBang) for discrete token assembly.
  - Image notes offer one-click in-place OCR directly into word-split view,
    removing the round-trip through the main window.

---

## Zero-Hop Transfer and Context Actions

### Direct OLE Drag-Out With Image Temp Materialization
Allow users to drag single or multi-selected items directly out of lists,
capsules, or search results into external apps (browsers, chat apps, editors,
Explorer):
- For in-memory images, write a deterministic PNG to a managed temp directory
  and expose both `CF_DIB` and `CF_HDROP` in `DoDragDrop`, retaining temp files
  for `~30s` after drop completion so slow asynchronous drop targets succeed.
- Pair with a lightweight cursor-following drag preview thumbnail.
- Run `DoDragDrop` on a dedicated STA worker after cancelling the source HWND's
  pointer capture so the platform command reader stays responsive.

### Selection-to-Destination & Split-to-Queue
- **Global Selection Capture**: Capture active selection in any app and route
  directly to `Sticky Note`, `Paste Queue`, or a minimal `Quick Favorite`
  dialog (with tags/note) without switching focus to the main window.
- **Multi-Line Split-to-Queue**: Offer a one-click action on multi-line text
  (or tabular lists) to split non-empty lines into sequential Paste Queue items
  for rapid `Ctrl+Shift+V` form filling.

### Single Contextual Primary Action
Keep fixed card hover pills compact (`~20px` tall, `18px` buttons, `12px` icons).
Instead of growing the bar, surface **1 dynamic primary action** on the left
based on content:

| Detected Content | Single Highest-Value Action |
|---|---|
| Image (in clipboard) | Pin to screen / in-place OCR → word-split |
| Direct download / magnet URL | Send straight to Download intake |
| Local file / folder path | Reveal in Explorer / open in Quick Launch |
| Color literal (`#hex`, `rgb`, `hsl`, `oklch`) | Copy converted format (`HEX ↔ RGB ↔ HSL`) |
| Minified JSON / structured code | Format & paste |
| Multi-line list (≥ 3 lines) | Split lines into Paste Queue |

---

## Three-Layer Smart Format Fallback

Example problem: *Pasting an image into an app that only accepts text should
automatically fall back to pasting a local image file path without breaking apps
that accept images.*

**Why naive multi-format writes fail**: Placing `CF_DIB` and `CF_UNICODETEXT`
together causes many rich editors (Word, Notion, WeChat, Electron) to prefer
`CF_UNICODETEXT` and paste the path string instead of the image.

### Layer 1 — Zero-Latency Fast Path (Unambiguous Text-Only Targets)
Before writing to the clipboard, inspect foreground process + focused Win32
control (`GetGUIThreadInfo` → `hwndFocus` + class name):
- **Terminals** (Windows Terminal, PowerShell, cmd, PuTTY, mintty, WezTerm,
  Alacritty, Xshell, SecureCRT, MobaXterm) — quote paths containing spaces.
- **Plain-text editors & classic single-line inputs** (Notepad, Notepad++,
  Win32 `Edit`, file dialog filename inputs).
- Write the cached PNG path directly as `CF_UNICODETEXT` and inject the
  target-appropriate paste shortcut (`Ctrl+V` or `Shift+Insert`).

### Layer 2 — Delayed Rendering Observation (`WM_RENDERFORMAT`, 120–160ms)
For all other targets:
1. Write **only** image/file formats as delayed-render entries
   (`SetClipboardData(fmt, NULL)` for `PNG`, `CF_DIBV5`, `CF_DIB`, `CF_HDROP`;
   **omit** `CF_UNICODETEXT`).
2. Attach Windows monitor-exclusion markers
   (`ExcludeClipboardContentFromMonitorProcessing`,
   `CanIncludeInClipboardHistory = 0`) so background monitors and Windows `Win+V`
   do not trigger false reads.
3. Inject paste keystroke and monitor `WM_RENDERFORMAT` for `120–160ms`:
   - **Any format requested** → materialize and serve the bitmap/file immediately;
     paste succeeded as an image.
   - **Zero formats requested** (and foreground HWND unchanged) → target cannot
     accept images; materialize PNG path, write `CF_UNICODETEXT`, re-send paste,
     and show a quiet non-blocking notice (`目标不支持图片，已自动粘贴图片路径`).

### Layer 3 — Honest Caveats & Deterministic Overrides
Chromium and Electron hosts (Chrome, Edge, VS Code) eagerly read clipboard
formats when constructing JS `ClipboardEvent.clipboardData`, even inside a
plain `<input type="text">` that ultimately ignores the image.
- Supplement Layer 1 with **UI Automation** focus hints (single-line `Edit`
  without rich-document pattern) for known Chromium hosts.
- Provide a zero-friction manual override: **hold `Shift` while confirming an
  image paste = force image path**.
- Offer a one-click per-process policy memory ("始终对该应用将图片转为路径").

---

## Edge-Docking, Companion Bridges and WYSIWYG Settings

- **Multi-Monitor Outer-Edge Docking**: Build a virtual boundary map across all
  displays and mark only true exterior screen edges (`left_edge`, `right_edge`,
  `top_edge`, `bottom_edge`) as dockable — never dock or auto-hide on an
  internal seam shared between two monitors.
- **Responsive Edge Adaptation**:
  - Top/bottom docked → switch list to horizontal card flow.
  - Narrow width → icon-only navigation with full tooltips.
  - Wide width → switch top navigation into a labeled left rail.
- **Companion Window Bridge Hit-Zone**: When a detached panel (e.g., Tags
  drawer) floats next to a main window with a small pixel gap, include the gap
  rectangle in the hover-alive region so crossing between windows never triggers
  auto-hide.
- **WYSIWYG Live Settings**: Whenever settings control visual density, card
  regions, tab order, or overlay position, embed a live interactive preview
  directly in the settings page using the real renderer so changes are verified
  on the spot.

---

## Cross-Module Synergy Blueprint

Apply the exact same four laws beyond Clipboard:

- **Downloads**:
  - Tri-state top-edge download capsule (hairline → speed/ETA peek → completion
    card with direct file drag-out and one-click archive extraction).
  - Non-intrusive corner toast for newly copied download links (pre-probed
    filename, size, and category folder; Enter starts silently, expand full
    dialog only on conflict or path edits).
- **Quick Launch**:
  - Empty-query contextual top slots: surface just-copied path/URL/math/color
    and the 1–2 most recently completed downloads for instant Enter or drag-out.
  - Direct OLE drag-out of matched files/archives straight from result rows.
  - Edge-snapped file dialog assistant that hugs Windows Open/Save dialogs
    without covering native buttons.
- **Selection Dot (`selection_dot`)**:
  - Act as the unified in-place dispatcher into Clipboard (word-split, pin to
    screen, split-to-queue, quick favorite) and Downloads (detected links).
