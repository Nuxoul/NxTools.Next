# OCR diagnostics

Evidence: `repo:rust/crates/nxtools-ocr/src/pack.rs#install_pack`, `repo:rust/apps/nxtools-desktop/src/clipboard_ocr.rs#run_image_ocr_subprocess`, `repo:rust/apps/nxtools-desktop/src/clipboard.rs#start_clipboard_image_ocr`.

Pack installation, pinned OCR overlay lifecycle (`overlay_opened` / `overlay_ready` / `overlay_closed` / `copy_queued`), and subprocess recognition carry a single `correlation_id` across accepted/start, stage milestones and terminal success/cancellation/failure with elapsed milliseconds and byte/line/char counts. Never log recognized text, selected text, clipboard image contents or local user image paths, and never log per-chunk download byte ticks; emit bounded progress updates via the callback and log only file-level milestones and terminal events per [shared engineering](../../shared/engineering.md).
