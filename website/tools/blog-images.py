"""Blog images. Usage (repo root): python3 website/tools/blog-images.py

1. Copies the app screenshots the posts use from the docs (website/public/docs/images/app/<name>-{light,dark}.webp,
   1600x1013 window captures with transparent corners) to website/src/assets/blog-<name>-*.webp.
2. Renders each post's social card (website/src/assets/og-<slug>.jpg, 1200x630): the post's
   gradient, the Qubit lockup, the post's title and its cover screenshot, drawn by headless Chrome.

The gradients mirror the .g-* classes in src/styles/gradients.css (light values).
"""
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
SITE = ROOT / "website" / "src" / "assets"
CONTENT = ROOT / "website" / "src" / "content"
SHOTS = ROOT / "website" / "public" / "docs" / "images" / "app"
CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")

def frontmatter(path):
    """A post's frontmatter: one `key: "JSON string"` per line, as the posts are written."""
    head = path.read_text().split("---\n")[1]
    return {k: json.loads(v) for k, v in re.findall(r'^(\w+): (".*")$', head, re.M)}


posts = [{"slug": f.stem, **frontmatter(f)} for f in sorted((CONTENT / "blog").glob("*.mdx"))]

# Every screenshot a post, landing page or card names.
names = {p["cover"] for p in posts}
for f in CONTENT.glob("*/*.mdx"):
    names |= {frontmatter(f)["cover"]} | set(re.findall(r'<Shot\s+name="([a-z0-9-]+)"', f.read_text()))

for name in sorted(names):
    for mode in ("light", "dark"):
        src = SHOTS / f"{name}-{mode}.webp"
        size = Image.open(src).size
        assert size == (1600, 1013), f"{src} is {size}, expected 1600x1013"
        shutil.copyfile(src, SITE / f"blog-{name}-{mode}.webp")
print(f"copied {len(names)} screenshots")

# (g1, g2, g3, g4, base): sky, mint, ice and butter blobs, as .pearl draws them.
GRADIENTS = {
    "sky": ("#b6d6ff", "#bdeedb", "#cfe3ff", "#ffe6b0", "#e2ebf8"),
    "mint": ("#a8ecd0", "#bfe3ff", "#d3f5e4", "#fff0b0", "#e2f4ec"),
    "peach": ("#ffc9ad", "#ffe7a0", "#ffd3e0", "#c4d9ff", "#fbe8de"),
    "lilac": ("#d4c6ff", "#c3ddff", "#f3d0f2", "#ffe2b8", "#ebe5fb"),
    "dusk": ("#a9c4ff", "#ffc6d4", "#c6baff", "#ffdfa3", "#e4e3f7"),
}

lockup = (ROOT / "assets" / "brand" / "lockup-light.svg").read_text()
font = (SITE / "inter.woff2").as_uri()

for post in posts:
    g1, g2, g3, g4, base = GRADIENTS[post["gradient"]]
    shot = (SITE / f"blog-{post['cover']}-light.webp").as_uri()
    html = f"""<!doctype html><meta charset="utf-8"><style>
@font-face {{ font-family: Inter; font-weight: 400 600; src: url("{font}") format("woff2"); }}
html, body {{ margin: 0; width: 1200px; height: 630px; overflow: hidden; }}
body {{
  position: relative; font-family: Inter, sans-serif; color: #16305a;
  background:
    radial-gradient(55% 60% at 12% 8%, {g1} 0%, transparent 70%),
    radial-gradient(60% 55% at 90% 12%, {g2} 0%, transparent 70%),
    radial-gradient(70% 60% at 18% 100%, {g3} 0%, transparent 72%),
    radial-gradient(60% 65% at 100% 95%, {g4} 0%, transparent 70%),
    {base};
}}
.lockup {{ position: absolute; left: 64px; top: 60px; height: 46px; }}
.lockup svg {{ height: 46px; width: auto; display: block; }}
h1 {{
  position: absolute; left: 64px; bottom: 64px; width: 400px; margin: 0;
  font-size: 64px; font-weight: 600; line-height: 1.02; letter-spacing: -0.035em;
}}
img {{
  position: absolute; left: 500px; top: 120px; width: 860px; border-radius: 14px;
  box-shadow: 0 0 0 1px rgba(24, 29, 22, 0.1), 0 30px 70px -18px rgba(30, 45, 80, 0.38);
}}
</style>
<div class="lockup">{lockup}</div>
<h1>{post["title"]}</h1>
<img src="{shot}">
"""
    with tempfile.TemporaryDirectory() as d:
        page = Path(d) / "og.html"
        page.write_text(html)
        png = Path(d) / "og.png"
        subprocess.run(
            [CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--allow-file-access-from-files",
             "--window-size=1200,630", "--force-device-scale-factor=1", "--virtual-time-budget=3000",
             f"--screenshot={png}", page.as_uri()],
            check=True, capture_output=True,
        )
        Image.open(png).convert("RGB").save(SITE / f"og-{post['slug']}.jpg", quality=88, optimize=True, progressive=True)
    print(f"og-{post['slug']}.jpg")
