# Extensions simple usage — outcomes

Date: 2026-11-27

## Result

- Settings opens the existing editable draft directly. Save/Cancel stays fixed outside scrolling; closing or switching retains the parked draft. Browsing, editing and cancelling do not write configuration.
- Usage contains author purpose and actual entry instructions/actions. Commands, tools and keyword editing are reachable on the first page. Source retains full descriptions, identity, permissions and matching declarations.
- Triggers appears only for actual automatic events or search providers. Automatic and chain-only download resolvers have separate instructions. Enablement remains independent of trust, invocation, event/provider opt-in and third-party consent.
- Catalog projects all usage locations, displays accurate enabled intent and keeps one attention count. Content-width columns preserve two at the minimum main-window size; purpose wraps within two lines and the visible search frame retains usable width.
- One fixed footer shows state and the next action. More retains original trust, revoke, stop and removal owners. Password disclosure is present only with password fields; complete whole-user trust and third-party consent remain visible at their decisions.
- The GitHub proxy example has a short purpose and field names. Configuration keys, defaults, permission IDs, runtime, URL matching and actions are unchanged. The [proxy compatibility follow-up](proxy-compatibility.md) corrects default-header handling and resolver output shape; installed packages retain their existing immutable content identity and explicit replacement/trust flow.

Runtime, native adapters, persistence, package admission, invocation/cancellation and diagnostics keep their original owners. The existing WinShun/Next presentation boundary is the reference; legacy NxTools has no matching extension manager.

## Verification

| Check | Result |
| --- | --- |
| Extensions production-render regressions | 68 passed, 0 failed, 0 ignored, including actual Sheet close-button coverage |
| Strict Desktop binary and test lint | Passed with `--bin nxtools-desktop --tests -- -D warnings` |
| Implementation full Desktop suite | Main: 2,247 passed, 0 failed, 3 explicitly ignored native fixtures; owned loopback HTTP integration: 10 passed, 0 failed |
| GitHub proxy Python tests, including compatibility follow-up | 14 passed |
| UI-phase copy-only manifest comparison | Keys/defaults/permissions/matching/runtime/actions unchanged at UI delivery |
| Debug C# test host build | Passed, 0 warnings, 0 errors |
| Owned AC progress and OPT03 result exports | Selected 2, run 2, pass 2, skip 0, fail 0 |
| Changed Rust files, scoped rustfmt | Passed |
| Spec contracts | Passed |
| Component catalog | Passed |
| GPUI release contracts | Passed |
| Markdown editor contracts | Passed |
| Preview isolation source gate | Passed |
| Local design links/source references/fences and scoped diff whitespace | Passed |

Seven simple-usage regressions exercise direct settings, parked draft/cancel without writes, actual proxy consent fields, first-page tools without execution, accurate catalog locations, automatic/chain-only resolver grouping and actual search/purpose/column bounds. Existing trust/enable/revoke, keyboard/pointer, settings validation/path/secret, data/removal, event/provider and deferred lifecycle assertions remain.

Pointer-close coverage clicks the official Sheet `Close` button immediately after opening Usage, after editing Settings, and from Source. It checks both Root Sheet removal and detail-state retirement, unchanged configuration bytes, no extension execution and retained unsaved settings after reopening.

Every Cargo invocation uses CARGO_BUILD_JOBS=1, CARGO_INCREMENTAL=0 and RUSTFLAGS=-C codegen-units=256 in a single build lane. Complete tests use the current copied isolated-codecs worker and the owned C# exports under session scratch.

## Actual GPUI evidence

The disconnected Debug preview uses temporary configuration, synthetic package code and no PlatformBridge. Sixteen captured Windows preview images were directly inspected. Logical targets are 1060×650 and 920×480; the original main-window budget and 420-DIP Sheet are unchanged.

| Surface | Light | Dark |
| --- | --- | --- |
| Catalog, default | [Light](evidence/light-catalog.png) | [Dark](evidence/dark-catalog.png) |
| Catalog, minimum | [Light](evidence/light-catalog-minimum.png) | [Dark](evidence/dark-catalog-minimum.png) |
| Proxy Usage, default | [Light](evidence/light-proxy.png) | [Dark](evidence/dark-proxy.png) |
| Proxy Usage, minimum | [Light](evidence/light-proxy-minimum.png) | [Dark](evidence/dark-proxy-minimum.png) |
| Proxy Settings, default | [Light](evidence/light-proxy-settings.png) | [Dark](evidence/dark-proxy-settings.png) |
| Proxy Settings, minimum | [Light](evidence/light-proxy-settings-minimum.png) | [Dark](evidence/dark-proxy-settings-minimum.png) |
| Trust, minimum | [Light](evidence/light-trust-minimum.png) | [Dark](evidence/dark-trust-minimum.png) |
| Long import confirmation, minimum | [Light](evidence/light-long-confirmation-minimum.png) | [Dark](evidence/dark-long-confirmation-minimum.png) |

Observed: readable search, two/three-column catalog, bounded wrapped purpose, short proxy usage without matching expressions or empty trigger tabs, directly editable settings, reachable fixed actions and complete decision warnings. Preview processes are closed.

## Proxy compatibility follow-up

The proxy sample accepts and discards the downloader's default User-Agent while rejecting all other request headers, Cookie and Referrer. Successful results put credential context inside `value.context`, matching the existing strict Desktop resolver contract. Runtime, global HTTP policy and installed package owners are unchanged.

The actual staged sample process through the production resolver and queue-only engine saves the reported Sarasa release URL with its configured proxy prefix, empty credentials and one durable stage. Sample14, Desktop resolver3 and bundled import/resource2 regressions pass; strict Desktop binary/tests lint, scoped formatting and spec/diff checks pass. The corrected importable ZIP is `artifacts/extension-examples/github-public-proxy-fixed.zip`; all five declared entries match source. [Details and replacement steps](proxy-compatibility.md).

## Task-first UX

Catalog cells separate current state from a visible destination. Settings-bearing download/resolve-only extensions open the existing editable draft in one activation. The proxy Settings surface omits the unsupported v1 persistent-data group, retaining the actual consent, address and explicit Save/Cancel controls.

Installed and Needs attention remain catalog filters. More contains call history with a return action, environment, download-link processing order, directory and extension-data management. Manual ZIP path entry no longer repeats the trust warning; the original import confirmation and Source disclosures remain complete.

Processing-order steps display extension and handler names while retaining exact handler references and failure-stop semantics. Retained records lead with extension identity, formatted size and available actions; generation metadata is secondary. Original fresh review, paging, restore/cleanup, cancellation and parked settings remain.

Extensions regressions: 69 passed; the explicit visible Windows consent/dismissal fixture passes separately. Complete Desktop regressions: 2,258 passed, 4 explicit native fixtures ignored; HTTP integration: 10 passed. Strict binary/tests Clippy, scoped formatting and source/spec gates pass. [Task-first contract and evidence](task-first-ux.md).

## Limitations

- The all-target lint gate reports two existing warnings in the out-of-scope `win10_corner_lab` example: function-pointer numeric cast in `native.rs` and the argument count of `shadow.rs::render`.
- Workspace-wide formatting reports existing differences in `examples/win10_corner_lab.rs`, its `native.rs`/`shadow.rs` modules, and `nxtools-protocol/src/window_material.rs`. Changed presentation files pass scoped formatting.
- Three explicit native fixtures are ignored by the complete run: native Add, solid-settings GPU paint and acrylic-contour GPU paint. Mixed-DPI, screen-reader and physical/user acceptance remain separate from the compiled regressions and isolated screenshots.
- This is source/Debug delivery. Release packaging, installed extension execution, installation and real service/user-data operations are not part of this acceptance.
- Settings Save/Cancel now return focus to the retained official Sheet before removing settings controls. The focused Switch/save/cancel regression and explicit visible Windows catalog/Save/Close/Escape fixture pass. The installed no-Save focus report and installed physical-pointer acceptance remain separate from this reproduced lifecycle repair. [Focus repair and verification boundary](consent-sheet-focus.md).
