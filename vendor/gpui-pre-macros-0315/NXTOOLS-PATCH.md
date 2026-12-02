# NxTools Rust 1.96 compatibility patch on gpui-pre-macros 0.3.15

Source: published `gpui-pre-macros` 0.3.15 (Apache-2.0), archive SHA256 `e3d500811c41dcf9da2f441e3f649835ee759783be180e4086a09abfda790417`.

Only `src/derive_inspector_reflection.rs` differs: replaces one `line.trim_prefix(' ')` call
(unstable on Rust 1.96.0) with equivalent `line.strip_prefix(' ').unwrap_or(&line)` so the
repository retains its pinned Rust 1.96.0 toolchain and archive SFX standard-library notices.
