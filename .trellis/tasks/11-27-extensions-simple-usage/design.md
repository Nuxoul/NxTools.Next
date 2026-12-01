# Extensions simple usage design

The approved [product design](../../../docs/ui/extensions-workspace-redesign.md) owns layout, exact Chinese copy, conditional tabs, state/action rules and acceptance. [Implementation boundary and source inventory](../../../docs/ui/extensions-workspace-implementation.md) owns the affected files, compatibility and checks.

Use existing ExtensionManagerView, PackageSettingsDraft, ExtensionApplication and Root/Sheet/Dialog. Read-only projections stay beside usage/catalog. Settings navigation creates/restores draft on a deferred turn, not render. Commands/tools merge into Usage using original aliases/action callbacks. More uses released official PopupMenu and original operations. Source retains full author description, permissions and matching declarations. Package enabled intent is not runtime or proxy success.

Preserve 420-DIP Sheet, current theme/Kit0.10.0, one scroll owner, original focus return, nested modal cancellation and no synchronous cross-owner writeback. Existing operation correlation/terminal events remain; no navigation/render logs. Rollback is scoped to the presentation files and their tests; no data or schema migration.
