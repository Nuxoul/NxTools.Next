#!/usr/bin/env python3
"""Local icon generation helper for NxTools.Next.

Reads API endpoint, model ID, and key from:
  1. Environment variables: NXTOOLS_ICON_API_KEY / NXTOOLS_ICON_BASE_URL / NXTOOLS_ICON_MODEL
  2. Local user config (outside Git): %USERPROFILE%\\.config\\nxtools-icon-gen\\config.json

Never writes secrets to stdout, history logs, or tracked repository files.

Style presets (all output true transparent RGBA PNGs, optically centered):
  - flat-glyph (default): Transparent-background minimalist flat duotone UI icon
    tuned for both light (#F4F5F7) and dark (#1C1D21) NxTools surfaces.
  - flat-badge: Minimalist flat rounded-square tile icon on a transparent canvas
    (no white outer corners), for standalone tool/app tiles.
  - flat-mono: Transparent-background monochrome minimalist flat geometric glyph.

Usage examples:
  python scripts/generate-icon.py --name mouse-gesture --subject "computer mouse with a sleek curved swipe gesture arrow arc above it"
  python scripts/generate-icon.py --name floating-orb --subject "floating sphere widget with a soft orbital ring and small corner action dot"
  python scripts/generate-icon.py --name desktop-drawer --subject "neat desktop organizer shelf tray holding two stacked folder cards"
  python scripts/generate-icon.py --name currency-exchange --subject "two overlapping coin discs with clean circular exchange arrows"
  python scripts/generate-icon.py --name mouse-gesture-badge --style flat-badge --subject "computer mouse with a curved swipe gesture arrow"
"""

from __future__ import annotations

import argparse
import base64
import datetime as dt
import json
import os
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

DEFAULT_CONFIG_PATH = Path.home() / ".config" / "nxtools-icon-gen" / "config.json"
REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT_DIR = REPO_ROOT / ".diagnostics" / "icon-gen" / "previews"
HISTORY_LOG = REPO_ROOT / ".diagnostics" / "icon-gen" / "history.jsonl"

PALETTES: dict[str, str] = {
    "monet": "soft muted Monet-impressionist dusty wisteria-slate blue (#6E82B8) primary layer with a serene semi-translucent water-lily pale mist-lavender (#C9D6EE) secondary overlapping layer, calm low-saturation tonal harmony",
    "cobalt": "refined modern cobalt blue (#3B82F6) primary layer with sleek semi-translucent frosted sky-blue (#93C5FD) secondary layer",
    "indigo": "refined modern indigo (#4F5FD8) primary layer with sleek semi-translucent soft periwinkle (#A5B4FC) secondary layer",
    "emerald": "refined modern emerald teal (#10B981) primary layer with sleek semi-translucent soft mint (#6EE7B7) secondary layer",
    "amber": "refined modern warm amber (#F59E0B) primary layer with sleek semi-translucent soft gold (#FCD34D) secondary layer",
    "violet": "refined modern violet (#8B5CF6) primary layer with sleek semi-translucent soft lavender (#C4B5FD) secondary layer",
}

STYLE_PRESETS: dict[str, dict[str, object]] = {
    "fluent-layered": {
        "padding": 0.10,
        "prompt": (
            "Ultra-clean minimalist flat UI icon in the style of modern Windows 11 Fluent Color icons "
            "and refined macOS utility apps, 100% pure transparent background. "
            "Precision geometric vector shapes with smooth optical curves and clean two-layer overlapping "
            "flat planes: {palette}, with an ultra-subtle soft tonal sheen creating clean flat visual depth "
            "without 3D rendering. Designer-grade proportions, sharp anti-aliased edges, unmistakably clear "
            "at 20px to 64px on both dark and light UI surfaces. "
            "Strictly NO outlines, NO childish clipart, NO cartoon style, NO 3D plastic, NO drop shadows, "
            "NO text, NO letters, NO numbers, NO background square."
        ),
    },
    "flat-glyph": {
        "padding": 0.10,
        "prompt": (
            "Refined minimalist flat geometric UI icon on a 100% pure transparent background, "
            "crafted like a modern macOS / Linear / Raycast / Windows 11 Fluent product icon. "
            "Crisp precision vector geometry, balanced optical weight, sleek smooth curves and clean negative-space gaps, "
            "modern minimalist flat fill (NOT chunky clipart, NOT childish, NOT thick blobby shapes). "
            "Restrained cohesive duotone palette: deep indigo-blue (#4F63E7) primary shape with crisp light-periwinkle/sky accent (#60A5FA) "
            "for secondary detail, sharp and legible at 20px to 64px on both light and dark UI surfaces. "
            "Strictly NO background card, NO box, NO outer border, NO drop shadow, NO glow, "
            "NO 3D, NO glossy highlights, NO text, NO letters, NO numbers, NO noise."
        ),
    },
    "flat-line": {
        "padding": 0.10,
        "prompt": (
            "Refined minimalist flat duotone line-and-accent UI icon on a 100% pure transparent background, "
            "matching Lucide / SF Symbols / Fluent UI Regular style for a modern desktop utility app. "
            "Uniform crisp rounded monoline strokes (consistent stroke width, clean geometric construction) "
            "in crisp indigo-slate (#5B6CE6) with subtle flat soft-accent fill (#38BDF8) on one key detail only. "
            "Balanced symmetry, generous negative space, razor-sharp at 18px to 48px on both light and dark themes. "
            "Strictly NO background card, NO container, NO border frame, NO shadow, NO gradients, NO 3D, NO text, NO numbers."
        ),
    },
    "flat-badge": {
        "padding": 0.06,
        "prompt": (
            "Minimalist flat geometric desktop app icon tile on a 100% pure transparent outer canvas. "
            "A single centered soft squircle tile filled with clean deep slate (#22252E), "
            "strictly transparent outside the rounded corners (zero white corners). "
            "Inside the tile, a refined modern Linear/Raycast-style flat vector symbol using crisp off-white (#F1F5F9) "
            "and soft indigo-blue accent (#7C8CFF), perfectly legible at 24px to 64px. "
            "Strictly NO outer drop shadow, NO 3D bevel, NO glossy reflection, NO gradients, "
            "NO text, NO letters, NO numbers, NO photorealism, NO busy details."
        ),
    },
    "flat-mono": {
        "padding": 0.10,
        "prompt": (
            "Refined minimalist monochrome flat geometric UI icon on a 100% pure transparent background, "
            "matching Apple SF Symbols / Fluent UI precision. Single solid color (#5B6CE6) clean vector silhouette "
            "with crisp negative-space cutouts, balanced optical weight, sharp at 18px to 48px. "
            "Strictly NO background card, NO frame, NO shadow, NO gradients, NO 3D, NO text, NO numbers."
        ),
    },
}


def load_config(config_path: Path) -> dict[str, str]:
    cfg: dict[str, str] = {}
    if config_path.is_file():
        cfg = json.loads(config_path.read_text(encoding="utf-8"))
    base_url = (
        os.environ.get("NXTOOLS_ICON_BASE_URL")
        or cfg.get("base_url")
        or "https://api.lowseek.ai"
    ).rstrip("/")
    model = (
        os.environ.get("NXTOOLS_ICON_MODEL")
        or cfg.get("model")
        or "gpt-image-2.5-flare"
    )
    api_key = os.environ.get("NXTOOLS_ICON_API_KEY") or cfg.get("api_key") or ""
    if not api_key:
        raise SystemExit(
            f"Missing API key. Set NXTOOLS_ICON_API_KEY or configure {config_path}."
        )
    return {"base_url": base_url, "model": model, "api_key": api_key}


def build_prompt(subject: str, style: str, palette: str, extra: str) -> str:
    template = str(STYLE_PRESETS[style]["prompt"])
    base = template.format(palette=PALETTES[palette]) if "{palette}" in template else template
    parts = [f"Icon subject: {subject.strip()}.", base]
    if extra.strip():
        parts.append(extra.strip())
    return " ".join(parts)


def http_json(url: str, api_key: str, payload: dict, timeout: int = 120) -> dict:
    body = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=body,
        method="POST",
        headers={
            "Authorization": f"Bearer {api_key}",
            "Content-Type": "application/json",
            "Accept": "application/json",
            "User-Agent": "NxTools-IconGen/1.0",
        },
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def download_bytes(url: str, timeout: int = 60) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "NxTools-IconGen/1.0"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()


def extract_image_bytes(data: dict) -> bytes:
    items = data.get("data")
    if isinstance(items, list) and items:
        first = items[0]
        if isinstance(first, dict):
            if first.get("b64_json"):
                return base64.b64decode(first["b64_json"])
            if first.get("url"):
                return download_bytes(first["url"])

    choices = data.get("choices")
    if isinstance(choices, list) and choices:
        msg = choices[0].get("message", {})
        images = msg.get("images")
        if isinstance(images, list) and images:
            img0 = images[0]
            url = (
                img0.get("image_url", {}).get("url")
                if isinstance(img0, dict)
                else None
            )
            if isinstance(url, str):
                if url.startswith("data:image/"):
                    return base64.b64decode(url.split(",", 1)[1])
                return download_bytes(url)
        content = msg.get("content")
        if isinstance(content, list):
            for part in content:
                if isinstance(part, dict):
                    url = part.get("image_url", {}).get("url")
                    if isinstance(url, str):
                        if url.startswith("data:image/"):
                            return base64.b64decode(url.split(",", 1)[1])
                        return download_bytes(url)
        if isinstance(content, str):
            m = re.search(
                r"data:image/[a-zA-Z0-9.+-]+;base64,([A-Za-z0-9+/=\s]+)", content
            )
            if m:
                return base64.b64decode(m.group(1))
            m = re.search(r"!\[[^\]]*\]\((https?://[^)\s]+)\)", content)
            if m:
                return download_bytes(m.group(1))
            m = re.search(r"(https?://\S+\.(?:png|webp|jpg|jpeg)(?:\?\S+)?)", content)
            if m:
                return download_bytes(m.group(1))

    raise RuntimeError(
        f"Unrecognized image response payload keys={list(data.keys())}"
    )


def generate_image(
    cfg: dict[str, str],
    prompt: str,
    size: str,
    transparent: bool,
) -> tuple[bytes, str]:
    base_url = cfg["base_url"]
    model = cfg["model"]
    api_key = cfg["api_key"]

    img_url = f"{base_url}/v1/images/generations"
    payload: dict = {
        "model": model,
        "prompt": prompt,
        "size": size,
        "n": 1,
    }
    if transparent:
        payload["background"] = "transparent"
        payload["output_format"] = "png"

    errors: list[str] = []
    try:
        resp = http_json(img_url, api_key, payload)
        return extract_image_bytes(resp), "images/generations"
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace")[:400]
        errors.append(f"images/generations HTTP {exc.code}: {detail}")
        if transparent and exc.code in (400, 422):
            try:
                minimal = {"model": model, "prompt": prompt, "size": size, "n": 1}
                resp = http_json(img_url, api_key, minimal)
                return extract_image_bytes(resp), "images/generations(basic)"
            except Exception as exc2:  # noqa: BLE001
                errors.append(f"images/generations(basic): {exc2}")
    except Exception as exc:  # noqa: BLE001
        errors.append(f"images/generations: {exc}")

    chat_url = f"{base_url}/v1/chat/completions"
    try:
        chat_payload = {
            "model": model,
            "messages": [{"role": "user", "content": prompt}],
        }
        resp = http_json(chat_url, api_key, chat_payload)
        return extract_image_bytes(resp), "chat/completions"
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace")[:400]
        errors.append(f"chat/completions HTTP {exc.code}: {detail}")
    except Exception as exc:  # noqa: BLE001
        errors.append(f"chat/completions: {exc}")

    raise RuntimeError("All image endpoints failed:\n  " + "\n  ".join(errors))


def postprocess_and_export(
    raw_path: Path,
    padding: float,
    export_sizes: list[int],
    canvas_size: int = 1024,
) -> tuple[list[Path], bool]:
    """Optically center transparent PNGs to uniform padding and export sized variants."""
    try:
        from PIL import Image
    except ImportError:
        return [], False

    with Image.open(raw_path) as img:
        rgba = img.convert("RGBA")
        alpha = rgba.getchannel("A")
        min_a, max_a = alpha.getextrema()
        has_alpha = min_a < 250 and max_a > 0

        if has_alpha:
            # Trim near-empty alpha dust so every icon aligns to the same optical margin
            mask = alpha.point(lambda a: 255 if a > 16 else 0)
            bbox = mask.getbbox()
            if bbox:
                cropped = rgba.crop(bbox)
                cw, ch = cropped.size
                inner = max(1, int(round(canvas_size * (1.0 - 2.0 * padding))))
                scale = min(inner / cw, inner / ch)
                nw = max(1, int(round(cw * scale)))
                nh = max(1, int(round(ch * scale)))
                resized_fg = cropped.resize((nw, nh), Image.Resampling.LANCZOS)
                canvas = Image.new("RGBA", (canvas_size, canvas_size), (0, 0, 0, 0))
                canvas.paste(
                    resized_fg,
                    ((canvas_size - nw) // 2, (canvas_size - nh) // 2),
                    resized_fg,
                )
                rgba = canvas
                rgba.save(raw_path, format="PNG")

        outputs: list[Path] = []
        for px_size in export_sizes:
            resized = rgba.resize((px_size, px_size), Image.Resampling.LANCZOS)
            out_path = raw_path.with_name(f"{raw_path.stem}-{px_size}.png")
            resized.save(out_path, format="PNG")
            outputs.append(out_path)
        return outputs, has_alpha


def record_history(entry: dict) -> None:
    HISTORY_LOG.parent.mkdir(parents=True, exist_ok=True)
    with HISTORY_LOG.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(entry, ensure_ascii=False) + "\n")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Generate unified minimalist flat UI icons for NxTools.Next."
    )
    parser.add_argument("--name", required=True, help="Output icon basename (e.g. mouse-gesture)")
    parser.add_argument("--subject", required=True, help="Visual description of the icon subject")
    parser.add_argument(
        "--style",
        choices=sorted(STYLE_PRESETS.keys()),
        default="fluent-layered",
        help="Locked style preset (default: fluent-layered)",
    )
    parser.add_argument(
        "--palette",
        choices=sorted(PALETTES.keys()),
        default="monet",
        help="Color palette for fluent-layered preset (default: monet)",
    )
    parser.add_argument("--extra", default="", help="Optional extra style/color nuance")
    parser.add_argument("--model", default=None, help="Override model ID (e.g. gpt-image-2.5-flare)")
    parser.add_argument("--size", default="1024x1024", help="Requested generation size (default: 1024x1024)")
    parser.add_argument("--padding", type=float, default=None, help="Optical margin ratio (0.0-0.3)")
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_OUT_DIR, help="Output directory")
    parser.add_argument("--config", type=Path, default=DEFAULT_CONFIG_PATH, help="Local config JSON path")
    parser.add_argument(
        "--export-sizes",
        default="32,64,128",
        help="Comma-separated PNG preview sizes if Pillow is available (empty to skip)",
    )
    args = parser.parse_args()

    cfg = load_config(args.config)
    if args.model:
        cfg["model"] = args.model.strip()
    prompt = build_prompt(args.subject, args.style, args.palette, args.extra)
    padding = (
        args.padding
        if args.padding is not None
        else float(STYLE_PRESETS[args.style]["padding"])
    )

    img_bytes, endpoint = generate_image(cfg, prompt, args.size, transparent=True)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    safe_name = re.sub(r"[^a-zA-Z0-9._-]+", "-", args.name.strip()).strip("-") or "icon"
    out_path = args.out_dir / f"{safe_name}.png"
    out_path.write_bytes(img_bytes)

    sizes = [int(s) for s in args.export_sizes.split(",") if s.strip().isdigit()]
    scaled, has_alpha = postprocess_and_export(out_path, padding, sizes)

    record_history(
        {
            "timestamp": dt.datetime.now(dt.timezone.utc).isoformat(),
            "name": safe_name,
            "model": cfg["model"],
            "endpoint": endpoint,
            "style": args.style,
            "transparent": has_alpha,
            "subject": args.subject,
            "prompt": prompt,
            "output": str(out_path),
            "bytes": out_path.stat().st_size,
            "scaled": [str(p) for p in scaled],
        }
    )

    print(
        json.dumps(
            {
                "ok": True,
                "name": safe_name,
                "style": args.style,
                "transparent": has_alpha,
                "model": cfg["model"],
                "endpoint": endpoint,
                "output": str(out_path),
                "bytes": out_path.stat().st_size,
                "scaled": [str(p) for p in scaled],
            },
            ensure_ascii=False,
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
