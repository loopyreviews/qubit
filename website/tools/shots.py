"""Homepage screenshots: crops and resizes the app's own snapshot PNGs into site/assets/shot-*.webp.

Usage: python3 tools/shots.py <kube-shots dir> <ssh-shots dir>

The snapshots come from the app itself (2880x1764, light and dark):
  QUBIT_CONTEXT=demo QUBIT_MODE=<light|dark> QUBIT_SIZE=1440x900 QUBIT_SNAPSHOT=<png> [QUBIT_VIEW=…] qubit
  scripts in the repo produce the SSH ones (QUBIT_SSH_DEMO=1, QUBIT_SSH_VIEW=…).
"""

import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

kube, ssh = Path(sys.argv[1]), Path(sys.argv[2])
out = Path(__file__).resolve().parent.parent / "site" / "assets"
out.mkdir(parents=True, exist_ok=True)

# name: (source dir, source stem, crop box in 2880x1764 pixels or None, output width)
SHOTS = {
    "overview": (kube, "overview", None, 1800),
    "inspector": (kube, "exec", (1836, 96, 2864, 1740), 760),
    "pods": (kube, "pods", None, 2000),
    "palette": (kube, "palette", (700, 130, 2240, 1180), 1400),
    "hosts": (ssh, "hosts", None, 1600),
    "nodes": (kube, "nodes", None, 1600),
    "members": (ssh, "members", None, 1600),
    "sftp": (ssh, "sftp", None, 1600),
}

for name, (src, stem, box, width) in SHOTS.items():
    # The tilted pods shot sits on an obsidian tile in both themes.
    for mode in (("dark",) if name == "pods" else ("light", "dark")):
        im = Image.open(src / f"{stem}-{mode}.png").convert("RGB")
        if box:
            im = im.crop(box)
        h = round(im.height * width / im.width)
        im = im.resize((width, h), Image.LANCZOS)
        path = out / f"shot-{name}-{mode}.webp"
        im.save(path, quality=84, method=6)
        print(f"{path.name}: {width}x{h}, {path.stat().st_size // 1024} KB")

# Open Graph card (1200x630): the overview window on the pastel gradient.
W, H = 1200, 630
card = Image.new("RGB", (W, H), (226, 235, 248))
for (cx, cy), colour, r in [((0.12, 0.08), (182, 214, 255), 0.6), ((0.9, 0.12), (189, 238, 219), 0.6),
                            ((0.18, 1.0), (207, 227, 255), 0.7), ((1.0, 0.95), (255, 230, 176), 0.65)]:
    m = Image.new("L", (W, H), 0)
    R = int(r * W * 0.55)
    ImageDraw.Draw(m).ellipse((cx * W - R, cy * H - R, cx * W + R, cy * H + R), fill=255)
    card = Image.composite(Image.new("RGB", (W, H), colour), card, m.filter(ImageFilter.GaussianBlur(160)))
shot = Image.open(out / "shot-overview-light.webp").convert("RGBA")
sw = 1000
shot = shot.resize((sw, round(shot.height * sw / shot.width)), Image.LANCZOS)
mask = Image.new("L", shot.size, 0)
ImageDraw.Draw(mask).rounded_rectangle((0, 0, shot.width - 1, shot.height - 1), 14, fill=255)
shot.putalpha(mask)
x, y = 150, 90
shadow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
ImageDraw.Draw(shadow).rounded_rectangle((x, y + 20, x + sw, y + shot.height + 20), 14, fill=(30, 45, 80, 80))
card = card.convert("RGBA")
card.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(28)))
card.alpha_composite(shot, (x, y))
card.convert("RGB").save(out / "og.jpg", quality=86, optimize=True, progressive=True)
print("og.jpg")
