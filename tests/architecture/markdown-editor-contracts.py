#!/usr/bin/env python3
"""Markdown editor 0.5.1 provenance and integration source guard; not visual/native acceptance."""
import hashlib
import json
from itertools import product
from pathlib import Path
import tomllib
import re

root = Path(__file__).resolve().parents[2]
vendor = root / "vendor/gpui-kit-markdown-editor-051"
metadata = json.loads((vendor / "NXTOOLS-UPSTREAM.json").read_text("utf-8"))
workspace = tomllib.loads((root / "Cargo.toml").read_text("utf-8-sig"))["workspace"]
build = (root / "scripts/build.ps1").read_text("utf-8-sig")

assert "cargo clippy --workspace --all-targets --exclude gpui-kit-markdown-editor --jobs 1 -- -D warnings" in build, "first-party all-target strict lint must retain its scope"
assert "cargo clippy -p gpui-kit-markdown-editor --lib --jobs 1 -- -D warnings" in build, "fixed editor library must retain strict lint"
dep = workspace["dependencies"]["gpui-kit-markdown-editor"]
assert dep["path"] == "vendor/gpui-kit-markdown-editor-051", "product must retain the vendored 0.5.1 editor path dependency"
assert dep.get("default-features") is False, "default syntect must remain disabled"
assert dep.get("features") == ["gpui-pre"], "editor must select gpui-pre backend only"

assert metadata["version"] == "0.5.1"
assert metadata["revision"] == "ccaa837a3d4e0ef7a0818a2fd8212e439d72133f"
assert metadata["modified_files"] == ["src/element.rs", "src/cull.rs", "src/serialize.rs"]
for name, digest in metadata["files"].items():
    if name not in metadata["modified_files"]:
        assert hashlib.sha256((vendor / name).read_bytes()).hexdigest() == digest, name
actual = {p.relative_to(vendor).as_posix() for p in vendor.rglob("*") if p.is_file()}
assert actual - set(metadata["files"]) == {"NXTOOLS-UPSTREAM.json", "NXTOOLS-PATCH.md"}
assert (vendor / "LICENSE-APACHE").is_file()

# Exact reversible check for cull.rs (3 stable lowbit substitutions for Rust 1.96.0)
cull = (vendor / "src/cull.rs").read_text("utf-8")
assert "isolate_lowest_one" not in cull
assert cull.count("i & i.wrapping_neg()") == 3
original_cull = metadata["files"]["src/cull.rs"]
restored_cull = cull.replace("(i & i.wrapping_neg())", "(i.isolate_lowest_one())").replace("i & i.wrapping_neg()", "i.isolate_lowest_one()")
assert hashlib.sha256(restored_cull.encode()).hexdigest() == original_cull, "cull delta exceeds three approved substitutions"

# Exact reversible check for serialize.rs (1 equivalent clippy boolean)
serialize = (vendor / "src/serialize.rs").read_bytes()
old = b'''            body.push_str(
                if spread || bare_nested || (!is_list && !prev_is_list) || prev_is_list {
                    "\\n\\n"
                } else {
                    "\\n"
                },
            );'''
new = b'''            body.push_str(if spread || bare_nested || !is_list || prev_is_list {
                "\\n\\n"
            } else {
                "\\n"
            });'''
assert serialize.count(new) == 1 and old not in serialize, "serialize must contain exactly one approved expression/format patch"
assert hashlib.sha256(serialize.replace(new, old)).hexdigest() == metadata["files"]["src/serialize.rs"], "serialize delta exceeds one approved expression/format patch"
for spread, bare_nested, is_list, prev_is_list in product((False, True), repeat=4):
    assert (spread or bare_nested or (not is_list and not prev_is_list) or prev_is_list) == (spread or bare_nested or not is_list or prev_is_list)

# Passive mode invariants in element.rs
element = (vendor / "src/element.rs").read_text("utf-8")
for token in ["pub fn passive(", "Role::Document", ".when(!self.passive", "if self.passive {", "cx.propagate()", "mod nxtools_passive_tests"]:
    assert token in element, token

# Four production seams remain routed through markdown_document / markdown_edit
for path in ["ui/history.rs", "ui/preview_rich.rs", "quick_launch/preview.rs", "ui/markdown_edit.rs"]:
    source = (root / "rust/apps/nxtools-desktop/src" / path).read_text("utf-8")
    assert "TextView::" not in source, path
    assert "markdown_" in source or "markdown_document" in source, path

print("PASS markdown editor 0.5.1: 67 original files (64 untouched); passive element, 3 stable lowbits, 1 equivalent serializer (16 cases); four production seams")
print("Scope: provenance/source only; compiled interaction, real HWND/IME/DPI/user acceptance separate.")
