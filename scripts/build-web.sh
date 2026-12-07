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
cp crates/qubit-app/web/index.html "$out/"
cp website/site/apple-touch-icon.png "$out/icon.png"
wasm="$out/qubit_bg.wasm"
if [ -z "${QUBIT_WEB_FAST:-}" ] && command -v wasm-opt >/dev/null; then
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    --enable-mutable-globals --enable-reference-types --enable-multivalue "$wasm" -o "$wasm.opt"
  mv "$wasm.opt" "$wasm"
fi
if [ -z "${QUBIT_WEB_FAST:-}" ]; then
  for f in "$wasm" "$out/qubit.js"; do
    gzip -9 -k -f "$f"
    if command -v brotli >/dev/null; then brotli -q 11 -k -f "$f"; fi
  done
fi
echo "qubit web: $(wc -c < "$out/qubit_bg.wasm" | tr -d ' ') bytes in $out"
