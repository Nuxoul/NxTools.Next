# Upgrade compatibility inventory

Verified 2026-11-20 by source inspection; test names below are run targets, not results.
Product source prefix: `rust/apps/nxtools-desktop/src/`.

## Required released API adaptations
- Published gpui-pre 0.3.12 `src/interactive.rs:522` defines ScrollEvent with position, delta, modifiers, touch_phase and source; ScrollSource defaults Pointer. At line 542 ScrollWheelEvent is a deprecated alias. ScrollEvent::to_platform_input emits PlatformInput::Scroll.
- Published `src/platform/keystroke.rs:527` defines Modifiers::secondary(&App), using current platform_info. The pinned editor `src/element.rs:773,793` has the two old calls; these own secondary-click link following and link hover. Product Button.secondary() calls are unrelated variants and remain unchanged.
- The product has 70 scroll event literals, 59 already using defaults. Eleven complete four-field constructors require the new source/default:
  - downloads/polish_tests.rs:1603,1868,2566,3374
  - downloads/tests.rs:1873
  - main_window/floating_assistant_tests.rs:165
  - main_window/clipboard_page/kit_migration_tests.rs:458,601
  - network_settings/kit_migration_tests.rs:816
  - notifications/presentation_tests.rs:356
  - tools/markdown_reader/tests.rs:27
- Editor Cargo.toml:36–44 has old normal AND dev dependency pins. The editor shares App/entities with the product; a second old framework graph is not compatible.
- Editor original manifest hash and the complete passive element hash currently reject these required adaptations. Preserve original metadata and reverse only exact approved pins/two modifier substitutions before existing hash comparison.

## Active source gates and authority
- tests/architecture/gpui-release-contracts.py: versions, new vendor paths, active tree, narrow patch behavior and provenance.
- tests/architecture/gpui-component-catalog.py: current pin and release route only; preserve historical data.
- tests/architecture/markdown-editor-contracts.py: exact dependency/API reversal plus original passive/lowbit/serializer checks.
- tests/architecture/ui-preview-isolation.ps1:88–89: active Windows backend path.
- tests/architecture/graphite-theme-contracts.py:8: active Component schema path.
- tests/architecture/approved-icons.py:204–205: active backend source paths.
- THIRD_PARTY_NOTICES.md:29–43,319: current versions/license/patch paths and highlighting attribution.
- Current authority entry points: AGENTS.md, .trellis/spec/index.md, shared architecture/component-selection/UI authority, Desktop backend index/experience contracts, docs/reference-code/README.md, release/table/index/viewer current wrappers, Markdown editor/Graphite/notifications/GPUI references and tests/native/README.md.
- Current released-source lookup claims in feature notes require verification or explicit routing to the new release note, not blanket version replacement. Preserve dated evidence in prior task outcomes/audits, historical vendors, catalog JSON/embedded viewer inventory, original editor docs/lock and earlier release notes.

## Compiled regression targets
- Notification filters: notification_duration_, notification_header_copy_button_, notification_copy_. Include notifications/screen/tests.rs prepare/frame/reveal/reuse/exit and network_settings/notification_tests.rs duration save/failure.
- Original Component tests: header_action_is_optional_and_preserves_autohide_policy; closing_toast_stays_mounted_until_its_transition_finishes. Preserve raw five-second default, group remaining-time pause and keyboard-focused header visibility.
- Passive preview: clipboard_preview_presentation_tests.rs first-step ACK ordering/failure/reuse/old HWND/real-size-before-reveal; Quick Launch keyboard_navigation_retains_focus_after_first_preview_frame plus reuse/offscreen tests; UI input_repair_activation_restores_search_but_editing_keeps_its_input and idle_preview_ generation tests.
- Editor: nxtools_passive_click_preserves_primary_focus_and_document; nxtools_default_interactive_editor_still_focuses_and_edits. Full library suites commands/host/projection/props/repro/round_trip/undo/view, especially IME/cancelled IME/readonly/culling/caret scroll/platform input/d14_hover_and_secondary_click_on_link.
- Product Markdown: markdown_unified_, markdown_save_, rich_preview_, markdown_reader_, feedback_preview_long_markdown_real_wheel_reaches_content. The standalone Markdown reader uses built-in TextView and is separate from the vendored block editor.
- Static lifecycle: clipboard-lifecycle.ps1, clipboard-ui-lifecycle.ps1 and its mutation tests, quick-launch-lifecycle.ps1, ui-preview-isolation.ps1; notification-frame-pacing.py retains source cadence checks.

## Separately authorized acceptance
`tests/native/gpui-kit-acceptance.ps1` uses Mode quick/clipboard with AuthorizeNative. Its real HWND message-policy toggle/client/UIA checks are not source or TestWindow evidence. Physical IME, drag/selection/scroll, mixed DPI, real passive focus, reader, installed package and user acceptance are not part of the default source/compiled run.
