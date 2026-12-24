# Verification and remaining acceptance

## Source validation

- The 45 scoped Rust files parsed with the installed standalone Rust 1.96 formatter using standard input, edition 2024 and no child traversal. Formatting matched. This is not type checking.
- The scoped tracked diff passed `git diff --check`. The selected files, including new sources, had no conflict markers, trailing whitespace or escape characters.
- The architecture source checks passed: `spec-contracts.py` (138 documents and 15 owners), `gpui-release-contracts.py`, `markdown-editor-contracts.py` and `gpui-component-catalog.py`.
- The PowerShell parser accepted `tests/performance/mouse-gestures-idle-gpu.ps1`.

## Compiled verification (2026-12-23)

- Rust 1.96: workspace formatting, strict first-party all-target Clippy and fixed editor library Clippy passed. Workspace tests: 4,922 passed, 0 failed, 16 explicitly ignored across 186 reports. Test cases ran serially; individual concurrency and admission tests retained their parallel operations.
- The download desktop suite passed 402 cases with one opt-in Windows GPU fixture ignored. The TAR/stream coordinator returned 27 attempt results with cleanup complete and exclusive source/helper reopen confirmed. All nine build-tree wrapper tests passed, including long paths and caller environment restoration.
- Release C# capability and terminal authority gates: 4 passed, 0 skipped, 0 failed. Historical release 30 public metadata verifies against the previous trust anchor; a separate complete isolated legacy package tests recovery-only admission. No installation or service restart was performed.
- The gesture and drawer sequence passed 12 consecutive 21-case runs. Hidden-state readback precedes gesture STA retirement. Drawer recovery requires an independent Z-order retry after the combined placement retains the collapsed bottom position, then verifies topmost before and after passive reveal. Disconnect drains the delayed apply before final hide.
- Release 178 (`.diagnostics/packaging/20261223-084017-9c2180af`): unfiltered Debug C# fixtures selected and ran 1,016 cases, 908 passed, 108 environment-dependent skips, 0 failures. All 32 isolated installer scenarios passed. The release wrapper completed with exit code 0, verification enabled and 67 manifest members checked.
- Grouped download feedback waits for terminal details when the engine snapshot leads the desktop task list. Startup history stays silent. The real HTTP batch and deterministic staggered-snapshot tests both passed. Streaming cancellation and the six retained-drag lifetime modes passed against the matching archive worker.

## Remaining acceptance

Physical focus, DPI, OCR and real clipboard target restoration require separate acceptance. Storage verification uses isolated fixtures. The storage report measures logical file lengths; clipboard capacity is a separate opt-in limit on active payloads, with a soft-delete grace period.

## Windows 10 GPU comparison

Use the affected desktop and a matching package. Record the installed version and keep other GPU workloads, display layout, refresh rate and resolution unchanged. Run the read-only sampler separately for each condition; it does not toggle settings or inject input.

```powershell
.\tests\performance\mouse-gestures-idle-gpu.ps1 -Phase Disabled -Seconds 60
.\tests\performance\mouse-gestures-idle-gpu.ps1 -Phase EnabledIdle -Seconds 60
.\tests\performance\mouse-gestures-idle-gpu.ps1 -Phase Gesturing -Seconds 60
.\tests\performance\mouse-gestures-idle-gpu.ps1 -Phase PostRelease -Seconds 60 -AssertIdle
.\tests\performance\mouse-gestures-idle-gpu.ps1 -Phase Paused -Seconds 60
.\tests\performance\mouse-gestures-idle-gpu.ps1 -Phase VisualsOff -Seconds 60
```

Repeat after the normal prolonged-use trigger. Compare the DWM busiest-engine averages, peaks and consecutive samples at or above 95%. Five consecutive high samples trip the idle assertion. Missing DWM counters are not zero. Check that the first gesture after recreation is shown, the overlay is click-through and non-activating, and no overlay remains two seconds after release. A short measurement on a different OS or an unmodified package does not establish recovery.
