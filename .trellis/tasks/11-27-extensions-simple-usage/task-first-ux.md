# Task-first Extensions presentation

## Boundary

User rejects the current extension UI/UX and requests working changes. This follow-up corrects the existing plan's Detail navigation and action footer, Catalog, triggers and outcomes, and Interaction and quality acceptance; it does not advance extension runtime capability phases.

- Catalog cells retain the Other Tools tile form and one official Button activation. Show a visible destination, separate status from action, and open automatic download-only extensions with settings directly in the original editable draft.
- Installed and Needs attention remain catalog filters. Call history moves into More and has an explicit return action. More retains environment, download-link processing order, directory and retained-data management.
- Remove the redundant warning from manual ZIP path entry. Keep complete permission/trust disclosures at their actual confirmation and in Source.
- Show the package persistent-data group only for v2 runtimes that support that capability. The global retained-data entry remains reachable with no installed packages.
- Retained-data management leads with extension identity, size and available action; technical generation metadata is secondary. Preserve original paging, fresh review, restore, cleanup and cancellation.

## Components and lifecycle

Kit/Component/Base0.10.0/defaultpre0.3.12. Public Toolbar.content hosts outlined Medium32 Buttons without Toolbar.child ghost/compact adaptation. PopupMenu.item/PopupMenuItem.on_click and separator own one menu. TabBar underline/Small retains controlled selection. Catalog uses existing ListItem/Icon/Label/Tag within the original outlined Button, not nested action buttons. Detail retains Settings/Page/Group/Item/Field, Input and Switch, explicit Save/Cancel and the original 420-DIP Sheet. No palette, framework or native owner change.

Deferred view callbacks create/restore drafts through open_settings, never during render. Browsing, editing, navigation and dismissal cannot grant trust, enable, execute or write configuration. Existing focus handoff before Settings unmount, parked drafts and exact package identity remain.

## Verification

Production-render regressions must fail for a second-click-only proxy Settings route, an unsupported v1 storage entry, duplicate path-entry warning, or inaccessible advanced/history actions. Run Extensions tests serially to respect storage-host limits, the explicit native consent/Save/dismissal fixture, strict Desktop binary/tests lint, scoped formatting and source/spec gates. Inspect new actual disconnected GPUI Light/Dark/default/minimum catalog and proxy captures. Test counts and AI screenshot inspection do not constitute user or installed acceptance.

No package, install, service, installed configuration or extension execution changes.

## Verified delivery

| Check | Result |
| --- | --- |
| Extensions production interactions | 69 passed |
| Explicit visible Windows consent/Save/dismissal | 1 passed, pointer and Escape with and without Save |
| Complete Desktop suite | 2,258 passed, 4 explicit native fixtures ignored |
| HTTP integration | 10 passed |
| Desktop binary/tests Clippy | Passed with `-D warnings` |
| Scoped formatting and source/spec gates | Passed |
| Catalog and proxy Settings screenshots | 8 actual Windows captures directly inspected |

| Surface | Dark | Light |
| --- | --- | --- |
| Catalog, 1060×650 | [Image](evidence/dark-task-first-catalog.png) | [Image](evidence/light-task-first-catalog.png) |
| Catalog, 920×480 | [Image](evidence/dark-task-first-catalog-minimum.png) | [Image](evidence/light-task-first-catalog-minimum.png) |
| Proxy Settings, 1060×650 | [Image](evidence/dark-task-first-proxy-settings.png) | [Image](evidence/light-task-first-proxy-settings.png) |
| Proxy Settings, 920×480 | [Image](evidence/dark-task-first-proxy-settings-minimum.png) | [Image](evidence/light-task-first-proxy-settings-minimum.png) |

The [single-window Debug launcher](../../../artifacts/previews/extensions/Start-Preview.cmd) opens the production catalog with independent scratch configuration. Existing scene selection can isolate a capture; the capture-ready signal follows actual draws through the normal entrance, outside entity leases. Closing the single preview window exits its process. No extension code, PlatformHost or indexer is started.

## Limitations

This is source/Debug delivery, not an installed Release replacement. Screenshots cover catalog and proxy Settings; processing-order/data operations retain compiled interaction coverage. Mixed-DPI, screen-reader, installed physical interaction and user visual acceptance are separate. The earlier user-rejected presentation is not marked approved by these checks.
