# Quicker reference coverage and desktop evidence

Installation: `C:\Program Files\Quicker`, version1.45.5.0. Tool: `D:\Tool\dnSpy-net-win64\dnSpy.Console.exe`. The reference scope is XAction authoring and its invocation/data/execution boundaries, including reusable subprograms and registered control families. [Start at the reference index](quicker.md).

## Evidence levels

| Area | Source-backed coverage | Live acceptance |
| --- | --- | --- |
| Independent main editor | ActionEditMgr routing/reuse, constructor, XAML panes, Show/Activate, Save/Closed callbacks | Not walked through |
| Palette and procedure | Flat/tree/search/favorites; recursive steps/branches, multi-selection, edit/disable, clipboard/drag, undo/redo | Not walked through |
| Step forms / variables | Metadata to input/output editor, conditional fields, shared-variable boundary, defaults, create-and-map | Not walked through |
| Information sources | InputParam versus association context/current Clipboard/selection/window/file/screen/clock reads | Source semantics only; no user-data acquisition |
| Entry contracts | Panel/hotkey/search/browser/event/external/text/file/image/TextWindow callers and result channels | No actions invoked |
| Events | All15registered provider groups /28event keys: actual dictionaries/types/defaults, shared filter/template/throttle/delay, source subscription/stop and reference gaps | No subscriptions started for testing |
| Mouse / floating / screenshot | Accepted configuration, shared dispatch, recognition/selection versus execution, native show/hide/cancel and supplied payloads | No native interaction acceptance |
| HTTP server | Step draft, listener owner, route/subprogram named inputs/outputs, inherited normal Close/exception force-close and late-write behavior | No listener or network request started |
| URI companion | QuickerStarter argv/prefix/pipe write/reply wait, running-process requirement and exit-code limits | No command invoked; installer/OS association uninspected |
| Subprograms | Three definition kinds, create/edit/navigation, interfaces, call forms, scopes/defaults/output/error/cancel; import/copy/conversion/publishing and API differences | No definitions created, saved, fetched or executed |
| Node inventory | All139static registered types/keys/tokens in12primary categories, plus per-node direct parameter-key evidence; interface-only and conditional-registration distinctions | Not a runtime availability count |
| Parameter / runtime controls | Seven generic authoring routes,31registered helper tools/21implementations and15runtime form families; form/table/record distinctions | No picker/dialog interaction acceptance |
| Save and recovery | Save/keep-open/close branches,50-entry bounded snapshot stacks, history restore, backup derivation and qka interchange | No existing action save/restore/import |
| Run/debug/selected steps | Actual ExecuteAction boundary, parameters/debug/minimize/delay and selected-only temporary action | No real execution; not a universal mock mode |
| Startup | Authorized installed-app launch; existing-instance popup captured | Observed; editor interaction blocked by integrity mismatch |

“Complete registered roster” means every static registry call site/type/key is represented. “Source-backed” means the stated caller/control flow was inspected, not every algorithm of every integration, every dynamic option, or every native interaction was exercised. Export count does not establish behavioral coverage.

## Desktop observation

The authorized launch of `C:\Program Files\Quicker\Quicker.exe` returned PID23548 and HWND7671290 (`0x750dfa`). The visible popup stated that Quicker was already running and multiple instances could not be started. This establishes an existing instance; it is not an action-editor screenshot.

[Captured startup popup](../../.trellis/tasks/11-28-extension-workflow-builder/evidence/quicker-reference/startup.png) was acquired read-only from a visible window after PID/window-visibility and point-ownership guards. GUI input to the popup was rejected with:

```text
UIPI: target hwnd 0x750dfa (pid 23548) is at High integrity; cua-driver is at Medium integrity.
```

No click was delivered, and dismissal of that popup is not established. The pre-existing instance was not terminated or restarted. No privilege elevation or protection bypass was performed. No existing action was run, edited or saved; no installed configuration, AppData, authentication/license data or user backup contents were inspected.

Live walkthrough requires a matching-permission controller or an ordinary-integrity test instance. The current reference does not certify actual focus restoration, IME, keyboard navigation, drag/drop, mixed-DPI placement, native cancellation or installed-user acceptance.

## Source navigation and reproducibility

The [main index](quicker.md) records export commands and Q01–Q19 source anchors. Export roots are `quicker-reference/decompiled` and `quicker-reference/expanded` under the session scratch directory. Normal export contains three managed projects,2667C# files and315XAML files; expanded main export recovers hidden generated bodies without counting them again. Separate `starter/QuickerStarter` and `thirdparty/Quicker.3rd` exports supply launcher and inherited HTTP boundaries; they are not added to the original three-project totals. Token/resource anchors are tied to this version; printed line coordinates are not original source lines.

Repository documents contain original behavioral analysis and bounded derived identity tables. Proprietary implementation/resource exports remain outside the repository. The reference remains usable through type/method tokens, preserved resource identities, registry lines and caller chains after session scratch is removed; re-export the same installation/version for implementation-level inspection.

## Known limits

- Managed decompilation is not original source or a verified rebuildable project. Obfuscated control flow, generated names and reconstructed XAML require exact call-site evidence; WPF/HandyControl and external/native integrations are not recovered merely by inspecting their callers.
- Browser payload members are incoming optional fields; browser-side JavaScript and field presence for each browser context were not inspected. Device/library/entitlement availability and dynamic installed choices were not exercised.
- OtherMouse has an enum identity but no live producer found. Companion forwarding and HTTP final response closure are source-backed; installer/OS protocol registration and a disconnect-to-subprogram cancellation contract are not established. [Secondary entries](quicker-secondary-entries.md) locates these exact boundaries.
- Reference side effects, logs, permissive conversion/evaluation and mutable-sharing behavior do not override NxTools stable IDs, typed compiler, checked saves, native ACK/effect ownership, privacy or capability-phase contracts.
- This research changes reference/design documents only. It does not implement destination/trigger selection, automatic-event workflows, providers, reusable subprograms, HTTP/image/Office/script expansion or a new runtime in NxTools.
