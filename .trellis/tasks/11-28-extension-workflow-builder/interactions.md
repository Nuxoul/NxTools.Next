# Step editor interaction contract

The [variable and node expansion](expansion.md) defines typed defaults, bindings/output mappings, structured control and read-only text sources. The independent editor window displays palette, procedure and variable definitions together. Variable and action forms use explicit Save/Cancel and the existing undo owner. Inputs/output destinations precede common settings in each scrollable parameter body.

## Procedure surface

Use the supplied action-palette and ordered-step reference in an independent modeless editor window, not inside the main Extensions page or a Sheet. Default1280×800 and minimum1040×640 are editor-owned budgets. The232-DIP palette, flexible procedure and300-DIP variables scroll independently. Native/caption/editor Close use the same deferred unsaved/stop-and-wait boundary; repeated entry activates the live window without replacing the draft. Parameter editing uses an official Dialog/Form with fixed actions inside this window's Root.

Single click selects. Ctrl-click toggles a step; Shift-click selects a range. Right-click inside a selection preserves it; right-click outside selects the target first. Double-click edits the clicked step and never runs it. A stable procedure-focus owner survives step insert/remove/reorder and modal/menu dismissal.

## Context menu and keyboard

| Operation | Behavior | Step-surface shortcut |
| --- | --- | --- |
| Edit action | Open the selected action's parameter draft | Enter / F2, single selection |
| Action help | Explain this action's inputs, outputs and example | Context menu |
| Copy | Copy selected step definitions and their relative order | Ctrl+C |
| Cut | Remove selected steps as one undoable edit and retain them for paste | Ctrl+X |
| Paste | Insert after selection, or at the blank-area insertion point | Ctrl+V |
| Duplicate | Insert a new copy after selection | Ctrl+D |
| Insert delay | Open a duration editor and insert an explicit delay step | Context menu |
| Test this step | Execute only this step with explicit test inputs; never implicitly execute upstream effects | Context menu |
| Disable / enable | Skip disabled steps at execution, but leave them selectable, editable and draggable | Ctrl+Shift+D |
| Delete | Remove selected steps as one undoable edit; do not erase consumers or silently change their inputs | Delete |
| Move | Preserve relative order of a selected block | Drag or Ctrl+Up/Down |
| Undo / redo | Undo authoring edits, not effects already executed | Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z |
| Select all | Select steps only while the procedure has focus | Ctrl+A |
| Keyboard menu | Open the selected step's official menu | Windows Menu key |

The menu exposes only operations supported by its host. Empty selection/clipboard and a running workflow determine available operations. Subprogram conversion, group insertion and unsupported action types are not empty menu placeholders.

Text controls retain ordinary copy/cut/paste/select-all/undo. Procedure shortcuts must not steal them from a parameter field, palette search or dialog. Escape dismisses the active popup or parameter draft first; stopping execution is an explicit operation.

## Copy, cut and paste identity

The first release uses an application-owned typed step clipboard, usable across workflow drafts in the running application. It does not overwrite the system's actual text/file clipboard. Text-field clipboard behavior and a workflow's real Copy action remain independent.

Copy/duplicate assigns fresh step identities and remaps references among copied steps. Cut-and-paste within the same draft preserves moved identities where possible. External dependencies are not rebound by name or row number; invalid or foreign references remain visible validation errors. A paste or drag is one undo transaction. Repeated paste must not accidentally reuse identities.

Download routing accepts only resolver-reference data and its existing duplicate/stage rules. Workflow action data cannot be pasted into a download route as if it were a resolver. Shared presentation does not mean a shared executor or permission policy.

## Parameter dialog

- Double-click, Enter/F2 and Edit action open the same draft.
- Action-specific fields use ordinary controls and a previous-result selector, not source code or JSON.
- Common fields are step name/comment, disabled state and post-action delay, defaulting to zero.
- Notification fields expose the existing supported severity and message content. Position, style and duration remain properties of the unified notification owner.
- Save validates and commits one authoring change. Cancel, close and Escape discard the parameter draft. Cancelling a newly added action leaves no incomplete provisional step behind.
- The body scrolls within the dialog; Save/Cancel remain fixed and reachable at the supported minimum viewport.
- Return focus to the persistent procedure scope and restore the appropriate selection after dismissal. Input entities remain stable during editing; no rendering-time draft mutation or synchronous cross-owner writeback.

## Drag behavior

Dragging a palette action shows an insertion position and opens its parameter draft. Saving inserts at that position; cancelling does not modify the workflow. Dragging existing steps moves the selected block, preserving internal order, values and stable references. It does not duplicate steps unless Duplicate is explicitly requested. Escape or dropping outside a valid target leaves the draft unchanged.

Use GPUI's in-application drag/drop. This is not Windows Shell file drag/drop and must not enter an OLE loop or add a global pointer hook. Keyboard reorder remains available, and scrolling must not lose the insertion target or selection.

## Execution and disabled steps

Disabled is workflow data, not a disabled row widget: users must still be able to edit and enable it. Execution skips its effect and post-delay. A live consumer of a disabled/missing/later producer gets an actionable field error; it never silently falls back to other text.

Trial execution and single-step testing are real executions, not a visual simulation. Require explicit input when a step needs context or an earlier result; a test override does not rewrite saved bindings. Single-step testing cannot silently launch producer steps. Show pending/running/completed/skipped/failed/cancelled states and useful results, not raw protocol payloads.

While execution is active, structural edits and saving are unavailable; Stop remains reachable. Delays are cancellation-aware and do not block the UI. A completed copy/history commit is not undone by later cancellation, editor undo or window dismissal. Existing native completion and cleanup owners determine terminal status.

## Source-verified UI composition

- Current release: Kit/Base/Component/Assets0.10.0, default pre0.3.12.
- `ListItem::selected`, `on_click`, `on_mouse_down`, `on_drag`, `drag_over`, `on_drop`: `repo:vendor/gpui-component-0100/src/list/list_item.rs`.
- `ContextMenuExt::context_menu` and stable per-trigger identity: `repo:vendor/gpui-component-0100/src/menu/context_menu.rs`.
- Official `PopupMenuItem` icon/action/disabled and separator: `repo:vendor/gpui-component-0100/src/menu/popup_menu.rs`.
- `Dialog`, `Form/Field`, `Input/Textarea`, `Select`, `Checkbox`, `NumberInput` use the released styled compounds and persistent state owners.
- Main Run/Stop/Save commands are recognizable Medium/default32 Buttons in `Toolbar.content`; ordinary editor Undo/Redo may use the official quiet toolbar adaptation. No custom ordinary-control painting or vendor change.

## Entry-specific authoring and trials

Creation first opens the official registration Dialog. Cancel creates no hidden editor; acceptance opens a fresh independent draft. A saved package with several workflows selects the exact Handler before opening. Window reuse is keyed by package/Handler, including the identity registered for a newly created draft. Another Handler or package never replaces that draft.

Manifest Handler remains the only registration owner. Header configuration edits destination, role and the applicable keywords/matches/acceptance fields. Registration, business result and variable changes share dirty tracking and atomic undo. Changing role retains incompatible steps and presents compiler errors instead of silently deleting or rebinding them.

Read-only input context uses a bounded DescriptionList beside the procedure; mutable variable definitions and actual trial values remain separate. Bindings offer literal, finite typed context, a specific earlier step output or compatible variable. Inline variable creation commits only with the containing Dialog. Resolver results explicitly choose handled URL or not-handled; provider results declare candidates and selected actions.

Trial samples use the same WorkflowInput validation and production compiler as saved calls. Each role receives its own finite fields; event replay never subscribes to real events. Single-step testing requests explicit missing dependencies without running producers. Failed steps retain their error and receipts; Continue yields completed-with-failures, while Stop/cancellation remains terminal.

Candidate calculation and activation are independent. The editor accepts activation only for a candidate in the current revision's actual result. Open/Copy/Program use the original trial/native receipt owner. Query updates the existing Quick Launch popup through its original UI owner and reports the actual ACK; an unavailable popup is a failure, not an implicit launch or copy. Cross-entity dispatch is deferred out of the leased editor callback.

Read-only context uses the released `DescriptionList::new().columns(1).small()` API and its public value slot inside a64-DIP independently scrolling parent. At the1040×640 minimum, actual type/read-time values retain at least240DIP width; the232-DIP palette and300-DIP variable pane keep their existing budgets.
