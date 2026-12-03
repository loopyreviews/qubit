#!/bin/sh
# Build Qubit.app from the release binary. Usage: scripts/bundle.sh [output dir]
set -eu
cd "$(dirname "$0")/.."
OUT="${1:-target}"
cargo build --release -p qubit-app
APP="$OUT/Qubit.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/qubit "$APP/Contents/MacOS/qubit"
cp assets/Qubit.icns "$APP/Contents/Resources/Qubit.icns"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Qubit</string>
  <key>CFBundleDisplayName</key><string>Qubit</string>
  <key>CFBundleIdentifier</key><string>com.qubit.ide</string>
  <key>CFBundleExecutable</key><string>qubit</string>
  <key>CFBundleIconFile</key><string>Qubit</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>0.1.0</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST
codesign --force --sign - "$APP" >/dev/null 2>&1 || true
echo "$APP"
