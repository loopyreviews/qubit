#!/bin/sh
# Build Qubit.app and install it into ~/Applications on a remote macOS host over SSH.
# Usage: SSH_KEY=~/.ssh/id_ed25519 scripts/install-macbook.sh <user@host>
set -eu
cd "$(dirname "$0")/.."
SSH_TARGET="${1:?Usage: scripts/install-macbook.sh <user@host>}"
SSH_OPTS="-o BatchMode=yes -o StrictHostKeyChecking=accept-new"
if [ -n "${SSH_KEY:-}" ]; then
  SSH_OPTS="-i $SSH_KEY -o IdentitiesOnly=yes $SSH_OPTS"
fi

QUBIT_SKIP_DMG=1 ./scripts/bundle.sh target >/dev/null
tar -C target -czf target/Qubit.app.tgz Qubit.app
scp -q $SSH_OPTS target/Qubit.app.tgz "$SSH_TARGET:/tmp/Qubit.app.tgz"
ssh $SSH_OPTS "$SSH_TARGET" 'pkill -x qubit 2>/dev/null || true; mkdir -p ~/Applications && rm -rf ~/Applications/Qubit.app && tar -C ~/Applications -xzf /tmp/Qubit.app.tgz && rm /tmp/Qubit.app.tgz && echo "Installed ~/Applications/Qubit.app"'
