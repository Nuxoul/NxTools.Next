# OCR persistence (SQL not applicable)

Evidence: `repo:rust/crates/nxtools-ocr/src/pack.rs#default_pack_dir`, `repo:rust/crates/nxtools-ocr/src/pack.rs#install_pack`, `repo:rust/crates/nxtools-ocr/src/pack.rs#inspect_pack`, `repo:rust/crates/nxtools-ocr/src/pack.rs#uninstall_pack`.

No SQL database is used. Installed pack files live under `<data_dir>/tools/clipboard-ocr/` (`onnxruntime.dll`, `onnxruntime_providers_shared.dll`, det/cls/rec ONNX models, `ppocrv5_dict.txt`, and `manifest.json`) so existing data-directory migration carries the pack automatically. `install_pack` downloads into a hidden sibling staging directory, validates every file's SHA256 before moving files into place, and cleans staging on failure or cancellation. `inspect_pack` verifies manifest version plus presence of all required runtime/model files before reporting `installed = true`.
