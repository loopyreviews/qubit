#!/usr/bin/env python3
"""Art for the welcome tour: a soft noise gradient per step with the app floating on it, in light and
dark, drawn as HTML and captured with headless Chrome. The tour's modal shows it beside the copy.

Usage (repo root):  python3 scripts/onboarding-art.py [step name…]   (all steps, or only those named)
Reads the website's app shots (website/src/assets/shot-*.webp); writes JPEGs to
crates/qubit-ui/assets/onboarding/.
"""

import re
import sys
import subprocess
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
SHOTS = ROOT / "website/src/assets"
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
    # The agents card: the home page's keycaps, with the agents Qubit works with among them.
    ("agents", ("#c9b8ff", "#a8d4ff", "#ffc9e0", "#b8f0ff", "#dcd6fb"),
               ("#2c2366", "#13406b", "#5a1f4a", "#0f4a5c", "#120f2a")),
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


# Logos for the agents card: Loopy's harness marks (Claude, OpenAI for Codex, Meta for Muse) and the
# Qubit mark, drawn white on a cap in the maker's colour.
LOGOS = ROOT / "crates/qubit-ui/assets/agents"
SITE = (ROOT / "website/src/components/site/sprite-symbols.ts").read_text()


def symbol(name):
    """A line icon from the website's sprite, as a standalone SVG."""
    m = re.search(rf'<symbol id="{name}" viewBox="([^"]+)">(.*?)</symbol>', SITE, re.S)
    return f'<svg class="line" viewBox="{m.group(1)}">{m.group(2)}</svg>'


def logo(name):
    svg = (LOGOS / f"{name}.svg").read_text()
    return re.sub(r"<title>.*?</title>", "", svg).replace("<svg ", '<svg class="logo" ', 1)


def mark():
    svg = (ROOT / "assets/brand/mark-light.svg").read_text()
    return svg.replace("<svg ", '<svg class="logo mark" ', 1)


# (cap colour, content) row by row: four across, the agents and Qubit in the middle rows.
CAPS = [
    ("sky", "i-key"), ("mint", "i-terminal"), ("glass", "i-helm"), ("blue", "i-server"),
    ("navy", "i-lock"), ("claude", "claude"), ("mint", "i-shield"), ("blue", "i-folder"),
    ("peach", "i-route"), ("qubit", "qubit"), ("openai", "codex"), ("sky", "i-activity"),
    ("glass", "i-cube"), ("navy", "i-command"), ("meta", "muse"), ("mint", "i-history"),
    ("peach", "i-snippet"), ("blue", "i-stack"), ("navy", "i-file-code"), ("glass", "i-key"),
    ("blue", "i-bolt"), ("sky", "i-lock"), ("peach", "i-terminal"), ("navy", "i-server"),
]
CAP_COLOURS = {
    "mint": ("#8ff0c5", "#2fb08a"), "blue": ("#9fd0ff", "#2a78c8"), "peach": ("#ffd09a", "#ff7a59"),
    "navy": ("#8fb4e6", "#1d4f8f"), "sky": ("#a8e4fb", "#1593c9"), "glass": ("#e8e8f2", "#8b8ba6"),
    "claude": ("#f6b9a0", "#d0623d"), "openai": ("#77777f", "#141417"), "meta": ("#7fb8ff", "#0866ff"),
    "qubit": ("#a8d8ff", "#3b8ddb"),
}


def caps_page(blobs, dark):
    tl, tr, bl, br, base = blobs
    drop = "rgba(0,0,0,.55)" if dark else "rgba(40,40,100,.28)"
    items = []
    for colour, what in CAPS:
        c1, c2 = CAP_COLOURS[colour]
        inner = symbol(what) if what.startswith("i-") else (mark() if what == "qubit" else logo(what))
        items.append(f'<li class="cap" style="--c1:{c1};--c2:{c2}">{inner}</li>')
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
.stage {{ position: absolute; inset: 0; perspective: 1400px; overflow: hidden; }}
ul {{ position: absolute; top: 40px; left: 70px; margin: 0; padding: 0; list-style: none;
  display: grid; grid-template-columns: repeat(4, 124px); gap: 36px 34px;
  transform: rotateX(40deg) rotateZ(-24deg); transform-style: preserve-3d; }}
.cap {{ display: grid; place-items: center; width: 124px; height: 100px; border-radius: 27px;
  background:
    radial-gradient(90% 70% at 30% 20%, rgba(255,255,255,.55), transparent 60%),
    linear-gradient(150deg, var(--c1), var(--c2));
  box-shadow:
    inset 0 2px 1px rgba(255,255,255,.65),
    inset 0 -6px 12px rgba(0,0,0,.25),
    inset 0 0 0 1px rgba(255,255,255,.25),
    0 14px 0 -4px color-mix(in srgb, var(--c2) 55%, #000),
    0 30px 40px {drop}; }}
.cap svg {{ width: 42px; height: 42px;
  filter: drop-shadow(0 0 6px rgba(255,255,255,.9)) drop-shadow(0 0 14px rgba(255,255,255,.5)); }}
.line {{ fill: none; stroke: #fff; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }}
.logo {{ width: 46px; height: 46px; }}
.logo path {{ fill: #fff; }}
.mark {{ width: 52px; height: 52px; }}
.mark path[fill="#a8d0f6"] {{ fill: rgba(255,255,255,.6); }}
</style></head><body><div class="field"></div>
<div class="stage"><ul>{"".join(items)}</ul></div>
</body></html>'''


def page(shot, blobs, dark):
    if shot == "agents":
        return caps_page(blobs, dark)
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
    only = set(sys.argv[1:])
    with tempfile.TemporaryDirectory() as tmp:
        for i, (shot, light, dark) in enumerate(STEPS, start=1):
            if only and shot not in only:
                continue
            for mode, blobs in (("light", light), ("dark", dark)):
                png = Path(tmp) / f"{i}-{mode}.png"
                capture(page(shot, blobs, mode == "dark"), png)
                im = Image.open(png).convert("RGB")
                im.save(OUT / f"step{i}-{mode}.jpg", quality=84, optimize=True, progressive=True)
                print("wrote", f"step{i}-{mode}.jpg")


if __name__ == "__main__":
    main()
