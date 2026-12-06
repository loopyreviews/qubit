#!/usr/bin/env bash
# Regenerates the file/folder icon table and fonts from the file-icons Atom package.
#
#   scripts/file-icons/update.sh [git ref of file-icons/atom, default master]
#
# Needs: git, node, curl, and Python 3 with fonttools + brotli (pip install fonttools brotli).
# Writes crates/qubit-ui/src/file_icons/db.rs and crates/qubit-ui/assets/fonts/file-icons/*.ttf
# (each font subset to the glyphs the table uses).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REF="${1:-master}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

git clone -q https://github.com/file-icons/atom.git "$WORK/atom"
git -C "$WORK/atom" checkout -q "$REF"
mkdir -p "$WORK/octicons"
curl -fsSL https://registry.npmjs.org/octicons/-/octicons-4.4.0.tgz | tar -xz -C "$WORK/octicons"

OUT="$ROOT/crates/qubit-ui/assets/fonts/file-icons"
mkdir -p "$OUT"
# What each source font actually contains (a few icons name glyphs their font lacks).
python3 - "$WORK" <<'PY'
import json, sys
from fontTools.ttLib import TTFont
work = sys.argv[1]
fonts = {
    "file-icons": f"{work}/atom/fonts/file-icons.woff2",
    "fontawesome": f"{work}/atom/fonts/fontawesome.woff2",
    "mfizz": f"{work}/atom/fonts/mfixx.woff2",
    "devopicons": f"{work}/atom/fonts/devopicons.woff2",
    "octicons": f"{work}/octicons/package/build/font/octicons.ttf",
}
json.dump({k: sorted(TTFont(v).getBestCmap()) for k, v in fonts.items()}, open(f"{work}/available.json", "w"))
PY

node "$ROOT/scripts/file-icons/generate.mjs" "$WORK/atom" "$WORK/octicons/package" "$WORK/available.json" \
  "$ROOT/crates/qubit-ui/src/file_icons/db.rs" "$WORK/codepoints.json"

# woff2 → TrueType holding only the glyphs in use (CoreText doesn't load woff2).
python3 - "$WORK" "$OUT" <<'PY'
import json, sys
from fontTools import subset
from fontTools.ttLib import TTFont

work, out = sys.argv[1], sys.argv[2]
sources = {
    "file-icons": f"{work}/atom/fonts/file-icons.woff2",
    "fontawesome": f"{work}/atom/fonts/fontawesome.woff2",
    "mfizz": f"{work}/atom/fonts/mfixx.woff2",
    "devopicons": f"{work}/atom/fonts/devopicons.woff2",
    "octicons": f"{work}/octicons/package/build/font/octicons.ttf",
}
used = json.load(open(f"{work}/codepoints.json"))
for name, src in sources.items():
    font = TTFont(src)
    font.flavor = None
    opts = subset.Options()
    opts.flavor = None
    opts.notdef_outline = True
    opts.name_IDs = ["*"]
    sub = subset.Subsetter(opts)
    sub.populate(unicodes=used.get(name, []))
    sub.subset(font)
    # GPUI skips any font without an "m" (it measures text with one), and icon fonts have none:
    # point "m" at an existing glyph. Nothing draws "m" in these fonts.
    cmap = font.getBestCmap()
    if 0x6D not in cmap:
        stand_in = next(iter(cmap.values()))
        for table in font["cmap"].tables:
            if table.isUnicode():
                table.cmap[0x6D] = stand_in
    # One family name per font, so the app can ask for it by name.
    family = f"Qubit FileIcons {name}"
    for rec in font["name"].names:
        if rec.nameID in (1, 4, 16):
            rec.string = family
        elif rec.nameID == 6:
            rec.string = family.replace(" ", "-")
    font.save(f"{out}/{name}.ttf")
    print(f"{name}: {len(used.get(name, []))} glyphs")
PY
echo "Updated from file-icons/atom $(git -C "$WORK/atom" rev-parse --short HEAD)"
