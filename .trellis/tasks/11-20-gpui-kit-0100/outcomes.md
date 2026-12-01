# GPUI Kit 0.10.0 — primary project delivery

## Delivered source

The active project is `D:\Code\NxTools.Next-main`, branch `main`, product version **0.7.4**. Its manifest and current lockfile select Kit/Base/Component/macros/Assets **0.10.0** and default **gpui-pre/platform/Windows0.3.12**. GPUI Fast remains disabled. The upgrade is present in the primary working tree, not only `upgrade/gpui-kit-0100`.

The root manifest patches four licensed vendors: `gpui-pre-0312`, `gpui-pre-windows-0312`, `gpui-component-0100` and `gpui-base-0100`. The lockfile was resolved from the current0.7.4 graph;85 added/updated package identities belong to the framework closure,70 identities were removed, and non-framework dependency edges remain unchanged.

| Layer | Approved implementation differences |
| --- | --- |
| Component | `src/notification.rs`: duration and header actions, retaining official focus/accessibility/layout behavior |
| Base | `src/text/editor_host.rs`, `editor_seam.rs`, `format/markdown.rs`, `node.rs`, `state.rs`: editor-specific whitespace and renderer-owned grid/content geometry |
| Core | `src/scene.rs`, `src/style.rs`: UnderBorder |
| Windows | `src/directx_renderer.rs`, `events.rs`, `shaders.hlsl`, `window.rs`: live NOACTIVATE, client/frame/cache consistency, resize/DPI and renderer fixtures |

Published archive inventories and licenses remain authoritative. Upstream0.3.12 already supplies source-over blend corrections; their original factors are retained. The editor remains pinned to revision `31608fa74bdbeca79d9901bf2daa48ea7ecf1ecc`, with original model, fixtures and assertions, passive-element provenance and reversible compatibility fragments. Ordinary TextView keeps upstream whitespace behavior.

Desktop adaptations use released `ScrollEvent`/`source`, `on_scroll`, WindowOptions defaults and static key helpers. Official Input geometry is observed by component identity. The source Textarea keeps a bounded viewport; official overlay motion is settled through the virtual test clock. Native preparation, generation ownership and deferred callbacks remain with their existing owners.

## Primary-project verification

All Cargo commands ran in the primary directory with `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, `RUSTFLAGS=-C codegen-units=256` and its shared target directory. Verification used one Cargo process at a time.

| Command/check | Actual primary-project result |
| --- | --- |
| `cargo check --offline --locked --workspace --tests` | PASS at the recorded integration snapshot; the latest primary Desktop test target also compiles |
| `cargo test --offline --locked -p gpui-kit-markdown-editor --lib --no-default-features -- --test-threads=1` | **234 passed**,0 failed |
| `cargo test --offline --locked -p gpui-pre-windows --lib source_over_tests -- --test-threads=1` | **2 passed**,0 failed |
| `cargo test --offline --locked -p gpui-pre-windows --lib -- --test-threads=1` | **29 passed,1 failed**; all8 frame/resize/DPI fixtures passed |
| `cargo test --offline --locked -p nxtools-desktop --bin nxtools-desktop -- --test-threads=1` | Recorded integration snapshot: **1751 passed,423 failed,1 ignored**;2175 tests. Not a full-suite result for the later material tree |
| `cargo test --offline --locked -p nxtools-desktop --bin nxtools-desktop main_window::extensions_page::environment -- --test-threads=1` | Latest primary tree: **5 passed,1 failed**; test target compiles. The failing inheritance action also fails in the preserved0.8 baseline executable |
| `cargo test --offline --locked -p nxtools-desktop --test extension_http -- --test-threads=1` | **10 passed**,0 failed |
| Release source/lock contract, independent published source and enabled Windows dependency tree | PASS; approved Component1/Base5/core2/Windows4 scope, no active Fast |
| Pinned editor source/provenance contract | PASS |
| Graphite theme and approved icons | PASS;112 roles per palette,9 icon tests |
| Spec contract | PASS;132 documents,14 owners |
| `clipboard-lifecycle.ps1`, `ui-state-lifecycle.ps1`, `desktop-shell-lifecycle.ps1` | PASS |
| Scoped Rust formatting and task-related `git diff --check` | PASS for the checked integration fragments |

The isolated branch's regression and lint results remain historical evidence in the research notes. They are not primary-project acceptance. Current-main strict Clippy and whole-workspace formatting are not certified.

## Related material-owner verification

The material owner's [formal verification](../11-21-desktop-motion-acrylic-style/formal-verification.md) records119 material tests,66 global-settings tests,38 Reader tests and the download group at359 passed/1 failed. These are owner-recorded primary-project groups, not reruns by this upgrade task, and are not summed or substituted for a current full-suite result. The remaining download case is `b4_ref10_real_parallel_events_refresh_original_window_through_rebalance`, with no observed partial progress within8 seconds. Physical/native and user visual acceptance remains separate.

## Preservation and repository state

The Desktop integration used a three-way delta against `fb04558e84cc1d55e2d07a527a52a1eaf9621374`, preserving newer main and dirty work rather than replacing files with branch copies. The52-file merge snapshots were compared with the live primary files. Subsequent material changes were inspected separately: Transparent window backgrounds, deferred settings-window preparation and their tests remain intact. The12 existing tracked C#/Rust-core diffs matched the integration-start snapshot exactly at inspection.

The product upgrade is uncommitted in the shared working tree. No unrelated files were staged or committed. The material task retains its canonical phase order and current ownership. No package, installation, product launch, service operation or product-origin push was performed.

The independent `Nuxoul/gpui-kit` release merge is published at `d5e37b9cc43d34c7b94ba95f36ef8686abc5493a`; the product uses pinned published crates and local patches, not a floating fork branch.

## Known issues and acceptance limits

The primary dependency/source upgrade is integrated, but regression acceptance is **not green**.

- The six runtime-environment tests pass5/6. `runtime_package_override_save_is_independent_from_trust_and_restores_inheritance` fails at `reachable action environment-inherit`; the exact test also fails at that action in the preserved pre-upgrade0.8 executable at baseline fb04558. The original pointer helper and assertions remain unchanged.
- The recorded Desktop full-suite snapshot has423 failures, including missing original browser/settings/task windows, native fixture requirements and application assertions. It is not classified wholesale as an unchanged baseline and is not the latest material-tree full-suite result. Follow-up material-owner group results are recorded above; current full-suite acceptance remains outstanding.
- The Windows library's `platform::tests::test_clipboard` reads back `None` instead of its fixture ClipboardItem. Source-over, UnderBorder and all8 native frame math/dispatch fixtures pass; real system clipboard acceptance does not.
- `gpui-component-catalog.py` fails because `docs/reference-code/gpui-kit-components.html` still routes current authority to0.8/pre0.3.9 instead of0.10/pre0.3.12. The current Markdown/API references are updated; historical embedded catalog data is retained.
- `clipboard-ui-lifecycle.ps1` does not find `application.request_clipboard_export(cx)`.
- `quick-launch-lifecycle.ps1` rejects the current collapsed/expanded popup token contract.
- `ui-preview-isolation.ps1` fails locating `fn new_download_media_radio(`.

Compiled tests and source contracts do not establish physical IME, mixed-DPI focus, compositor pixels, installed-package behavior or human visual acceptance. Those checks remain unperformed.
