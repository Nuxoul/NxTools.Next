# GitHub proxy request compatibility

## Result

The bundled public GitHub proxy accepts and discards User-Agent headers added by the downloader before resolution. Every other request header, Cookie and Referrer still rejects. Consent remains an explicit saved boolean. Successful output uses the existing resolver `value.context` field with empty headers and null Cookie/Referrer.

The sample implementation, subprocess regressions, permission/README copy, protocol example and Desktop resolver test module are updated. Global HTTP policy, runtime publication, registry, trust, persistence and native owners are unchanged. Existing package ID, settings keys/defaults and manifest version remain unchanged; replacement uses normal immutable content review and approval.

## Boundary evidence

- `new_download_view.rs` creates manual requests without credentials.
- `nxtools-core::DEFAULT_DOWNLOAD_USER_AGENT` supplies the ordinary default.
- `DownloadHttpPolicy::apply_to_request` runs before the extension resolver in `engine/resolution.rs`.
- Desktop `ResolverOutput` accepts `url/file_name/context/valid_for_ms` and denies unknown fields. Runtime preserves the handler value.
- The staged sample JSONL process feeds the production Desktop resolver and real DownloadEngine queue-only submission. The test asserts the actual Core default User-Agent at the handler boundary, persisted rewritten URL, empty effective credential context, original request provenance and one durable resolver stage.

## Verification

| Check | Result |
| --- | --- |
| Python sample subprocess suite | 14 passed |
| Desktop resolver/real engine regressions | 3 passed, including the reported Sarasa release URL with default headers |
| Bundled source/archive/immutable import and embedded-resource tests | 2 passed |
| Desktop binary/tests strict Clippy | Passed with `-D warnings` |
| Changed Rust formatting | Passed |
| Spec contracts | Passed, 132 documents / 14 owners |
| Scoped diff whitespace | Passed |
| Fixed sample ZIP | All 5 manifest-declared files match source byte for byte |

All Cargo commands use one build lane with CARGO_BUILD_JOBS=1, CARGO_INCREMENTAL=0 and RUSTFLAGS=-C codegen-units=256.

## Delivery

`artifacts/extension-examples/github-public-proxy-fixed.zip` contains only the corrected example. Import it through Extensions and confirm replacement; review and approve the changed code, enable it, and verify saved third-party consent and proxy address. Create a new download; its task details URL must start with the configured proxy address. Existing tasks are not rewritten.

## Limitations

No installed extension/configuration/task was rewritten by the assistant. The user explicitly replaced the registered package through normal import; sanitized read-back confirmed its declared code matches the repaired sample. Saved consent remains enabled after reopening Settings. The Desktop settings-completion focus handoff is repaired in source; installed dismissal acceptance is recorded separately in [the focus follow-up](consent-sheet-focus.md). Local process/queue coverage does not exercise the Windows native broker or certify external mirror availability. No application Release package, installer, service operation or external HTTP request was performed by the assistant. The full Desktop suite was not rerun for this sample change; the earlier UI suite remains recorded separately in outcomes.md.
