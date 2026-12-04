# OCR backend

Owner: optional offline PP-OCRv5 pack download/verification/uninstall and dynamic ONNX Runtime inference (`det -> cls -> rec`); no UI, clipboard DB or background auto-OCR. Evidence: `repo:rust/crates/nxtools-ocr/src/lib.rs#OcrRecognition`, `repo:rust/crates/nxtools-ocr/src/pack.rs#install_pack`, `repo:rust/crates/nxtools-ocr/src/pipeline.rs#recognize_image_file`.

## Pre-Development Checklist
Read [architecture](../../shared/architecture.md), [engineering](../../shared/engineering.md), then [structure](directory-structure.md), [persistence](database-guidelines.md), [errors](error-handling.md), [diagnostics](logging-guidelines.md), [quality](quality-guidelines.md). Desktop invokes inference via an isolated short-lived `--clipboard-ocr-worker` subprocess returning original-image pixel quads (`OcrLine::quad`, `image_width`, `image_height`) for the pinned in-place selection overlay (`ui/ocr_overlay.rs`) so uninstall never hits DLL file locks.

## Quality Check
`cargo test -p nxtools-ocr`, optional live end-to-end download/inference smoke (`cargo test -p nxtools-ocr --test live_smoke -- --ignored --nocapture`), and Desktop `clipboard_ocr::tests` / `ui::ocr_overlay::tests` / `ui::history::menu_tests`; scoped lint/check/fmt per [verification](../../shared/verification.md). Docs-only spec-contracts. [Standards entry](../../index.md).
