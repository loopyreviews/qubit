#!/bin/sh
# Builds the browser version of the app (crates/qubit-app on gpui_web) into dist/web/, which
# `qubit-web --static dist/web` serves together with the Kubernetes API it reads through.
#   cargo build --target wasm32-unknown-unknown --profile web, then wasm-bindgen --target web,
#   then wasm-opt -Oz and .br/.gz copies (qubit-web serves those to browsers that accept them).
# Needs the wasm32-unknown-unknown target and wasm-bindgen-cli at the crate's version; wasm-opt
# (binaryen) and brotli are used when installed. QUBIT_WEB_FAST=1 skips both.
set -eu

WASM_BINDGEN_VERSION=0.2.130

root=$(cd "$(dirname "$0")/.." && pwd)
out="${1:-$root/dist/web}"
target="${CARGO_TARGET_DIR:-$root/target}"

if ! rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown; then
  rustup target add wasm32-unknown-unknown
fi
if [ "$(wasm-bindgen --version 2>/dev/null | cut -d' ' -f2)" != "$WASM_BINDGEN_VERSION" ]; then
  cargo install --locked wasm-bindgen-cli --version "$WASM_BINDGEN_VERSION"
fi

cd "$root"
cargo build -p qubit-app --bin qubit --target wasm32-unknown-unknown --profile web
rm -rf "$out"
mkdir -p "$out"
wasm-bindgen --target web --no-typescript --out-dir "$out" --out-name qubit \
  "$target/wasm32-unknown-unknown/web/qubit.wasm"
cp website/public/apple-touch-icon.png "$out/icon.png"
wasm="$out/qubit_bg.wasm"
if [ -z "${QUBIT_WEB_FAST:-}" ] && command -v wasm-opt >/dev/null; then
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    --enable-mutable-globals --enable-reference-types --enable-multivalue "$wasm" -o "$wasm.opt"
  mv "$wasm.opt" "$wasm"
fi

# Content-hashed names: qubit-web lets browsers keep these forever, and the page's loader keeps
# the wasm in Cache Storage until a build with a different hash replaces it.
hash() { shasum -a 256 "$1" | cut -c1-16; }
size=$(wc -c < "$wasm" | tr -d ' ')
wasm_name="qubit-$(hash "$wasm").wasm"
js_name="qubit-$(hash "$out/qubit.js").js"
mv "$wasm" "$out/$wasm_name"
mv "$out/qubit.js" "$out/$js_name"
sed -e "s/__QUBIT_JS__/$js_name/" -e "s/__QUBIT_WASM__/$wasm_name/" -e "s/__QUBIT_WASM_SIZE__/$size/" \
  crates/qubit-app/web/index.html > "$out/index.html"
# The loader's lockup: the brand SVGs' paths, inlined so the logo paints with the page. The page
# colours them, so their own black fill goes.
brand() { perl -0pe 's/^.*?<svg[^>]*>//s; s/<\/svg>\s*\z//s; s/ fill="#000"//g' "crates/qubit-ui/assets/brand/$1.svg"; }
FACE=$(brand mark-face) SLIVER=$(brand mark-sliver) WORD=$(brand wordmark) perl -pi -e \
  's/__QUBIT_MARK_FACE__/$ENV{FACE}/; s/__QUBIT_MARK_SLIVER__/$ENV{SLIVER}/; s/__QUBIT_WORDMARK__/$ENV{WORD}/' \
  "$out/index.html"

if [ -z "${QUBIT_WEB_FAST:-}" ]; then
  for f in "$out/$wasm_name" "$out/$js_name"; do
    gzip -9 -k -f "$f"
    if command -v brotli >/dev/null; then brotli -q 11 -k -f "$f"; fi
  done
fi
echo "qubit web: $wasm_name, $size bytes, in $out"
