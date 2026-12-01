# Released component observation and bounded layout

## Official Input identity

Component0.10 `input/input.rs::render` projects accessibility onto the native editor and declares that editor as the styled frame's semantic owner. Base `input/base/mod.rs` and `test_support.rs::Registration::snapshot/find` preserve frame geometry for a component-ID query while resolving native semantics. Raw snapshots enumerate native registrations separately.

The command Input remains Medium32DIP, full-width, with one official painted frame and its existing InputState. Measurements use released `TestWindowExt::find(("input", entity_id))`. Category Input uses the same identity query, retaining role, label, containment and exact width assertions. No coordinate correction or replacement paint is used.

## Bounded source Textarea

`ui/markdown_edit.rs` owns an explicit per-viewport source-editor height. Its retained TextareaState is created in `ui/mod.rs`. Auto-growing5–12rows imposes a native minimum in Base `input/base/element.rs`, allowing long content to reach the fixed footer.

Keep the original non-auto-growing TextareaState, explicit viewport, official frame and internal scrolling. `queue07_long_text_and_resize_keep_form_footer_and_cancel_identity` retains its three native/footer containment cases and tests actual focus, Ctrl+End, final-line editing and negative internal scroll. Cancel preserves original database text and entity/focus ownership.

## Overlay clock

Component `dialog/dialog.rs` uses Base motion's background-executor clock; default SlideDown is250ms. `sheet.rs::with_animation` retains150ms ingress. GPUI0.3.12 test time is virtual; repeated draws alone do not settle motion.

Extensions fixtures draw the mounted overlay, advance virtual time250ms and draw the settled frame. Production motion, pointer/keyboard events, outlined Medium actions, paint/scroll/minimum744x430 assertions and native/deferred/generation owners remain intact.

## Recorded source-branch regression boundary

The source upgrade's integrated Desktop run had1989 passed,47 failed,1 ignored before component adapters. Baseline comparisons reproduced34 existing failures, including storage service-prefix resource-limit effects;13 stable component compatibility cases passed after the adapters. These source-branch results are not primary-project acceptance. [Main integration outcomes](../outcomes.md) records actual primary runs and remaining limits.

## Package environment baseline

The primary project's six environment tests pass5/6. `runtime_package_override_save_is_independent_from_trust_and_restores_inheritance` fails at `reachable action environment-inherit`. The preserved pre-upgrade0.8 Desktop test executable at baseline fb04558 runs that exact test and fails at the same action. This is an existing boundary failure, not evidence of a0.10 regression. The original pointer helper, save/inheritance assertions and production motion remain unchanged.
