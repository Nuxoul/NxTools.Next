# Proxy consent and detail-sheet focus

## Settings lifecycle repair

Successful settings publication and explicit Cancel return the detail page to Usage and remove Settings controls. The official Component button preserves the current focus; Sheet Close dispatches Base Cancel through that focus path. Retaining a removed Switch or input as the focus owner leaves the Sheet outside the active action route.

The manager now observes application changes with `observe_in`, so settings completion has the owning Window. Before clearing the settings draft, successful Save and explicit Cancel return focus to the existing official Sheet trap. The handoff requires the current detail Sheet and does not run over an active dialog. Ordinary Switch editing retains control focus.

This is an application-level lifecycle repair. Component0.10.0 Switch/Sheet, Base Cancel/Root dismissal, the 420-DIP surface, original settings publication and next-turn cross-owner close callbacks remain unchanged. No vendor patch or alternate close dispatcher is introduced.

## Behavior contracts

- Toggle changes only the current draft. Close/Escape never implicitly save third-party consent.
- Successful Save persists the requested value before returning to Usage; the retained Sheet stays focused and dismissible.
- Cancel removes the current edit without rewriting configuration and leaves the retained Sheet dismissible.
- Presentation-only dismissal preserves parked settings drafts for reopening.
- Trust, enablement, execution, runtime/native ownership and credential handling are unchanged.
- Legacy NxTools has no matching extension manager. The existing WinShun/Next presentation boundary and released Sheet/Switch sources are the relevant references.

## Regression boundary

`proxy_consent_switch_keeps_sheet_closeable_and_saves_requested_value` mounts the production manager inside MainWindow and Root. It exercises the actual sample Switch with normal-motion frames and verifies checked/focused semantics. Immediate Escape and pointer Close retire the Root Sheet and detail selection without writing configuration; reopening retains the draft. Actual Save persists true, restores Sheet focus and permits pointer Close. Cancel restores Sheet focus and permits Escape while preserving saved bytes. No extension executes.

The focus-containment assertion detects the missing handoff before Settings controls unmount. Close targeting requires Button role, the exact Close label and `sheet-content` ancestry; the notification Close button has a separate toast path.

`proxy_consent_native_focus_keeps_pointer_and_escape_dismissal` runs an explicitly selected, visible Windows GPUI fixture with client decorations. It follows actual catalog action -> Settings tab -> consent Switch, then tests pointer Close/Escape both without Save and after Save. After toggling, checks and dismissal use ordinary event-loop paints without a test-triggered draw or refresh. The fixture checks checked/focused semantics, durable consent only after Save, retained Sheet focus, Root removal, retired selection and unchanged bytes on dismissal. It stages temporary sample/configuration and has no PlatformBridge. Ordinary suites ignore this separately selected native fixture.

## Isolated preview

The Debug-only `NXTOOLS_PREVIEW_CONSENT_FOCUS` entry opens production MainWindow/Root/Settings with fresh sample and configuration under session scratch. The dedicated `NxTools.ConsentDiagnostic.exe` image name is intercepted before ordinary startup even without preview arguments. It cannot load the user's configuration or start extension scripts, downloads, PlatformHost or the indexer.

The preview contains no input observers, diagnostic overlay, focus override, forced redraw or temporary DEBUG probes. It exercises the same production settings lifecycle repair. The launcher and executable live under `artifacts/diagnostics/extension-consent/`.

## Verification

| Check | Result |
| --- | --- |
| MainWindow Switch/close/Save/Cancel regression | 1 passed |
| Explicit visible Windows natural-frame Toggle/Save/Close/Escape fixture | 1 passed, four routes |
| Extensions production regressions, single test thread | 69 passed, 1 explicit native fixture ignored |
| Desktop binary/tests Clippy | Passed with `-D warnings` |
| Scoped Rust formatting and diff whitespace | Passed |
| Spec contracts | Passed, 132 documents / 14 owners |
| Preview isolation source gate | Passed |
| Locked GPUI release and Markdown editor contracts | Passed |
| Ordinary Debug preview build | Passed |
| Direct named-image startup | Passed; isolated preview title and scratch-only entry |

Cargo verification uses CARGO_BUILD_JOBS=1, CARGO_INCREMENTAL=0 and RUSTFLAGS=-C codegen-units=256 in one build lane.

## Limitations

The installed-window report also includes Toggle -> Close/Escape without Save; focusing the proxy-address input restores dismissal. The user confirms explicit Save and reopen retain consent. This repair addresses the reproduced settings-completion focus break; the installed no-Save report has not been reproduced in the isolated fixtures or accepted on an updated installed binary.

The registered proxy sample was explicitly replaced by the user through normal import and its declared code was verified against the repaired sample. No assistant-side installed configuration rewrite, trust grant, enablement, installation or service operation was performed. No automated input was delivered to the installed window. Source/TestWindow and visible owned-window GPUI event replay do not establish installed physical-pointer acceptance. No full Desktop suite or Release package is part of this follow-up.
