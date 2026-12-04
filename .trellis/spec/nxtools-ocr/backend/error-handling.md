# OCR errors

Evidence: `repo:rust/crates/nxtools-ocr/src/lib.rs#OcrError`, `repo:rust/crates/nxtools-ocr/src/pack.rs#install_pack`, `repo:rust/crates/nxtools-ocr/src/pipeline.rs#recognize_image_file`.

Typed `OcrError` variants (`PackNotInstalled`, `Cancelled`, `Download`, `ChecksumMismatch`, `Archive`, `Image`, `Inference`, `Io`) distinguish missing packs, user cancellation, transport/integrity failures, bad images and ONNX Runtime errors. Missing or incomplete packs fail explicitly with `PackNotInstalled` and never silently fall back to OS WinRT OCR. Checksum mismatch or cancellation removes partial staging files and preserves any previously intact installation unless uninstalled explicitly.
