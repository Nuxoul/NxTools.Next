# NxTools notification extensions on Component 0.12.0

The approved upgrade carries notification duration and optional header-action APIs onto published gpui-component 0.12.0. Archive SHA256: `c69c8be4a5f947c555bbd89867529d54166f644831898c27bfe561207633a5c7`. Apache-2.0 `LICENSE-APACHE` and original published file hashes in `NXTOOLS-UPSTREAM.json` are retained. Only `src/notification.rs` differs in implementation.

## Duration
Optional `Notification::duration(Duration)` snapshots at admission and forwards to original `ToastOptions.timeout`. Unconfigured callers retain five seconds; `autohide(false)` remains persistent; system delivery stays platform-owned. Product range 1-60/default 6 remains application policy. Official `NotificationList`/`ToastManager` owns the only clock, hover/focus pause, stack, close and animation lifecycle.

## Header action
Optional `Notification::header_action` defaults absent and places caller-owned compact content immediately before original Close in the same header. Hover or focus within the enabled header keeps controls visible through keyboard release; optional content is omitted during official Ending. Autohide, body actions and dismissal are unchanged. Upstream 0.12.0 logical inset/spacing, Close accessible name, modal layer ordering, `.detach()` system notification dismissal and `fully_visible_bounds` correction remain.

## Sources and verification
The maintained https://github.com/Nuxoul/gpui-kit fork carries the same notification source on stable v0.12.0 (`536a75ab307fbfefff02cd29c91f945a7268f19f`). NxTools consumes published crates plus this path patch.
