#!/bin/sh
# Build Qubit.app, sign/notarize it when LOOPY_SIGNING_IDENTITY / LOOPY_NOTARY_PROFILE are set,
# and pack the drag-and-drop Qubit-macOS-arm64.dmg installer using dmgbuild (matching Loopy for Mac).
# Usage: scripts/bundle.sh [output dir]
set -eu
cd "$(dirname "$0")/.."

OUT="${1:-target}"
DMGBUILD_VERSION="1.6.7"
VERSION="$(cat VERSION 2>/dev/null || echo 0.1.0)"
APP="$OUT/Qubit.app"
DMG="$OUT/Qubit-macOS-arm64.dmg"
ZIP="$OUT/Qubit-$VERSION-macOS-arm64.zip"

cargo build --release -p qubit-app -p qubit-cli

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/qubit "$APP/Contents/MacOS/qubit"
cp assets/Qubit.icns "$APP/Contents/Resources/Qubit.icns"
# The `qubit` command the app links into /usr/local/bin. It only talks to the running app over
# its socket; the keys and kubeconfig credentials stay in the app.
mkdir -p "$APP/Contents/Resources/bin"
install -m 755 target/release/qubit-cli "$APP/Contents/Resources/bin/qubit"
# What the app adds to coding agents: the skill as a plain folder for Codex and Muse, and inside a
# Claude Code plugin in a marketplace of the app's own (-L resolves the plugin's link to the skill).
cp -RL Packaging/agents "$APP/Contents/Resources/agents"
sed -i '' "s/\"version\": \"0.0.0\"/\"version\": \"$VERSION\"/" "$APP/Contents/Resources/agents/claude/qubit/.claude-plugin/plugin.json"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Qubit</string>
  <key>CFBundleDisplayName</key><string>Qubit</string>
  <key>CFBundleIdentifier</key><string>app.tryloopy.qubit</string>
  <key>CFBundleExecutable</key><string>qubit</string>
  <key>CFBundleIconFile</key><string>Qubit</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST

# Ad-hoc unless LOOPY_SIGNING_IDENTITY names a certificate in the keychain ("Developer ID Application: …").
identity="${LOOPY_SIGNING_IDENTITY:--}"
notary_profile="${LOOPY_NOTARY_PROFILE:-}"

notarytool() {
  if [ -n "${LOOPY_NOTARY_KEYCHAIN:-}" ]; then
    xcrun notarytool "$@" --keychain-profile "$notary_profile" --keychain "$LOOPY_NOTARY_KEYCHAIN"
  else
    xcrun notarytool "$@" --keychain-profile "$notary_profile"
  fi
}

if [ "$identity" = "-" ]; then
  if [ -n "$notary_profile" ]; then
    echo "LOOPY_NOTARY_PROFILE needs LOOPY_SIGNING_IDENTITY: an ad-hoc build cannot be notarized." >&2
    exit 1
  fi
  codesign --force --deep --sign - "$APP" >/dev/null
else
  codesign --force --deep --options runtime --timestamp --sign "$identity" "$APP"
fi
codesign --verify --deep --strict "$APP"
echo "Built $APP"

notarize() {
  result="$(notarytool submit "$1" --wait --output-format plist)"
  status="$(printf '%s' "$result" | plutil -extract status raw -o - -)"
  if [ "$status" != "Accepted" ]; then
    id="$(printf '%s' "$result" | plutil -extract id raw -o - -)"
    echo "Notarization of $1 ended $status:" >&2
    notarytool log "$id" >&2 || true
    exit 1
  fi
}

if [ -n "$notary_profile" ]; then
  rm -f "$ZIP"
  ditto -c -k --keepParent "$APP" "$ZIP"
  notarize "$ZIP"
  xcrun stapler staple "$APP"
  echo "Notarized $APP"
fi

if [ "${QUBIT_SKIP_DMG:-0}" != "1" ]; then
  rm -f "$DMG"
  uvx --from "dmgbuild==$DMGBUILD_VERSION" dmgbuild \
    -s Packaging/dmg-settings.py \
    -D "app=$APP" \
    Qubit "$DMG" >/dev/null
  if [ "$identity" != "-" ]; then
    codesign --force --timestamp --sign "$identity" "$DMG"
  fi
  if [ -n "$notary_profile" ]; then
    notarize "$DMG"
    xcrun stapler staple "$DMG"
    xcrun stapler validate "$DMG"
    spctl --assess --type open --context context:primary-signature --verbose "$DMG"
  fi
  echo "Packed $DMG"
fi

rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"
echo "Packed $ZIP"
