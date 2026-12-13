#!/bin/bash
# The Loopy signing pipeline publishes immutable, versioned Qubit builds. Validate them
# before the release workflow copies them to GitHub and the Qubit download host.
set -euo pipefail
version="$(tr -d '[:space:]' < VERSION)"
base="https://downloads.tryloopy.app/desktop/qubit/v$version"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
name="Qubit-$version-macOS-arm64"
# Buildkite may still be notarizing while the other platforms build. CloudFront
# returns 403 for a missing object, which curl's default retry policy skips.
for ext in zip dmg; do
  curl --fail --silent --show-error --retry 30 --retry-delay 30 --retry-all-errors \
    "$base/$name.$ext" -o "$work/$name.$ext"
done

# Same designated requirement as the app's updater, plus the disk image signature.
developer='anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] and certificate leaf[field.1.2.840.113635.100.6.1.13] and certificate leaf[subject.OU] = "A8X2693XRP"'
ditto -x -k "$work/$name.zip" "$work/unpacked"
app="$work/unpacked/Qubit.app"
dmg="$work/$name.dmg"
codesign --verify --deep --strict -R="identifier \"app.tryloopy.qubit\" and $developer" "$app"
test "$(plutil -extract CFBundleShortVersionString raw -o - "$app/Contents/Info.plist")" = "$version"
spctl --assess --type execute --verbose "$app"
codesign --verify --strict -R="$developer" "$dmg"
xcrun stapler validate "$dmg"
spctl --assess --type open --context context:primary-signature --verbose "$dmg"

mkdir -p dist
mv "$work/$name.zip" dist/
mv "$dmg" dist/Qubit-macOS-arm64.dmg
