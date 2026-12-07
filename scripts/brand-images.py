#!/usr/bin/env python3
"""README banners and the DMG background, drawn as HTML and captured with headless Chrome.

Usage (repo root):  python3 scripts/brand-images.py <kube-shots dir>
The shots dir holds the app's own overview snapshots, overview-light.png and
overview-dark.png (2880x1764), as for website/tools/shots.py. Run scripts/brand.py first.
"""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
SITE = ROOT / "website"

SYMBOLS = re.search(r'(<symbol id="mark".*?</symbol>)\s*(<symbol id="wordmark".*?</symbol>)',
                    (SITE / "src/components/site/sprite-symbols.ts").read_text(), re.S)
SPRITE = f'<svg width="0" height="0" style="position:absolute">{SYMBOLS.group(1)}{SYMBOLS.group(2)}</svg>'
FONT = f'@font-face {{ font-family: Inter; src: url("{SITE / "src/assets/inter.woff2"}"); font-weight: 100 900; }}'

THEMES = {
    "light": dict(page="#ffffff", pane="#f3f3f1", ink="#181d16", muted="#646c60", brand_ink="#16305a",
                  mark="#4a9ae0", sliver="#a8d0f6",
                  grad="radial-gradient(80% 70% at 10% 0%, #9cc4ff, transparent 70%),"
                       "radial-gradient(70% 60% at 100% 10%, #cfe3ff, transparent 70%),"
                       "radial-gradient(90% 80% at 20% 100%, #b7dcf7, transparent 70%),"
                       "radial-gradient(80% 70% at 100% 100%, #e3efff, transparent 70%), #c8dcf6"),
    "dark": dict(page="#0b0d12", pane="#141415", ink="#f0f0f2", muted="#8e8e94", brand_ink="#b5d6f7",
                 mark="#4a9ae0", sliver="#2a6fb8",
                 grad="radial-gradient(80% 70% at 10% 0%, #1d4f8f, transparent 70%),"
                      "radial-gradient(70% 60% at 100% 10%, #16305a, transparent 70%),"
                      "radial-gradient(90% 80% at 20% 100%, #2a6fb8, transparent 70%),"
                      "radial-gradient(80% 70% at 100% 100%, #0f2547, transparent 70%), #13284a"),
}


def capture(html, out, w, h, scale):
    with tempfile.NamedTemporaryFile("w", suffix=".html", delete=False) as f:
        f.write(html)
    subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                    "--allow-file-access-from-files", f"--force-device-scale-factor={scale}",
                    f"--window-size={w},{h}", "--virtual-time-budget=2000",
                    f"--screenshot={out}", f"file://{f.name}"], check=True, capture_output=True)
    print("wrote", Path(out).relative_to(ROOT))


def banner(mode, shot):
    t = THEMES[mode]
    return f'''<!doctype html><html><head><meta charset="utf-8"><style>{FONT}
:root {{ --brand-mark: {t["mark"]}; --brand-sliver: {t["sliver"]}; }}
.m-blade {{ fill: var(--brand-mark); }} .m-sliver {{ fill: var(--brand-sliver); }}
html, body {{ margin: 0; width: 1200px; height: 630px; background: {t["page"]}; overflow: hidden; }}
.wrap {{ display: grid; grid-template-columns: 563px 1fr; gap: 10px; padding: 10px; height: 610px; }}
.copy {{ background: {t["pane"]}; border-radius: 22px; display: flex; flex-direction: column; justify-content: center;
  padding: 0 0 22px 46px; font: 500 64px/1.08 Inter, sans-serif; letter-spacing: -0.035em; color: {t["ink"]}; }}
.copy .muted {{ color: {t["muted"]}; }}
.word {{ color: {t["brand_ink"]}; width: calc(1.5em * 7433 / 3353); height: 1.5em; margin-left: 0.04em;
  vertical-align: calc(-1.5em * 1108 / 3353); }}
.art {{ position: relative; border-radius: 22px; overflow: hidden; background: {t["grad"]}; }}
.art img {{ position: absolute; left: 42px; top: 58px; width: 792px; border-radius: 12px;
  box-shadow: 0 24px 60px -18px rgba(10, 30, 70, 0.45), 0 0 0 1px rgba(0, 0, 0, 0.08); }}
</style></head><body>{SPRITE}<div class="wrap">
<div class="copy"><div>Meet <svg class="word"><use href="#wordmark"/></svg>.</div>
<div class="muted">The native, modern<br>Kubernetes IDE.</div></div>
<div class="art"><img src="{shot}"></div></div></body></html>'''


def dmg():
    t = THEMES["light"]
    h = 30  # wordmark height
    return f'''<!doctype html><html><head><meta charset="utf-8"><style>{FONT}
:root {{ --brand-mark: {t["mark"]}; --brand-sliver: {t["sliver"]}; }}
.m-blade {{ fill: var(--brand-mark); }} .m-sliver {{ fill: var(--brand-sliver); }}
html, body {{ margin: 0; width: 640px; height: 360px; background: #fff; overflow: hidden; font-family: Inter, sans-serif; }}
.head {{ position: absolute; top: 30px; left: 0; right: 0; display: flex; justify-content: center; align-items: center; gap: 14px; }}
.lock {{ display: flex; align-items: center; gap: {h * 0.12}px; color: {t["brand_ink"]}; }}
.lock .m {{ width: {h * 1.05}px; height: {h * 1.05}px; }}
.lock .w {{ width: {h * 7433 / 3353}px; height: {h}px; }}
.for {{ font-weight: 600; font-size: 21px; letter-spacing: -0.02em; color: #6b6e75; margin-top: 2px; }}
.arrow {{ position: absolute; left: 258px; top: 168px; }}
.hint {{ position: absolute; bottom: 30px; width: 100%; text-align: center; font-size: 12.5px; color: #8a8d93; }}
</style></head><body>{SPRITE}
<div class="head"><div class="lock"><svg class="m"><use href="#mark"/></svg><svg class="w"><use href="#wordmark"/></svg></div><span class="for">for macOS</span></div>
<svg class="arrow" width="124" height="34" viewBox="0 0 124 34" fill="none" stroke="#c4c6cb" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
<path d="M4 28 C 36 4, 84 4, 116 24"/><path d="M104 25 L117 25 L113 13"/></svg>
<div class="hint">Drag Qubit to Applications</div></body></html>'''


def main():
    shots = Path(sys.argv[1])
    for mode in ("light", "dark"):
        capture(banner(mode, shots / f"overview-{mode}.png"), ROOT / f"assets/banner-{mode}.png", 1200, 630, 2)
    capture(dmg(), ROOT / "Packaging/dmg-background.png", 640, 360, 1)
    capture(dmg(), ROOT / "Packaging/dmg-background@2x.png", 640, 360, 2)


if __name__ == "__main__":
    main()
