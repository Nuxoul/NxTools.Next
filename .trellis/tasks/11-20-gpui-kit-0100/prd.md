# Upgrade gpui-kit to 0.10.0

## Goal
Synchronize upstream framework fixes into the maintained component fork and NxTools desktop dependency graph, preserving existing product interactions and local extensions.

## Background
- At initial inspection the workspace was clean on `main`, commit `fb04558e84cc1d55e2d07a527a52a1eaf9621374`; `Cargo.toml:33` pins Kit 0.8.0 and `Cargo.toml:84` selects Component 0.8.0 / Windows backend 0.3.9 local patches. Subsequent parallel installer/packaging edits are outside this task.
- Live GitHub and crates.io confirm 0.10.0 as the latest stable Kit/Base/Component/Assets release on 2026-11-20. Its published manifest selects gpui-pre 0.3.12, not standalone 0.3.13.
- The product consumes published crates plus local path patches, not fork main. `Nuxoul/gpui-kit` main is `edffc53bf292487a26039a3db435c3d1482770de`, with four downstream commits and 235 upstream commits to v0.10.0.
- `docs/reference-code/gpui-kit-080.md:31` records notification duration/header-action and live Windows no-activate policy. `docs/reference-code/markdown-editor.md:3` records the independently pinned editor and its passive-rendering/stable-lowbit/serializer exceptions.

## Requirements
- R1: Synchronize `Nuxoul/gpui-kit` with stable upstream v0.10.0, preserving downstream notification APIs and both histories through a normal merge and non-force publication.
- R2: Upgrade the actual primary project `D:\Code\NxTools.Next-main` on `main` to the complete 0.10.0 stack and default gpui-pre 0.3.12 backend. Preserve product0.7.4, newer main commits and all parallel uncommitted work. Kit remains the desktop's sole direct framework dependency; Fast remains disabled.
- R3: Carry approved Component notification, five-file Base editor-host, two-file core and four-file Windows amendments into fresh licensed versioned vendors. Historical vendors remain inactive; existing material work is preserved.
- R4: Adapt the existing pinned Markdown editor and product API calls only where required by the new stack. Preserve passive mode, immutable source bytes, save/cancel behavior, input/focus/scroll and deferred entity ownership.
- R5: Update active source/lock/provenance contracts and authority documents without relabeling historical component catalog evidence as a fresh visual audit.
- R6: Report primary-project source, compiled and native/user-interaction verification separately. Do not overwrite or launch a packaged release, install services or push product origin.

## Acceptance Criteria
- AC1 (R1): Published fork integration contains v0.10.0 and retains notification duration/header-action behavior; remote state is read back and reported only if publication actually completes.
- AC2 (R2): The primary manifest, lockfile and enabled Windows dependency tree contain one coherent0.10.0/pre0.3.12 stack with no active Fast backend. Product0.7.4 and unrelated changes remain intact.
- AC3 (R3, R5): Framework provenance restricts Component/Base/core/Windows implementation deltas to the exact1/5/2/4-file union; independent published-source comparison and original editor provenance pass.
- AC4 (R4): Relevant notification, Markdown, clipboard/Quick Launch, focus and lifecycle regressions pass; desktop compilation/tests and scoped strict lint have recorded actual results. Original duration/pause/copy-once, hidden passive preview reuse and stale-result handling remain intact.
- AC5 (R5, R6): Current documentation identifies the selected stack and retained APIs; documentation gates pass. Physical IME, DPI, actual native focus, installed package and user acceptance remain explicitly separate from source/compiled results.

## Technical Notes
The existing editor revision and model remain pinned. Required compatibility includes dependency/dev-dependency pins, two secondary(cx) calls and the released ScrollEvent name/source/PlatformInput APIs. Exact source-reversal checks constrain editor adaptations. Detailed release identities, component selection, preserved lifecycle contracts, validation and rollback are in design.md and implement.md.

## Out of Scope
Product layout redesign, new controls/features, Fast/JS Shell/WebView activation, unrelated dependency upgrades, editor replacement, packaging, installation, real service operations, product-origin publication, and release/native/user acceptance claims.
