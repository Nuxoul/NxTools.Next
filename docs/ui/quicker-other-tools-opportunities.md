# Quicker features suitable for Other Tools

## Product boundary

The user keeps the no-code workflow/action authoring and execution capability inside Extensions. It is not a new first-level Actions module, generic action panel or Quicker-runtime compatibility feature. The independent workflow **editor window** remains; that presentation does not imply independent product placement.

This is feature-selection research, not an approved implementation plan. Quicker1.45.5 managed/XAML sources and current/legacy NxTools sources were inspected read-only. No native gesture, external application operation, user configuration or existing action was exercised. [Quicker reference](../reference-code/quicker.md) records export conventions and [coverage](../reference-code/quicker-coverage.md) records the live evidence boundary.

## Recommendation

**Prioritize Mouse Gestures, followed by Window Tools.** Keep button/wheel/side-button enhancements in the same mouse configuration family rather than adding overlapping tiles. Screen Color Picker is a useful later independent tool. Screenshot/Pin Image is a separate larger feature. Saved quick text should first improve the existing Clipboard experience; typed abbreviation expansion is a different capability and needs its own investigation.

A gesture is an input binding to a concrete operation, not a requirement to create a workflow. Suitable operations include a chosen key combination, navigation/tab commands, a supported window operation or opening an existing NxTools feature. Reuse the real operation owners; do not invent another action interpreter, duplicate input hook owner or route every simple gesture through Extensions.

## Current product and overlap

Other Tools currently composes exactly Link Detector, Currency, Floating Assistant and Markdown Reader (`repo:rust/apps/nxtools-desktop/src/main_window/tools_page.rs:147`, `:258`, `:267`). Existing source capability is not installed/native acceptance.

| Candidate | Current NxTools state | Placement judgment |
| --- | --- | --- |
| Right-button mouse gestures | No global stroke capture/recognition/binding tool. Global press observation is not gesture capture. | Best net-new candidate; own Other Tools entry and settings. |
| Button combinations, side buttons, wheel/long press | Floating surface supports its own restricted clicks; no general configurable global mouse rules. | Worth extending the same mouse tool after gesture semantics are stable; not a separate action platform. |
| External-window topmost/opacity/minimize/restore | Real generic topmost/geometry commands and an external-window picker exist. Floating opacity/click-through is restricted to its own authenticated surfaces. | Good second tool: explicit target selection and recoverable operations; primitives do not mean the feature already exists. |
| Screen color picker | No screen-sampling tool. Theme/editor color selectors are not screen sampling. | Useful small-purpose later tool; a contextual Quicker helper provides reference evidence, not an existing Next backend. |
| Screenshot and pin image | No dedicated region capture or independent persistent rectangular pin-image tool. Clipboard reads images already on Clipboard; Floating Assistant's circular image/GIF is not pin-image. | Worth separate investigation; capture, selection, image windows and cancellation are new product work. |
| OCR | No pixel OCR backend. UIA selected text is not OCR. | Separate capability choice; not a free addition to screenshot or Clipboard. |
| Saved phrases / quick text | Clipboard already supports searchable, editable, pinned/favorite text and paste. | Avoid a duplicate saved-text library. Put templates/phrase improvements with Clipboard where they fit. |
| Typed abbreviation expansion | No typed-prefix matcher/replacement dictionary found. | Distinct value, but input/IME/replacement rules need dedicated work; not selected as the first extraction. |
| Circle menu / floating shortcut panel | No general circle menu. Existing floating assistant deliberately omits legacy shortcut panel. | Do not add now: it recreates the action-panel question and overlaps Quick Launch/Floating Assistant. |
| Event automation / app/WebSocket remote control | Not a focused local tool and depends on broader runtime/automation contracts. | Not selected for this extraction. |
| Screen ruler | No Next tool; this study has not established a Quicker standalone ruler entry. | Do not present an unrelated idea as a source-backed Quicker migration. |

## Mouse Gestures: useful standalone shape

An example authoring flow is **Other Tools → Mouse Gestures → enable → record a gesture → choose its operation → optionally restrict applications**. Everyday use is hold right button, draw and release; no search box, action library or workflow editor is required.

Illustrative bindings, not approved defaults or universally available application behavior:

- Left/right stroke → Back/Forward.
- Down-then-right → a configured Close Tab key combination.
- Up → a supported maximize/restore operation.
- A custom gesture → open Clipboard or Quick Launch through its existing owner.

Quicker supports configurable Middle/Right/X1/X2 gesture initiation, visible tracks/name hints, recognition threshold, global/executable-specific definitions and explicit disable/override behavior. Its gesture output can be a simple quick operation, not only a composite action.

The difficult supported-use cases are normal right-click versus stroke, accidental small movement, browser-native gestures and right-drag applications such as CAD/games. An extraction must define these before implementation:

- Ordinary right click retains the original menu behavior. Recognition starts only beyond the chosen movement threshold; the threshold and units must be explicit.
- A successful gesture executes once after release. Recognizing/previewing a match does not execute it.
- Escape/capture loss/disable/app exclusion ends the interaction without a late operation or stuck button.
- Unknown gestures have an explicit policy. Quicker has optional trajectory replay; do not silently copy it or claim native right-drag preservation merely because a normal click works.
- The gesture overlay does not become the target of its own command. Preserve the intended source window and original focus/native operation boundary.
- Per-application rules, an exclusion/pause path and conflicts with existing input tools are ordinary product needs, not theoretical edge cases.

Quicker's free-form recognizer and template data are reference behavior, not permission or a decision to copy proprietary implementation. Directional/polyline versus free-form recognition and detailed authoring interaction remain future product decisions. This research does not select an algorithm.

## Window Tools: a reusable operation surface

The reference provides direct close/minimize/maximize/restore/topmost/alpha operations outside the workflow runner. A Next tool can select an external window, display the target, apply a supported operation and retain a reliable undo/restore path where appropriate. Ordinary close is not force-kill; applying opacity is not click-through.

Existing Next machinery can reduce work but must not be overclaimed:

- `repo:rust/crates/nxtools-protocol/src/lib.rs:535` defines real topmost/bounds/visibility/position/activation operations.
- `repo:csharp/NxTools.PlatformHost/Windows/WindowsPlatformAdapter.NativeMethods.cs:476` validates an HWND, calls SetWindowPos and reads back topmost.
- `repo:csharp/NxTools.PlatformHost/Windows/ProcessWindowPickNative.cs:98` implements external-window hit testing/process/geometry; `:109` temporarily handles left click/Escape for the picker.
- `repo:csharp/NxTools.PlatformHost/Windows/FloatingAssistantCoordinator.cs:299` applies alpha to authenticated owned surfaces; `:551` restores their topmost. This is not a general opacity/click-through adapter for arbitrary applications.

If implemented later, Rust owns target/configuration/operation state, C# owns Windows calls/readback and GPUI owns the tool UI. Reuse the existing picker and native command boundaries where suitable; external-window lifetime/permissions/native error truth must be part of the feature acceptance.

## Other candidates and source distinctions

**Screen Color Picker** has a clear result (RGB/HEX text) and direct screen-selection use. Quicker's SelectColor/ColorPicker helpers and ComputeColor operation distinguish sampling current screen from converting supplied color text. It is not a new Color variable type. Its actual helper reference is indexed in [nodes and controls](../reference-code/quicker-nodes.md).

**Screenshot / Pin Image** is also coherent, but should be a screen-utilities feature, not an expansion of the floating ball. Quicker has a real drag selector, cancellation before capture, optional save/copy/pin and distinct autorun/menu branches. A minimal capture/pin tool does not require the autorun action mechanism. Current Next decoders, Clipboard formats and passive previews are reusable edges, not a screen-capture implementation.

**Quick text versus expansion:** manual phrase reuse already belongs naturally with Clipboard favorites. Quicker TextCommand is more than a phrase list: it can match a typed command, clear matched input, optionally alter IME and dispatch a quick operation or action. Importing that whole mechanism merely to add saved phrases would expand scope unnecessarily. Legacy floating CopyText labels are not a clean snippet contract: the click route uses the configured assistant placeholder template, and other labeled file/URL choices also route through specialized tools.

## Reference source map

`N/` = normal `decompiled/Quicker/`; `E/` = expanded `expanded/Quicker/`, relative to the Quicker research export root. Coordinates are exported lines; methods/tokens identify this version.

| Evidence | Verified anchor |
| --- | --- |
| Auxiliary feature placement | `Quicker.Settings.SettingsMenuProvider`, `0x020003F8`, `N/Quicker/Settings/SettingsMenuProvider.cs:322` circle; `:352` gestures; `:381` left-button helper; `:479` text commands; `:619` advanced mouse; `:648` capture. |
| Gesture settings | `Quicker.Settings.Pages.Triggers.GesturesSettingPage`, constructor `0x060024E4`, N settings file:32 initiators; Save `0x060024E6`, :94 conflict checks/settings. |
| Gesture runtime lifecycle | [Secondary entry reference](../reference-code/quicker-secondary-entries.md): accepted definition → M rule/target/threshold → GestureWindow constructor/show → match → release/End → one quick-operation dispatch → disarm/cleanup. |
| Movement/release and replay | M=`ctnjC6EydvdOXUwT5VNa.vJRKRhEy9gTYxcmgMxxG`; E namespace/type.cs:3201 checks MoveTriggerDistance; :2865 checks optional unknown-gesture replay and captured path; :5430 dispatches release, :5446 ends active gesture. These reads do not certify complete native replay behavior. |
| Non-workflow operations | `Quicker.Domain.QuickActions.QuickActionRunner.zNa6X7Wfhdd`, `0x06009547`, N/Quicker/Domain/QuickActions/QuickActionRunner.cs:202 switches Keystroke/SendKeys/PasteText/RunOrOpen/InputText/QuickerOperation/QuickerAction; :307 sends key; :327 resolves built-in operation. |
| Window operation declarations | `Quicker.View.TextCommands.QuickOperationItem`, N/Quicker/View/TextCommands/QuickOperationItem.cs:216 close; :222 Ctrl+W; :228 minimize; :240 maximize/restore; :246/252 alpha; :258 topmost. |
| Window operation effects | E same file:703 `LeclvVuewLG` (`0x06008072`) → CloseForegroundWindow; :709 `Rx8lv6Ah6IM` (`0x06008073`) → Ctrl+W; :715/727 minimize/restore; :733/739 alpha±25; :745 `RjBlvjbDTXY` (`0x06008079`) → ToggleTopmost(GetForegroundOrMousePositionWindow), distinct success/failure. |
| Text-command boundary | `QuickActionRunner.ExecuteTextCommand`, `0x06009545`, N file:37 regex/group and :90 quick dispatch, optional IME handling. `TextCommandManagePage`, `0x0200045A`, N settings file:108 enable/save/notify and :118 process-based grouping. |
| Screenshot/pin | [Secondary entry reference](../reference-code/quicker-secondary-entries.md) traces settings → DirectCaptureWindow native show/cancel → released capture → optional save/copy/pin. |
| Legacy/Next floating scope | [Floating assistant reference](../reference-code/assistant.md): independent surface lifecycle, deliberately excluded hover shortcut/clock/profiles, actual Next restricted clicks/drop and native owned-surface opacity/click-through. |
| Existing window picker | [System shell reference](../reference-code/system-shell.md): global blacklist picker chain, actual native temporary input interception and owner boundaries. |

## Limits and next decision

This establishes suitability and current overlap, not native behavior acceptance or a delivery estimate. Normal right-click/right-drag coexistence, elevated-window behavior, IME, mixed-DPI and pointer cancellation require real owned/native tests if a feature is selected. No feature is implemented by this research. The recommended next slice is Mouse Gestures; detailed bindings, recognition and acceptance scope require a separate agreed implementation plan.
