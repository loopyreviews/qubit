#!/bin/sh
# Builds crates/qubit-wasm (the vault's account creation) into src/dashboard/wasm/ for the dashboard:
#   cargo build --profile wasm --target wasm32-unknown-unknown, then wasm-bindgen --target web.
# The output is generated (gitignored). Needs the wasm32-unknown-unknown target and
# wasm-bindgen-cli at exactly the crate's wasm-bindgen version (installed here if missing).
set -eu

WASM_BINDGEN_VERSION=0.2.130

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out="$here/../src/dashboard/wasm"

# website/Dockerfile builds the WebAssembly in a Rust stage and copies it in before npm runs.
if [ "${QUBIT_WASM_PREBUILT:-}" = 1 ] && [ -f "$out/qubit_wasm_bg.wasm" ] && [ -f "$out/qubit_wasm.js" ]; then
  echo "qubit-wasm: using the prebuilt src/dashboard/wasm/"
  exit 0
fi

if ! rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown; then
  rustup target add wasm32-unknown-unknown
fi
if [ "$(wasm-bindgen --version 2>/dev/null | cut -d' ' -f2)" != "$WASM_BINDGEN_VERSION" ]; then
  cargo install --locked wasm-bindgen-cli --version "$WASM_BINDGEN_VERSION"
fi

cd "$root"
cargo build -p qubit-wasm --target wasm32-unknown-unknown --profile wasm
rm -rf "$out"
wasm-bindgen --target web --out-dir "$out" --out-name qubit_wasm \
  target/wasm32-unknown-unknown/wasm/qubit_wasm.wasm
printf '%s\n' '*' > "$out/.gitignore"
echo "qubit-wasm: $(wc -c < "$out/qubit_wasm_bg.wasm" | tr -d ' ') bytes in website/src/dashboard/wasm/"
