#!/usr/bin/env python3
"""Art for the welcome tour: a soft noise gradient per step with the app floating on it, in light and
dark, drawn as HTML and captured with headless Chrome. Each step gets a main tile (with the app) and
a narrow side tile that continues the gradient, like the two art tiles on the Rex homepage.

Usage (repo root):  python3 scripts/onboarding-art.py
Reads the website's app shots (website/site/assets/shot-*.webp); writes JPEGs to
crates/qubit-ui/assets/onboarding/.
"""

import subprocess
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
SHOTS = ROOT / "website/site/assets"
OUT = ROOT / "crates/qubit-ui/assets/onboarding"

# Canvas in CSS px, captured at 2x. The main tile takes the left MAIN px, a gap, then the side tile.
W, H, MAIN, GAP = 980, 900, 690, 8

# (shot, light blobs, dark blobs): four blob colours, top-left, top-right, bottom-left, bottom-right,
# over a base. Blues from the brand, warmed at the edges the way Rex's gradients are.
STEPS = [
    ("overview", ("#8ea4f2", "#b7b4f4", "#c9c2f6", "#f4a48c", "#aab8f3"),
                 ("#24356f", "#3a2f6b", "#2c2a5e", "#7a3b3a", "#1c2550")),
    ("inspector", ("#7fb0f2", "#a9d6f7", "#bfe7e4", "#9fd9c4", "#a6c9f5"),
                  ("#173d6b", "#1d4f6e", "#1b4a4c", "#1f5a4a", "#142f52")),
    ("hosts", ("#a8a6f3", "#d3b6f2", "#9fb4f4", "#f2b2cf", "#bcb5f3"),
              ("#2c2a6b", "#4a2d63", "#22306b", "#6a2c4f", "#231f50")),
    ("palette", ("#9dbdf7", "#c4c8f6", "#ffd9a3", "#f7b998", "#b7c8f4"),
                ("#1f3b6e", "#33356a", "#6b5126", "#6e3d2b", "#1b2a52")),
    ("members", ("#7c9eee", "#a7c6f8", "#cdbaf5", "#9cc9f2", "#9bb6f2"),
                ("#16305a", "#1d4f8f", "#3a2f6b", "#1a3f6e", "#0f2547")),
]

NOISE = ("url(\"data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' width='220' height='220'>"
         "<filter id='n'><feTurbulence type='fractalNoise' baseFrequency='.85' numOctaves='3' stitchTiles='stitch'/>"
         "<feColorMatrix values='0 0 0 0 .5 0 0 0 0 .5 0 0 0 0 .5 0 0 0 .6 0'/></filter>"
         "<rect width='100%' height='100%' filter='url(%23n)'/></svg>\")")


# Full-window shots run off the tile's right edge; the close-up crops sit smaller.
PLACE = {"overview": (190, 1040), "hosts": (190, 1040), "members": (190, 1040),
         "inspector": (210, 680), "palette": (200, 820)}


def page(shot, blobs, dark):
    tl, tr, bl, br, base = blobs
    top, width = PLACE[shot]
    ring = "rgba(255,255,255,.14)" if dark else "rgba(20,30,60,.10)"
    shadow = ("0 30px 80px -20px rgba(0,0,0,.7)" if dark else "0 30px 80px -24px rgba(30,40,90,.45)")
    return f'''<!doctype html><html><head><meta charset="utf-8"><style>
html, body {{ margin: 0; width: {W}px; height: {H}px; overflow: hidden; }}
.field {{ position: absolute; inset: 0;
  background:
    radial-gradient(60% 55% at 8% 6%, {tl}, transparent 70%),
    radial-gradient(55% 55% at 96% 4%, {tr}, transparent 70%),
    radial-gradient(65% 60% at 12% 100%, {bl}, transparent 72%),
    radial-gradient(60% 65% at 100% 96%, {br}, transparent 70%),
    {base}; }}
.field::after {{ content: ""; position: absolute; inset: 0; background-image: {NOISE};
  mix-blend-mode: overlay; opacity: .5; }}
.clip {{ position: absolute; left: 0; top: 0; width: {MAIN}px; height: {H}px; overflow: hidden; }}
.app {{ position: absolute; left: 92px; top: {top}px; width: {width}px; border-radius: 14px;
  box-shadow: 0 0 0 1px {ring}, {shadow}; }}
</style></head><body><div class="field"></div>
<div class="clip"><img class="app" src="{SHOTS / f"shot-{shot}-{'dark' if dark else 'light'}.webp"}"></div>
</body></html>'''


def capture(html, out):
    with tempfile.NamedTemporaryFile("w", suffix=".html", delete=False) as f:
        f.write(html)
    subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                    "--allow-file-access-from-files", "--force-device-scale-factor=2",
                    f"--window-size={W},{H}", "--virtual-time-budget=2000",
                    f"--screenshot={out}", f"file://{f.name}"], check=True, capture_output=True)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        for i, (shot, light, dark) in enumerate(STEPS, start=1):
            for mode, blobs in (("light", light), ("dark", dark)):
                png = Path(tmp) / f"{i}-{mode}.png"
                capture(page(shot, blobs, mode == "dark"), png)
                im = Image.open(png).convert("RGB")
                main_tile = im.crop((0, 0, MAIN * 2, H * 2))
                side_tile = im.crop(((MAIN + GAP) * 2, 0, W * 2, H * 2))
                main_tile.save(OUT / f"step{i}-{mode}.jpg", quality=84, optimize=True, progressive=True)
                side_tile.save(OUT / f"side{i}-{mode}.jpg", quality=80, optimize=True, progressive=True)
                print("wrote", f"step{i}-{mode}.jpg", f"side{i}-{mode}.jpg")


if __name__ == "__main__":
    main()
