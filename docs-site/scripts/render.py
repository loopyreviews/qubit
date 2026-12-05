#!/usr/bin/env python3
"""Turns capture.sh's raw PNGs into the webp files the docs pages use.

Usage: python3 docs-site/scripts/render.py <raw dir> <docs-site/public/images>

- images/app/<shot>-<light|dark>.webp: the Mac app's own window, its rounded corners made
  transparent. Shots of a sheet (a modal) are cropped to the sheet and a margin of the dimmed window
  around it, so its text stays readable at the docs' column width.
- images/hero/<shot>-<light|dark>.webp: a window floating on one of the welcome tour's colour tiles
  (the palettes in scripts/onboarding-art.py), drawn as HTML and captured with headless Chrome.
- images/dashboard/<shot>-<light|dark>.webp: website/app's own screenshots (scripts/screenshots.mjs).
- Placeholders for dashboard screens that don't exist yet (setup wizard, sign-in links, Server page):
  a labelled grey card, written only when the real file is missing, so the build passes and the
  screenshot can simply replace it.
"""

import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

RAW, OUT = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
MODES = ("light", "dark")

# Inline app shots: 1600px wide (sharp at 2x in an 800px column). Sheet crops are narrower.
APP_WIDTH = 1600
QUALITY = 80
# The window's corner radius in the 2x snapshot (the app draws its window on black).
WINDOW_RADIUS = 30

APP_SHOTS = [
    # Kubernetes
    "k8s-overview", "k8s-pods", "k8s-logs", "k8s-exec", "k8s-argo",
    "k8s-workload-logs", "k8s-edit", "k8s-port-forwards", "k8s-helm-history", "k8s-plugins",
    "k8s-xray", "k8s-checks", "k8s-permissions",
    # Agents
    "agents-access",
    # SSH
    "ssh-hosts", "ssh-editor", "ssh-terminal", "ssh-sftp", "ssh-keychain", "ssh-snippets",
    "ssh-forwarding", "ssh-known-hosts", "ssh-settings", "ssh-onboarding", "ssh-unlock",
    # Organizations
    "org-members", "org-vaults", "org-policies", "org-authority", "org-audit",
    # The welcome tour
    "tour-welcome",
]
# Shots of a sheet over the window: cropped to the sheet.
SHEET_SHOTS = [
    "ssh-hostkey", "ssh-hostkey-changed", "ssh-modal-generate", "ssh-modal-forward",
    "ssh-modal-snippet", "ssh-modal-join", "ssh-modal-totp", "org-modal-invite",
    "org-modal-invite-created", "org-modal-confirm-member", "agents-approval",
]

# Hero tiles: (output name, raw app shot, light blobs, dark blobs). Blob colours are the welcome
# tour's (scripts/onboarding-art.py): top-left, top-right, bottom-left, bottom-right, base.
HEROES = [
    ("overview", "k8s-overview",
     ("#ffb38a", "#ff8fa3", "#ffd48a", "#f78fb3", "#ffc2a8"),
     ("#7a3218", "#6e1f3a", "#6b4a12", "#5e1a3f", "#3a1a24")),
    ("exec", "k8s-exec",
     ("#8fe3c0", "#b8f0d2", "#6fd1c4", "#d6f5a8", "#a5e8cc"),
     ("#0f4a3a", "#1d5c3f", "#0e4547", "#3f5a17", "#102e28")),
    ("hosts", "ssh-hosts",
     ("#e0a3f5", "#ffa8d6", "#c3a6ff", "#ffc4e1", "#e8b4f2"),
     ("#4f1f66", "#6b1f4c", "#36246e", "#5c2347", "#2a1538")),
    ("palette", "k8s-palette",
     ("#ffd66b", "#ffb36b", "#ffe9a1", "#ff9f6b", "#ffd08a"),
     ("#6b4f0f", "#6e3410", "#5c4a14", "#6b2a12", "#2e2008")),
    ("members", "org-members",
     ("#7fd4f0", "#8fb8ff", "#a0f0e0", "#b5a8ff", "#9fd8f2"),
     ("#0f4560", "#1d3a7a", "#0f4d4a", "#33286e", "#0c2438")),
]
HERO_W, HERO_H = 800, 470  # CSS px, captured at 2x

NOISE = ("url(\"data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' width='220' height='220'>"
         "<filter id='n'><feTurbulence type='fractalNoise' baseFrequency='.85' numOctaves='3' stitchTiles='stitch'/>"
         "<feColorMatrix values='0 0 0 0 .5 0 0 0 0 .5 0 0 0 0 .5 0 0 0 .6 0'/></filter>"
         "<rect width='100%' height='100%' filter='url(%23n)'/></svg>\")")

# Self-hosted screens: the setup wizard, email sign-in and the Server page, shot by
# screenshots.mjs at 1440x900 ("wide") against a fresh mock. (output name, source stem); a missing
# capture falls back to a grey card.
SELF_HOSTED = [
    ("setup-token", "setup-token-wide"),
    ("setup-account", "setup-account-wide"),
    ("setup-recovery", "setup-recovery-wide"),
    ("setup-email", "setup-email-ses-wide"),
    ("setup-test-email", "setup-test-sent-wide"),
    ("signin-email-link", "signin-magic-form-wide"),
    ("signin-magic", "signin-magic-totp-wide"),
    ("admin-server", "admin-wide"),
    ("admin-email", "admin-edit-wide"),
]
# website/app/scripts/screenshots.mjs shots the pages use: (output name, source stem).
DASHBOARD = [
    ("signin", "signin-desktop"),
    ("signin-totp", None),  # not captured by screenshots.mjs; skipped when missing
    ("members", "members-desktop"),
    ("members-menu", "members-menu-desktop"),
    ("invite", "invite-desktop"),
    ("invite-created", "invite-created-desktop"),
    ("invite-plan-required", "invite-plan-required-desktop"),
    ("remove", "remove-desktop"),
    ("billing-business", "billing-business-desktop"),
    ("billing-free", "billing-free-desktop"),
    ("billing-past-due", "billing-past-due-desktop"),
    ("audit", "audit-desktop"),
    ("account", "account-desktop"),
    ("org-switcher", "org-switcher-desktop"),
    ("no-orgs", "no-orgs-desktop"),
    ("members-phone", "members-phone"),
]
DASH_WIDTH = 1600


def save_webp(im, path, width=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    if width and im.width > width:
        im = im.resize((width, round(im.height * width / im.width)), Image.LANCZOS)
    im.save(path, "WEBP", quality=QUALITY, method=6)
    print(f"{path.relative_to(OUT.parent)}  {im.width}x{im.height}  {path.stat().st_size // 1024} KB")


def window(path):
    """The app's window with its black corners made transparent."""
    im = Image.open(path).convert("RGBA")
    mask = Image.new("L", im.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, im.width - 1, im.height - 1), WINDOW_RADIUS, fill=255)
    im.putalpha(mask)
    return im


def sheet_box(im, mode):
    """The sheet's bounds: the run of the sheet's own fill colour down the window's centre column."""
    rgb = im.convert("RGB")
    bg = (255, 255, 255) if mode == "light" else rgb.getpixel((im.width // 2, im.height // 3))
    cx = im.width // 2
    ys = [y for y in range(60, im.height - 20) if rgb.getpixel((cx, y)) == bg]
    top, bottom = min(ys), max(ys)
    row = top + 6
    xs = [x for x in range(0, im.width) if rgb.getpixel((x, row)) == bg]
    return min(xs), top, max(xs), bottom


def sheet(path, mode):
    im = Image.open(path).convert("RGB")
    l, t, r, b = sheet_box(im, mode)
    m = 72  # margin of dimmed window around the sheet, in 2x pixels
    box = (max(l - m, 0), max(t - m, 0), min(r + m, im.width), min(b + m, im.height))
    return im.crop(box)


def hero_html(shot_png, blobs, dark):
    tl, tr, bl, br, base = blobs
    ring = "rgba(255,255,255,.14)" if dark else "rgba(20,30,60,.10)"
    shadow = "0 30px 80px -20px rgba(0,0,0,.7)" if dark else "0 30px 80px -24px rgba(30,40,90,.45)"
    return f'''<!doctype html><html><head><meta charset="utf-8"><style>
html, body {{ margin: 0; width: {HERO_W}px; height: {HERO_H}px; overflow: hidden; }}
.field {{ position: absolute; inset: 0;
  background:
    radial-gradient(60% 55% at 8% 6%, {tl}, transparent 70%),
    radial-gradient(55% 55% at 96% 4%, {tr}, transparent 70%),
    radial-gradient(65% 60% at 12% 100%, {bl}, transparent 72%),
    radial-gradient(60% 65% at 100% 96%, {br}, transparent 70%),
    {base}; }}
.field::after {{ content: ""; position: absolute; inset: 0; background-image: {NOISE};
  mix-blend-mode: overlay; opacity: .5; }}
.app {{ position: absolute; left: 56px; top: 52px; width: 860px; border-radius: 11px;
  box-shadow: 0 0 0 1px {ring}, {shadow}; }}
</style></head><body><div class="field"></div><img class="app" src="file://{shot_png}"></body></html>'''


def capture(html, out_png):
    with tempfile.NamedTemporaryFile("w", suffix=".html", delete=False) as f:
        f.write(html)
    subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                    "--allow-file-access-from-files", "--force-device-scale-factor=2",
                    f"--window-size={HERO_W},{HERO_H}", "--virtual-time-budget=2000",
                    f"--screenshot={out_png}", f"file://{f.name}"], check=True, capture_output=True)


def placeholder(name, mode):
    path = OUT / "dashboard" / f"{name}-{mode}.webp"
    if path.exists():
        return
    W, H = 1600, 1000
    bg, fg, rule = ((246, 246, 244), (100, 108, 96), (220, 222, 216)) if mode == "light" else \
        ((21, 21, 23), (142, 142, 148), (44, 44, 48))
    im = Image.new("RGB", (W, H), bg)
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((24, 24, W - 25, H - 25), 28, outline=rule, width=4)
    try:
        font = ImageFont.truetype("/System/Library/Fonts/SFNS.ttf", 44)
    except OSError:
        font = ImageFont.load_default()
    text = f"Screenshot to come: dashboard/{name}-{mode}.webp"
    w = d.textlength(text, font=font)
    d.text(((W - w) / 2, H / 2 - 24), text, fill=fg, font=font)
    save_webp(im, path)


def main():
    app = RAW / "app"
    if app.is_dir():
        for shot in APP_SHOTS:
            for mode in MODES:
                save_webp(window(app / f"{shot}-{mode}.png"), OUT / "app" / f"{shot}-{mode}.webp", APP_WIDTH)
        for shot in SHEET_SHOTS:
            for mode in MODES:
                save_webp(sheet(app / f"{shot}-{mode}.png", mode), OUT / "app" / f"{shot}-{mode}.webp", 1100)
        with tempfile.TemporaryDirectory() as tmp:
            for name, shot, light, dark in HEROES:
                for mode, blobs in (("light", light), ("dark", dark)):
                    png = Path(tmp) / f"{name}-{mode}.png"
                    capture(hero_html(app / f"{shot}-{mode}.png", blobs, mode == "dark"), png)
                    save_webp(Image.open(png).convert("RGB"), OUT / "hero" / f"{name}-{mode}.webp")

    dash = RAW / "dashboard"
    if dash.is_dir():
        for name, stem in DASHBOARD:
            for mode in MODES:
                src = dash / f"{stem}-{mode}.png" if stem else None
                if src and src.exists():
                    im = Image.open(src).convert("RGB")
                    save_webp(im, OUT / "dashboard" / f"{name}-{mode}.webp", 780 if "phone" in name else DASH_WIDTH)

    for name, stem in SELF_HOSTED:
        for mode in MODES:
            src = dash / f"{stem}-{mode}.png"
            if src.exists():
                save_webp(Image.open(src).convert("RGB"), OUT / "dashboard" / f"{name}-{mode}.webp", DASH_WIDTH)
            else:
                placeholder(name, mode)


if __name__ == "__main__":
    main()
