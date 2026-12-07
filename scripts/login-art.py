#!/usr/bin/env python3
"""Art for the sign-in screens (the desktop vault login and the cloud sign-in page): glass tiles with
dot-matrix LED icons scattered on a matte floor, rendered with three.js (scripts/login-art/scene.html)
in headless Chrome, in light and dark.

Usage (repo root):  python3 scripts/login-art.py [seed]
Writes crates/qubit-ui/assets/login/art-{light,dark}.jpg and website/src/dashboard/assets/login-art-*.jpg.
"""

import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
SCENE = ROOT / "scripts/login-art/scene.html"
OUT = ROOT / "crates/qubit-ui/assets/login"
WEB = ROOT / "website/src/dashboard/assets"

# Canvas in CSS px, captured at 2x. Portrait, so it covers a half-window panel without much crop.
W, H = 760, 960


def main():
    seed = sys.argv[1] if len(sys.argv) > 1 else "11"
    OUT.mkdir(parents=True, exist_ok=True)
    WEB.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        for mode in ("light", "dark"):
            png = Path(tmp) / f"{mode}.png"
            subprocess.run([CHROME, "--headless=new", "--hide-scrollbars", "--allow-file-access-from-files",
                            "--force-device-scale-factor=2", f"--window-size={W},{H}",
                            "--virtual-time-budget=20000", f"--screenshot={png}",
                            f"file://{SCENE}?mode={mode}&seed={seed}&w={W}&h={H}"],
                           check=True, capture_output=True)
            dst = OUT / f"art-{mode}.jpg"
            Image.open(png).convert("RGB").save(dst, quality=86, optimize=True, progressive=True)
            shutil.copy(dst, WEB / f"login-art-{mode}.jpg")
            print("wrote", dst)


if __name__ == "__main__":
    main()
