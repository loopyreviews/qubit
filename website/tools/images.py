"""Site icons. Usage (repo root): python3 website/tools/images.py . website/site

Favicons come from the edge-to-edge brand squircle (assets/brand/icon-edge.svg), not the app icon,
whose macOS margin made the mark tiny in a browser tab. The SVG is rasterised once at 1024px by
headless Chrome and every size is box-filtered down from that, so each one is crisp.
"""
import os
import re
import subprocess
import sys
import tempfile

from PIL import Image

repo, out = sys.argv[1], sys.argv[2]
A = repo + "/assets/"
CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")


def render(svg: str, size: int = 1024) -> Image.Image:
    with tempfile.TemporaryDirectory() as d:
        open(f"{d}/icon.svg", "w").write(svg)
        open(f"{d}/r.html", "w").write(
            f'<!doctype html><body style="margin:0"><img src="icon.svg" width="{size}" height="{size}" style="display:block">'
        )
        subprocess.run(
            [CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars",
             "--default-background-color=00000000", f"--window-size={size},{size}",
             "--force-device-scale-factor=1", f"--screenshot={d}/out.png", f"file://{d}/r.html"],
            check=True, capture_output=True,
        )
        return Image.open(f"{d}/out.png").convert("RGBA")


def down(im: Image.Image, size: int) -> Image.Image:
    return im.resize((size, size), Image.Resampling.BOX if size <= 64 else Image.Resampling.LANCZOS)


edge_svg = open(A + "brand/icon-edge.svg").read()
edge = render(edge_svg)
# iOS rounds the corners itself and fills transparency with black, so its icon is a full square.
square = render(re.sub(r'rx="[0-9.]+"', 'rx="0"', edge_svg, count=1))

down(edge, 32).save(f"{out}/assets/favicon-32.png", optimize=True)
ico = [down(edge, n) for n in (16, 32, 48, 64)]
touch = down(square, 180).convert("RGB")
# Each twice: the pages link the copies under assets/, whose names the build hashes, so a browser
# holding an old favicon fetches the new one; the root copies answer /favicon.ico for everything else.
for d in (out, f"{out}/assets"):
    ico[-1].save(f"{d}/favicon.ico", format="ICO", sizes=[i.size for i in ico], append_images=ico[:-1])
    touch.save(f"{d}/apple-touch-icon.png", optimize=True)

# The app icon (with its margin) for the page itself: hero and download row.
app = Image.open(A + "qubit-icon.png").convert("RGBA")
app.resize((192, 192), Image.Resampling.LANCZOS).save(f"{out}/assets/icon.webp", quality=90, method=6)
