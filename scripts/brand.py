#!/usr/bin/env python3
"""Qubit brand assets: the pinwheel mark, the app icon and the lockup with the wordmark.

The mark is four blades chasing round a small square. Each blade is a triangle with a
needle tip and rounded base corners, cut once from the tip into a main face and a sliver.

  App icon     white blades with a pale sliver on a blue tile
  Bare mark    blue blades; the sliver is lighter in light mode and deeper in dark mode
  Wordmark     Macintosh Skeletal "qubit" in navy (light) or pale blue (dark)

Run from the repo root (needs Pillow):  python3 scripts/brand.py
Writes assets/brand/*, assets/qubit-icon.png, assets/Qubit.icns, the app's embedded
brand SVGs, and the website's favicons and icon.
"""

import math
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw

ROOT = Path(__file__).resolve().parent.parent

# Colours.
BLUE = "#4a9ae0"          # tile, and the bare mark's blades
TILE_SLIVER = "#d6e8f9"   # sliver on the white blades of the app icon
SLIVER_LIGHT = "#a8d0f6"  # bare mark sliver, light mode
SLIVER_DARK = "#2a6fb8"   # bare mark sliver, dark mode
NAVY = "#16305a"          # wordmark, light mode
NAVY_DARK_MODE = "#b5d6f7"  # wordmark, dark mode

# Geometry on a 1024 canvas. The tile follows Apple's macOS icon grid (824 inside 1024).
TIP, BASE_B, BASE_C = (207, 323), (654, 260), (628, 413)
SPIN = 6            # degrees the whole pinwheel is turned
BASE_RADIUS = 16    # rounding of the two base corners
TIP_RADIUS = 3      # a hair of rounding so the needle tip renders cleanly
SLIVER_SHARE = 0.36  # how much of the base the sliver takes
MARK_BOX = (224, 224, 576, 576)  # x, y, w, h around the blades, for the bare mark

# Lockup proportions, as fractions of the wordmark's height (ascender top to descender).
LOCKUP_MARK, LOCKUP_GAP = 1.05, 0.12

WORDMARK_VIEWBOX = (46, -2245, 7433, 3353)


def rot(p, deg, c=(512, 512)):
    a = math.radians(deg)
    x, y = p[0] - c[0], p[1] - c[1]
    return (c[0] + x * math.cos(a) - y * math.sin(a), c[1] + x * math.sin(a) + y * math.cos(a))


def lerp(a, b, t):
    return (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t)


def rounded(poly, radii, steps=24):
    """Flatten a polygon with each corner rounded to its own radius into a point list."""
    out = []
    n = len(poly)
    for i in range(n):
        p, prev, nxt = poly[i], poly[i - 1], poly[(i + 1) % n]
        u = ((prev[0] - p[0]) / math.dist(prev, p), (prev[1] - p[1]) / math.dist(prev, p))
        v = ((nxt[0] - p[0]) / math.dist(nxt, p), (nxt[1] - p[1]) / math.dist(nxt, p))
        theta = math.acos(max(-1.0, min(1.0, u[0] * v[0] + u[1] * v[1])))
        r = radii[i]
        d = r / math.tan(theta / 2)
        # Centre of the corner's circle lies on the bisector.
        bis = (u[0] + v[0], u[1] + v[1])
        bl = math.hypot(*bis)
        h = r / math.sin(theta / 2)
        c = (p[0] + bis[0] / bl * h, p[1] + bis[1] / bl * h)
        a0 = math.atan2(p[1] + u[1] * d - c[1], p[0] + u[0] * d - c[0])
        a1 = math.atan2(p[1] + v[1] * d - c[1], p[0] + v[0] * d - c[0])
        sweep = (a1 - a0 + math.pi) % (2 * math.pi) - math.pi
        for k in range(steps + 1):
            a = a0 + sweep * k / steps
            out.append((c[0] + r * math.cos(a), c[1] + r * math.sin(a)))
    return out


def clip_half(poly, a, b, keep_left):
    """Sutherland–Hodgman: keep the part of poly on one side of the line a→b."""
    def side(p):
        s = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
        return s >= 0 if keep_left else s <= 0

    def cross_pt(p, q):
        x1, y1, x2, y2 = p[0], p[1], q[0], q[1]
        x3, y3, x4, y4 = a[0], a[1], b[0], b[1]
        den = (x1 - x2) * (y3 - y4) - (y1 - y2) * (x3 - x4)
        t = ((x1 - x3) * (y3 - y4) - (y1 - y3) * (x3 - x4)) / den
        return (x1 + t * (x2 - x1), y1 + t * (y2 - y1))

    out = []
    for i in range(len(poly)):
        p, q = poly[i], poly[(i + 1) % len(poly)]
        if side(q):
            if not side(p):
                out.append(cross_pt(p, q))
            out.append(q)
        elif side(p):
            out.append(cross_pt(p, q))
    return out


def blades():
    """Four (face, sliver) point lists. The sliver is the blade's part beyond the cut."""
    out = []
    for k in range(4):
        a, b, c = (rot(rot(p, 90 * k), SPIN) for p in (TIP, BASE_B, BASE_C))
        face = rounded([a, b, c], [TIP_RADIUS, BASE_RADIUS, BASE_RADIUS])
        m = lerp(b, c, 1 - SLIVER_SHARE)
        # Keep the side of the cut a→m that holds c.
        s = (m[0] - a[0]) * (c[1] - a[1]) - (m[1] - a[1]) * (c[0] - a[0])
        sliver = clip_half(face, a, m, keep_left=s >= 0)
        out.append((face, sliver))
    return out


def path_d(points):
    return "M" + " L".join(f"{x:.2f},{y:.2f}" for x, y in points) + " Z"


def svg(view, body, size=None):
    w, h = (size or (view[2], view[3]))
    vb = " ".join(f"{v:g}" for v in view)
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{w:g}" height="{h:g}">{body}</svg>\n'


def tile_body():
    body = f'<rect x="100" y="100" width="824" height="824" rx="186" fill="{BLUE}"/>'
    for face, sliver in blades():
        body += f'<path d="{path_d(face)}" fill="#fff"/><path d="{path_d(sliver)}" fill="{TILE_SLIVER}"/>'
    return body


def mark_body(face_fill, sliver_fill):
    body = ""
    for face, sliver in blades():
        body += f'<path d="{path_d(face)}" fill="{face_fill}"/>'
        if sliver_fill:
            body += f'<path d="{path_d(sliver)}" fill="{sliver_fill}"/>'
    return body


def wordmark_path():
    sprite = (ROOT / "website/src/components/site/sprite-symbols.ts").read_text()
    sym = re.search(r'<symbol id="wordmark"[^>]*>(.*?)</symbol>', sprite, re.S).group(1)
    return re.search(r' d="([^"]+)"', sym).group(1)


def lockup_svg(sliver_fill, word_fill):
    """Mark beside the wordmark, in wordmark units: the mark is centred on the word's box."""
    vx, vy, vw, vh = WORDMARK_VIEWBOX
    m = vh * LOCKUP_MARK
    gap = vh * LOCKUP_GAP
    top = vy + vh / 2 - m / 2
    left = vx - gap - m
    mx, my, mw, _ = MARK_BOX
    scale = m / mw
    body = (f'<g transform="translate({left:.1f},{top:.1f}) scale({scale:.5f}) translate({-mx},{-my})">'
            f'{mark_body(BLUE, sliver_fill)}</g>'
            f'<path fill="{word_fill}" d="{wordmark_path()}"/>')
    view = (left, min(top, vy), vx + vw - left, max(top + m, vy + vh) - min(top, vy))
    return svg(view, body, size=(view[2] / view[3] * 64, 64))


def raster(shapes, size, supersample=4):
    """Draw (points, hex) shapes from the 1024 canvas into a size×size RGBA image."""
    big = size * supersample
    s = big / 1024
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    for points, color in shapes:
        layer = Image.new("RGBA", (big, big), color)
        mask = Image.new("L", (big, big), 0)
        ImageDraw.Draw(mask).polygon([(x * s, y * s) for x, y in points], fill=255)
        img = Image.composite(layer, img, mask)
    return img.resize((size, size), Image.LANCZOS)


def tile_shapes():
    shapes = [(rounded([(100, 100), (924, 100), (924, 924), (100, 924)], [186] * 4, 48), BLUE)]
    for face, sliver in blades():
        shapes += [(face, "#ffffff"), (sliver, TILE_SLIVER)]
    return shapes


def icon_png(size):
    return raster(tile_shapes(), size)


def edge_to_edge_png(size):
    """The tile without the macOS grid margin, for favicons and web use."""
    big = icon_png(round(size * 1024 / 824))
    off = round(100 * big.width / 1024)
    return big.crop((off, off, off + size, off + size)) if big.width - 2 * off >= size else big.resize((size, size))


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    print("wrote", path.relative_to(ROOT))


def main():
    brand = ROOT / "assets/brand"
    write(brand / "icon.svg", svg((0, 0, 1024, 1024), tile_body()))
    write(brand / "icon-edge.svg", svg((100, 100, 824, 824), tile_body()))
    write(brand / "mark-light.svg", svg(MARK_BOX, mark_body(BLUE, SLIVER_LIGHT)))
    write(brand / "mark-dark.svg", svg(MARK_BOX, mark_body(BLUE, SLIVER_DARK)))
    write(brand / "lockup-light.svg", lockup_svg(SLIVER_LIGHT, NAVY))
    write(brand / "lockup-dark.svg", lockup_svg(SLIVER_DARK, NAVY_DARK_MODE))

    # Single-colour layers for the app: GPUI tints each SVG with one colour.
    ui = ROOT / "crates/qubit-ui/assets/brand"
    write(ui / "mark-face.svg", svg(MARK_BOX, mark_body("#000", None)))
    write(ui / "mark-sliver.svg", svg(MARK_BOX, "".join(f'<path d="{path_d(s)}" fill="#000"/>' for _, s in blades())))
    vx, vy, vw, vh = WORDMARK_VIEWBOX
    write(ui / "wordmark.svg", svg(WORDMARK_VIEWBOX, f'<path fill="#000" d="{wordmark_path()}"/>'))

    # App icon.
    icon = icon_png(1024)
    icon.save(ROOT / "assets/qubit-icon.png", optimize=True)
    print("wrote assets/qubit-icon.png")
    with tempfile.TemporaryDirectory() as tmp:
        iconset = Path(tmp) / "Qubit.iconset"
        iconset.mkdir()
        for pt in (16, 32, 128, 256, 512):
            icon_png(pt).save(iconset / f"icon_{pt}x{pt}.png")
            icon_png(pt * 2).save(iconset / f"icon_{pt}x{pt}@2x.png")
        subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(ROOT / "assets/Qubit.icns")], check=True)
    print("wrote assets/Qubit.icns")

    # Website: favicons in public/, served from the site's root.
    public = ROOT / "website/public"
    edge_to_edge_png(180).save(public / "apple-touch-icon.png", optimize=True)
    edge_to_edge_png(32).save(public / "favicon-32.png", optimize=True)
    edge_to_edge_png(256).save(public / "favicon.ico", sizes=[(16, 16), (32, 32), (48, 48)])
    shutil.copy(brand / "icon-edge.svg", public / "icon.svg")
    print("wrote website favicons and icon")

    # The sprite's <symbol id="mark">: fills come from CSS classes (the CSP blocks style attributes)
    # so each theme picks its sliver.
    paths = "".join(f'<path class="m-blade" d="{path_d(f)}"/><path class="m-sliver" d="{path_d(s)}"/>' for f, s in blades())
    symbol = f'<symbol id="mark" viewBox="{" ".join(map(str, MARK_BOX))}">{paths}</symbol>'
    sprite = ROOT / "website/src/components/site/sprite-symbols.ts"
    html = sprite.read_text()
    if '<symbol id="mark"' in html:
        html = re.sub(r'<symbol id="mark".*?</symbol>', lambda _: symbol, html, flags=re.S)
    else:
        html = html.replace('  <symbol id="wordmark"', f"  {symbol}\n  <symbol id=\"wordmark\"", 1)
    sprite.write_text(html)
    print("wrote website/src/components/site/sprite-symbols.ts mark symbol")

if __name__ == "__main__":
    main()
