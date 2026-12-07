#!/usr/bin/env bash
# Regenerates every screenshot and render in website/public/docs/images from the real app and the real
# dashboard, so the docs never show a mock-up.
#
#   website/tools/docs-screenshots/capture.sh            # everything
#   ONLY=app website/tools/docs-screenshots/capture.sh   # app | dashboard | render (render reuses the last raw PNGs)
#
# Needs: macOS, Rust (cargo), Node 24+, Google Chrome, Python 3 with Pillow.
#
# 1. app: builds qubit-app and qubit-server, then runs the app's snapshot mode (QUBIT_SNAPSHOT) in
#    light and dark. SSH screens use the throwaway demo vault (QUBIT_SSH_DEMO=1); organization screens
#    also start a fresh qubit-server on a temporary SQLite database for each shot, because the demo
#    signs Ada up there and creates "Acme Robotics" (crates/qubit-app/src/ssh/demo.rs).
# 2. dashboard: runs website's mock API and Vite (npm run dev:dashboard), then its own
#    scripts/screenshots.mjs, which drives headless Chrome.
# 3. render: scripts/render.py turns the raw PNGs into the webp files the pages use: plain rounded
#    shots, and hero shots on the welcome tour's colour tiles (scripts/onboarding-art.py's palettes).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../../.." && pwd)"
DOCS="$ROOT/website/public/docs"
RAW="${RAW:-$HERE/.capture}"   # raw PNGs (git-ignored); kept so `ONLY=render` can re-render quickly
ONLY="${ONLY:-all}"
SIZE="${QUBIT_SIZE:-1200x760}"  # logical window size; snapshots are 2x
PORT=18787

want() { [[ "$ONLY" == all || "$ONLY" == "$1" ]]; }

# npm run dev is npm → sh → node; kill the whole tree, not just npm.
kill_tree() {
  local child
  for child in $(pgrep -P "$1" 2>/dev/null); do kill_tree "$child"; done
  kill "$1" 2>/dev/null || true
}

# ---------------------------------------------------------------------------------------------
# The Mac app
# ---------------------------------------------------------------------------------------------

server_pid=""
start_server() {
  local dir
  dir="$(mktemp -d)"
  DATABASE_URL="sqlite://$dir/qubit.db?mode=rwc" \
  QUBIT_SECRET_KEY="$(openssl rand -base64 32)" \
  QUBIT_LISTEN="127.0.0.1:$PORT" QUBIT_METRICS_LISTEN=off \
  QUBIT_PUBLIC_URL="https://qubit.acme.dev" RUST_LOG=warn \
    "$ROOT/target/debug/qubit-server" >"$dir/log" 2>&1 &
  server_pid=$!
  for _ in $(seq 1 50); do curl -sf "127.0.0.1:$PORT/healthz" >/dev/null && return; sleep 0.2; done
  echo "qubit-server didn't start:" >&2; cat "$dir/log" >&2; exit 1
}
stop_server() { [[ -n "$server_pid" ]] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null || true; server_pid=""; }
trap stop_server EXIT

# snap NAME [ENV=VALUE ...]: one window capture per theme, into $RAW/app/NAME-{light,dark}.png.
snap() {
  local name="$1"; shift
  for mode in light dark; do
    env QUBIT_MODE="$mode" QUBIT_SIZE="$SIZE" QUBIT_NO_UPDATES=1 \
      QUBIT_SNAPSHOT="$RAW/app/$name-$mode.png" "$@" "$ROOT/target/debug/qubit" >/dev/null 2>&1
    echo "app/$name-$mode.png"
  done
}

# org_snap NAME [ENV=VALUE ...]: like snap, against a fresh server for each capture.
org_snap() {
  local name="$1"; shift
  for mode in light dark; do
    start_server
    env QUBIT_MODE="$mode" QUBIT_SIZE="$SIZE" QUBIT_NO_UPDATES=1 \
      QUBIT_SSH_DEMO=1 QUBIT_SSH_SERVER="http://127.0.0.1:$PORT" \
      QUBIT_SNAPSHOT="$RAW/app/$name-$mode.png" "$@" "$ROOT/target/debug/qubit" >/dev/null 2>&1
    stop_server
    echo "app/$name-$mode.png"
  done
}

if want app; then
  (cd "$ROOT" && cargo build -p qubit-app -p qubit-server)
  rm -rf "$RAW/app" && mkdir -p "$RAW/app"

  # Kubernetes, on the built-in demo cluster.
  K=(QUBIT_CONTEXT=demo)
  snap k8s-overview "${K[@]}" QUBIT_SNAPSHOT_DELAY_MS=2500
  snap k8s-pods "${K[@]}" QUBIT_VIEW=pods
  snap k8s-pods-grouped "${K[@]}" QUBIT_VIEW=pods QUBIT_GROUP_BY=deployment
  snap k8s-nodes "${K[@]}" QUBIT_VIEW=nodes
  snap k8s-events "${K[@]}" QUBIT_VIEW=events
  snap k8s-helm "${K[@]}" QUBIT_VIEW=helm
  snap k8s-crds "${K[@]}" QUBIT_VIEW=crds
  snap k8s-secrets "${K[@]}" QUBIT_VIEW=secrets
  snap k8s-argo "${K[@]}" QUBIT_VIEW=argo QUBIT_SNAPSHOT_DELAY_MS=2500
  snap k8s-inspector "${K[@]}" QUBIT_VIEW=pods QUBIT_INSPECT=0
  snap k8s-yaml "${K[@]}" QUBIT_VIEW=pods QUBIT_INSPECT=0 QUBIT_TAB=yaml
  snap k8s-logs "${K[@]}" QUBIT_VIEW=pods QUBIT_INSPECT=0 QUBIT_TAB=logs QUBIT_SNAPSHOT_DELAY_MS=2500
  snap k8s-exec "${K[@]}" QUBIT_VIEW=pods QUBIT_INSPECT=0 QUBIT_TAB=exec QUBIT_EXEC_PRESET=1 QUBIT_SNAPSHOT_DELAY_MS=2500
  snap k8s-palette "${K[@]}" QUBIT_PALETTE=1
  snap k8s-workload-logs "${K[@]}" QUBIT_VIEW=deployments QUBIT_INSPECT=0 QUBIT_TAB=logs QUBIT_SNAPSHOT_DELAY_MS=3000
  snap k8s-edit "${K[@]}" QUBIT_SNAPSHOT_DELAY_MS=4000 \
    QUBIT_KA="kind:deployments;find:api-gateway;inspect:0;tab:yaml;action:edit"
  # Two forwards to the demo cluster's built-in responder, with traffic from a benchmark.
  snap k8s-port-forwards "${K[@]}" QUBIT_SNAPSHOT_DELAY_MS=12000 \
    QUBIT_KA="kind:services;find:api-gateway;action:pf;type:remote=8080;submit;wait:400;kind:deployments;find:checkout;action:pf;type:remote=3000;submit;wait:400;view:pf;bench;submit;wait:1500;close;wait:6000"
  snap k8s-helm-history "${K[@]}" QUBIT_VIEW=helm QUBIT_INSPECT=0 QUBIT_KC_TAB=history QUBIT_SNAPSHOT_DELAY_MS=3000
  # The row menu with sample k9s plugins (scripts/k9s/plugins.yaml).
  snap k8s-plugins "${K[@]}" K9S_CONFIG_DIR="$HERE/k9s" QUBIT_VIEW=pods QUBIT_INSPECT=0 QUBIT_KC_ROW_MENU=1 QUBIT_SNAPSHOT_DELAY_MS=2500

  snap k8s-xray "${K[@]}" QUBIT_VIEW=xray QUBIT_XRAY=deploy QUBIT_SNAPSHOT_DELAY_MS=2500
  snap k8s-checks "${K[@]}" QUBIT_VIEW=checks QUBIT_SNAPSHOT_DELAY_MS=2500
  snap k8s-permissions "${K[@]}" QUBIT_VIEW=rbac QUBIT_RBAC=sa:production/ci-deployer QUBIT_SNAPSHOT_DELAY_MS=2500

  # Agents: sample agents, made-up contexts and the demo vault's hosts, in a throwaway data folder.
  AG=(QUBIT_DATA_DIR="$(mktemp -d)" KUBECONFIG="$HERE/kubeconfig-sample.yaml" QUBIT_SSH_DEMO=1 QUBIT_AGENT_SAMPLE=1)
  snap agents-access "${K[@]}" "${AG[@]}" QUBIT_AGENTS=access QUBIT_SNAPSHOT_DELAY_MS=3000
  snap agents-approval "${K[@]}" QUBIT_AGENT_APPROVAL=kube QUBIT_SNAPSHOT_DELAY_MS=1500

  # SSH, on the demo vault.
  S=(QUBIT_SSH_DEMO=1)
  for v in hosts editor terminal sftp keychain snippets forwarding known_hosts settings onboarding unlock hostkey hostkey_changed; do
    snap "ssh-${v//_/-}" "${S[@]}" QUBIT_SSH_VIEW="$v"
  done
  for m in picker generate import_key forward snippet join totp; do
    snap "ssh-modal-${m//_/-}" "${S[@]}" QUBIT_SSH_VIEW=hosts QUBIT_SSH_MODAL="$m"
  done

  # Organizations, against a live server.
  for v in members vaults policies authority audit; do
    org_snap "org-$v" QUBIT_SSH_VIEW="$v"
  done
  for m in invite invite_created confirm_member; do
    org_snap "org-modal-${m//_/-}" QUBIT_SSH_VIEW=members QUBIT_SSH_MODAL="$m"
  done

  # The welcome tour's first card.
  snap tour-welcome "${K[@]}" QUBIT_ONBOARDING=1 QUBIT_TOUR_STEP=0
fi

# ---------------------------------------------------------------------------------------------
# The web dashboard (website/src/dashboard against its mock API)
# ---------------------------------------------------------------------------------------------

if want dashboard; then
  APP="$ROOT/website"
  [[ -d "$APP/node_modules" ]] || npm ci --prefix "$APP" --no-audit --no-fund
  rm -rf "$RAW/dashboard" && mkdir -p "$RAW/dashboard"
  (cd "$APP" && PORT=5199 MOCK_PORT=18788 npm run dev:dashboard >"$RAW/dashboard-dev.log" 2>&1 </dev/null) &
  dev_pid=$!
  # A second mock playing a fresh self-hosted server, for the setup wizard.
  (cd "$APP" && PORT=5198 MOCK_PORT=18789 MOCK_FRESH=1 npm run dev:dashboard >"$RAW/dashboard-fresh-dev.log" 2>&1 </dev/null) &
  fresh_pid=$!
  for _ in $(seq 1 200); do curl -sf localhost:5199/signin >/dev/null && curl -sf localhost:5198/setup >/dev/null && break; sleep 0.3; done
  (cd "$APP" && ONLY="${ONLY_SHOTS:-}" node scripts/screenshots.mjs "$RAW/dashboard" http://localhost:5199 http://localhost:5198)
  kill_tree "$dev_pid"
  kill_tree "$fresh_pid"
fi

# ---------------------------------------------------------------------------------------------
# webp files and hero tiles
# ---------------------------------------------------------------------------------------------

if want render; then
  python3 "$HERE/render.py" "$RAW" "$DOCS/images"
fi
