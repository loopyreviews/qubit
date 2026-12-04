#!/usr/bin/env python3
"""Art for the welcome tour: a soft noise gradient per step with the app floating on it, in light and
dark, drawn as HTML and captured with headless Chrome. The tour's modal shows it beside the copy.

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

# Canvas in CSS px, captured at 2x.
W, H = 690, 900

# (shot, light blobs, dark blobs): four blob colours, top-left, top-right, bottom-left, bottom-right,
# over a base. One family per step so each card has its own colour: sunset, mint, orchid, citrus, ocean.
STEPS = [
    ("overview", ("#ffb38a", "#ff8fa3", "#ffd48a", "#f78fb3", "#ffc2a8"),
                 ("#7a3218", "#6e1f3a", "#6b4a12", "#5e1a3f", "#3a1a24")),
    ("inspector", ("#8fe3c0", "#b8f0d2", "#6fd1c4", "#d6f5a8", "#a5e8cc"),
                  ("#0f4a3a", "#1d5c3f", "#0e4547", "#3f5a17", "#102e28")),
    ("hosts", ("#e0a3f5", "#ffa8d6", "#c3a6ff", "#ffc4e1", "#e8b4f2"),
              ("#4f1f66", "#6b1f4c", "#36246e", "#5c2347", "#2a1538")),
    ("palette", ("#ffd66b", "#ffb36b", "#ffe9a1", "#ff9f6b", "#ffd08a"),
                ("#6b4f0f", "#6e3410", "#5c4a14", "#6b2a12", "#2e2008")),
    ("members", ("#7fd4f0", "#8fb8ff", "#a0f0e0", "#b5a8ff", "#9fd8f2"),
                ("#0f4560", "#1d3a7a", "#0f4d4a", "#33286e", "#0c2438")),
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
.clip {{ position: absolute; left: 0; top: 0; width: {W}px; height: {H}px; overflow: hidden; }}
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
                im.save(OUT / f"step{i}-{mode}.jpg", quality=84, optimize=True, progressive=True)
                print("wrote", f"step{i}-{mode}.jpg")


if __name__ == "__main__":
    main()
