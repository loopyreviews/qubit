#!/usr/bin/env python3
"""Art for the Windows installer (Packaging/windows/qubit.iss): the wizard's large side panel and
its small header logo, at every DPI scale Inno Setup picks from. Drawn like the macOS DMG
background (scripts/brand-images.py): the Qubit mark and wordmark from
crates/qubit-ui/assets/brand/ in the light theme's colours, Inter for the words, flat colours.

Usage (repo root):  python3 scripts/installer-art.py [preview dir]
Writes Packaging/windows/wizard-<scale>.bmp and wizard-small-<scale>.bmp (24-bit, what Inno Setup
reads everywhere), and, given a preview dir, a PNG contact sheet of them there.
Needs Google Chrome and Pillow.
"""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
BRAND = ROOT / "crates/qubit-ui/assets/brand"
OUT = ROOT / "Packaging/windows"
FONT = f'@font-face {{ font-family: Inter; src: url("{ROOT / "website/site/assets/inter.woff2"}"); font-weight: 100 900; }}'

# The light theme's brand colours (scripts/brand-images.py THEMES["light"]).
MARK, SLIVER, BRAND_INK, MUTED = "#4a9ae0", "#a8d0f6", "#16305a", "#6b6e75"
PANE = "#f3f3f1"

# The image areas at each DPI scale in Inno Setup 6.6 and later (its WizardImageFile and
# WizardSmallImageFile help pages), so each scale gets a picture drawn at its own size.
LARGE = {100: (202, 386), 125: (269, 515), 150: (336, 643), 175: (403, 772), 200: (430, 824),
         225: (498, 953), 250: (534, 1022)}
SMALL = {s: (n, n) for s, n in {100: 58, 125: 77, 150: 97, 175: 116, 200: 124, 225: 143, 250: 159}.items()}


def paths(name):
    """The SVG's inner paths, without their own black fill, so CSS colours them."""
    svg = (BRAND / f"{name}.svg").read_text()
    inner = re.sub(r"^.*?<svg[^>]*>|</svg>\s*$", "", svg, flags=re.S)
    return re.sub(r' fill="#000"', "", inner)


FACE, SLIVERS, WORD = paths("mark-face"), paths("mark-sliver"), paths("wordmark")


def mark(size):
    return (f'<svg width="{size:.2f}" height="{size:.2f}" viewBox="224 224 576 576">'
            f'<g fill="{MARK}">{FACE}</g><g fill="{SLIVER}">{SLIVERS}</g></svg>')


def wordmark(height):
    return (f'<svg width="{height * 7433 / 3353:.2f}" height="{height:.2f}" viewBox="46 -2245 7433 3353">'
            f'<g fill="{BRAND_INK}">{WORD}</g></svg>')


def page(w, h, body, bg):
    return f'''<!doctype html><html><head><meta charset="utf-8"><style>{FONT}
html, body {{ margin: 0; background: #fff; }}
.art {{ position: absolute; left: 0; top: 0; width: {w}px; height: {h}px; overflow: hidden; background: {bg};
  font-family: Inter, sans-serif; }}
</style></head><body><div class="art">{body}</div></body></html>'''


def large(w, h):
    """The side panel: the mark, the wordmark and "for Windows", centred a little above the middle."""
    u = w / 202  # 1 at 100%
    m, word, text = 84 * u, 36 * u, 16 * u
    body = f'''<div style="position:absolute; left:0; right:0; top:{h * 0.36 - m / 2:.2f}px; display:flex;
  flex-direction:column; align-items:center;">
  {mark(m)}
  <div style="margin-top:{26 * u:.2f}px; line-height:0">{wordmark(word)}</div>
  <div style="margin-top:{12 * u:.2f}px; font-weight:600; font-size:{text:.2f}px; letter-spacing:-0.02em;
    color:{MUTED}">for Windows</div>
</div>'''
    return page(w, h, body, PANE)


def small(w, h):
    """The header logo: the mark alone, centred on the page header's white."""
    m = min(w, h) * 0.78
    body = f'''<div style="position:absolute; left:{(w - m) / 2:.2f}px; top:{(h - m) / 2:.2f}px; line-height:0">
  {mark(m)}</div>'''
    return page(w, h, body, "#fff")


def capture(html, w, h):
    """Renders at the exact pixel size (scale factor 1) in a roomy window, then crops the art."""
    with tempfile.TemporaryDirectory() as tmp:
        src, shot = Path(tmp) / "art.html", Path(tmp) / "shot.png"
        src.write_text(html)
        subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                        "--allow-file-access-from-files", "--force-device-scale-factor=1",
                        "--window-size=1000,1200", "--virtual-time-budget=2000",
                        f"--screenshot={shot}", f"file://{src}"], check=True, capture_output=True)
        return Image.open(shot).convert("RGB").crop((0, 0, w, h))


def sheet(images, out):
    """A contact sheet of every size on a mid-grey, for looking at them all at once."""
    pad = 16
    width = sum(i.width for i in images) + pad * (len(images) + 1)
    height = max(i.height for i in images) + pad * 2
    canvas = Image.new("RGB", (width, height), (128, 128, 128))
    x = pad
    for i in images:
        canvas.paste(i, (x, pad))
        x += i.width + pad
    canvas.save(out)
    print("wrote", out)


def main():
    preview = Path(sys.argv[1]) if len(sys.argv) > 1 else None
    made = {"large": [], "small": []}
    for kind, sizes, draw, stem in (("large", LARGE, large, "wizard"), ("small", SMALL, small, "wizard-small")):
        for scale, (w, h) in sizes.items():
            img = capture(draw(w, h), w, h)
            out = OUT / f"{stem}-{scale}.bmp"
            img.save(out, "BMP")  # RGB → 24-bit BMP
            made[kind].append(img)
            print("wrote", out.relative_to(ROOT))
    if preview:
        preview.mkdir(parents=True, exist_ok=True)
        sheet(made["large"], preview / "installer-wizard.png")
        sheet(made["small"], preview / "installer-wizard-small.png")


if __name__ == "__main__":
    main()
