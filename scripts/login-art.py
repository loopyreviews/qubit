#!/usr/bin/env python3
"""Abstract art for the sign-in screens (the desktop vault login and the cloud sign-in page): bands of
colour warped into liquid marble by low-frequency turbulence, with fine grain on top. Drawn as SVG and
captured with headless Chrome, in light and dark.

Usage (repo root):  python3 scripts/login-art.py [seed]
Writes crates/qubit-ui/assets/login/art-{light,dark}.jpg and copies them to website/app/src/assets/.
"""

import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
OUT = ROOT / "crates/qubit-ui/assets/login"
WEB = ROOT / "website/app/src/assets"

# Canvas in CSS px, captured at 2x. Portrait, so it covers a half-window panel without much crop.
W, H = 760, 960

# Colour bands, top to bottom before the warp: the Qubit blues with a violet and a warm streak.
BANDS = {
    "light": ["#dfeeff", "#9cc8ff", "#4f8dff", "#b9a8ff", "#ffd2e6", "#ffe8c7", "#a8e6ff", "#5aa0ff",
              "#cfe0ff", "#8a7dff", "#ffc7a8", "#e6f2ff"],
    "dark": ["#0a1230", "#16337a", "#2f6bff", "#5a3fd6", "#c2418f", "#ff9a6b", "#1a8fd6", "#0d2a66",
             "#3a2a8a", "#7a5cff", "#1f4fc2", "#060b1f"],
}


def page(mode, seed):
    stops = BANDS[mode]
    n = len(stops) - 1
    grad = "".join(f'<stop offset="{i / n:.3f}" stop-color="{c}"/>' for i, c in enumerate(stops))
    grain = ".10" if mode == "dark" else ".08"
    return f'''<!doctype html><html><head><style>
html,body{{margin:0;width:{W}px;height:{H}px;overflow:hidden;background:{stops[0]}}}
svg{{display:block}}
</style></head><body>
<svg width="{W}" height="{H}" viewBox="0 0 {W} {H}" xmlns="http://www.w3.org/2000/svg">
<defs>
  <linearGradient id="g" x1="0" y1="0" x2="0.22" y2="0.5" spreadMethod="reflect">{grad}</linearGradient>
  <filter id="warp" x="-40%" y="-40%" width="180%" height="180%">
    <feTurbulence type="fractalNoise" baseFrequency="0.0014 0.0024" numOctaves="2" seed="{seed}" result="t"/>
    <feDisplacementMap in="SourceGraphic" in2="t" scale="900" xChannelSelector="R" yChannelSelector="G" result="d"/>
    <feGaussianBlur in="d" stdDeviation="5"/>
  </filter>
  <filter id="grain">
    <feTurbulence type="fractalNoise" baseFrequency=".9" numOctaves="3" stitchTiles="stitch"/>
    <feColorMatrix values="0 0 0 0 .5  0 0 0 0 .5  0 0 0 0 .5  0 0 0 {grain} 0"/>
  </filter>
  <radialGradient id="glow" cx="0.7" cy="0.25" r="0.7">
    <stop offset="0" stop-color="#fff" stop-opacity="{'.10' if mode == 'dark' else '.35'}"/>
    <stop offset="1" stop-color="#fff" stop-opacity="0"/>
  </radialGradient>
</defs>
<rect x="-300" y="-300" width="{W + 600}" height="{H + 600}" fill="url(#g)" filter="url(#warp)"/>
<rect width="{W}" height="{H}" fill="url(#glow)"/>
<rect width="{W}" height="{H}" filter="url(#grain)"/>
</svg></body></html>'''


def capture(html, out):
    with tempfile.NamedTemporaryFile("w", suffix=".html", delete=False) as f:
        f.write(html)
    subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                    "--force-device-scale-factor=2", f"--window-size={W},{H}",
                    "--virtual-time-budget=2000", f"--screenshot={out}", f"file://{f.name}"],
                   check=True, capture_output=True)


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 7
    out = Path(sys.argv[2]) if len(sys.argv) > 2 else OUT
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        for mode in ("light", "dark"):
            png = Path(tmp) / f"{mode}.png"
            capture(page(mode, seed), png)
            dst = out / f"art-{mode}.jpg"
            Image.open(png).convert("RGB").save(dst, quality=86, optimize=True, progressive=True)
            print("wrote", dst)
            if out == OUT:
                WEB.mkdir(parents=True, exist_ok=True)
                shutil.copy(dst, WEB / f"login-art-{mode}.jpg")


if __name__ == "__main__":
    main()
