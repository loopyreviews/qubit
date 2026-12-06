#!/usr/bin/env bash
# Build Qubit for Linux on Linux (x86_64 or aarch64): the install folder, a .deb and an AppImage.
#
#   scripts/bundle-linux.sh [output dir] [--skip-build]
#
# Writes <out>/linux/Qubit/ (Qubit, bin/qubit, agents/, VERSION),
# <out>/linux/qubit_<version>_<amd64|arm64>.deb and <out>/linux/Qubit-<version>-linux-<arch>.AppImage.
# Needs dpkg-deb and ImageMagick's convert; fetches pinned appimagetool and AppImage runtime
# releases into ~/.cache/qubit-build and checks their SHA-256.
#
# The .deb installs to /opt/qubit and links /usr/bin/qubit. The AppImage uses the static type-2
# runtime, so it runs without libfuse2 (fusermount3 from the fuse3 package is enough).
set -euo pipefail
cd "$(dirname "$0")/.."

OUT_ROOT="target"
SKIP_BUILD=0
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    *) OUT_ROOT="$arg" ;;
  esac
done

VERSION="$(tr -d '[:space:]' < VERSION)"
ARCH="$(uname -m)"
case "$ARCH" in
  x86_64) DEB_ARCH=amd64 ;;
  aarch64 | arm64) ARCH=aarch64; DEB_ARCH=arm64 ;;
  *) echo "unsupported architecture $ARCH" >&2; exit 1 ;;
esac
APP_ID="app.tryloopy.qubit"
OUT="$OUT_ROOT/linux"

APPIMAGETOOL_VERSION="1.9.1"
RUNTIME_VERSION="20251108"
declare -A SHA=(
  [appimagetool-x86_64.AppImage]=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
  [appimagetool-aarch64.AppImage]=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158
  [runtime-x86_64]=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
  [runtime-aarch64]=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
)

if [ "$SKIP_BUILD" = 0 ]; then
  cargo build --release -p qubit-app -p qubit-cli
fi

rm -rf "$OUT"
mkdir -p "$OUT"

# The install folder: the app, the `qubit` command, what the app adds to coding agents.
APP="$OUT/Qubit"
mkdir -p "$APP/bin"
install -m 755 target/release/qubit "$APP/Qubit"
install -m 755 target/release/qubit-cli "$APP/bin/qubit"
cp -RL Packaging/agents "$APP/agents"
sed -i "s/\"version\": \"0.0.0\"/\"version\": \"$VERSION\"/" "$APP/agents/claude/qubit/.claude-plugin/plugin.json"
printf '%s' "$VERSION" > "$APP/VERSION"
strip --strip-debug "$APP/Qubit" "$APP/bin/qubit"
# Whatever the build machine's umask, installed files are root's to change and everyone's to read.
chmod -R u=rwX,go=rX "$APP"

ICONS="$OUT/icons"
for n in 16 24 32 48 64 128 256 512; do
  mkdir -p "$ICONS/${n}x${n}/apps"
  convert assets/qubit-icon.png -resize "${n}x${n}" "$ICONS/${n}x${n}/apps/$APP_ID.png"
done
chmod -R u=rwX,go=rX "$ICONS"

desktop_file() { # $1: Exec
  cat <<EOF
[Desktop Entry]
Type=Application
Name=Qubit
GenericName=Kubernetes and SSH client
Comment=Kubernetes and SSH in one native app
Exec=$1 %U
Icon=$APP_ID
Terminal=false
Categories=Development;Network;System;
Keywords=kubernetes;k8s;kubectl;ssh;sftp;terminal;
StartupWMClass=$APP_ID
StartupNotify=true
EOF
}

# --- .deb ---------------------------------------------------------------------------------------
DEB_ROOT="$OUT/deb"
mkdir -p "$DEB_ROOT/opt" "$DEB_ROOT/usr/bin" "$DEB_ROOT/usr/share/applications" "$DEB_ROOT/usr/share/icons" "$DEB_ROOT/DEBIAN"
cp -a "$APP" "$DEB_ROOT/opt/qubit"
ln -s /opt/qubit/bin/qubit "$DEB_ROOT/usr/bin/qubit"
desktop_file /opt/qubit/Qubit > "$DEB_ROOT/usr/share/applications/$APP_ID.desktop"
cp -a "$ICONS" "$DEB_ROOT/usr/share/icons/hicolor"
cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: qubit
Version: $VERSION
Architecture: $DEB_ARCH
Maintainer: Loopy <noreply@usequbit.app>
Installed-Size: $(du -sk "$DEB_ROOT" --exclude=DEBIAN | cut -f1)
Depends: libc6 (>= 2.35), libxcb1, libxkbcommon0, libxkbcommon-x11-0, libvulkan1, libwayland-client0
Recommends: mesa-vulkan-drivers, xdg-utils
Section: devel
Priority: optional
Homepage: https://usequbit.app
Description: Kubernetes and SSH in one native app
 Qubit is a fast native client for Kubernetes clusters and SSH hosts: live cluster
 views, logs, shells and port forwards with .qubit names, an SSH vault with SFTP,
 and the qubit command for coding agents.
EOF
DEB="$OUT/qubit_${VERSION}_${DEB_ARCH}.deb"
dpkg-deb --root-owner-group -Zxz --build "$DEB_ROOT" "$DEB" >/dev/null
echo "Packed $DEB"

# --- AppImage -----------------------------------------------------------------------------------
TOOLS="${XDG_CACHE_HOME:-$HOME/.cache}/qubit-build"
mkdir -p "$TOOLS"
fetch() { # $1: file name, $2: URL
  local f="$TOOLS/$1"
  if [ ! -f "$f" ] || ! echo "${SHA[$1]}  $f" | sha256sum -c --status; then
    curl -fsSL -o "$f.part" "$2"
    echo "${SHA[$1]}  $f.part" | sha256sum -c --status || { echo "checksum mismatch for $1" >&2; rm -f "$f.part"; exit 1; }
    mv "$f.part" "$f"
  fi
  chmod 755 "$f"
  echo "$f"
}
TOOL="$(fetch "appimagetool-$ARCH.AppImage" "https://github.com/AppImage/appimagetool/releases/download/$APPIMAGETOOL_VERSION/appimagetool-$ARCH.AppImage")"
RUNTIME="$(fetch "runtime-$ARCH" "https://github.com/AppImage/type2-runtime/releases/download/$RUNTIME_VERSION/runtime-$ARCH")"

APPDIR="$OUT/AppDir"
mkdir -p "$APPDIR/usr/lib" "$APPDIR/usr/share/icons"
cp -a "$APP" "$APPDIR/usr/lib/qubit"
cp -a "$ICONS" "$APPDIR/usr/share/icons/hicolor"
cp "$ICONS/256x256/apps/$APP_ID.png" "$APPDIR/$APP_ID.png"
ln -s "$APP_ID.png" "$APPDIR/.DirIcon"
desktop_file Qubit > "$APPDIR/$APP_ID.desktop"
cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
export APPDIR="${APPDIR:-$here}"
exec "$here/usr/lib/qubit/Qubit" "$@"
EOF
chmod 755 "$APPDIR/AppRun"
IMAGE="$OUT/Qubit-$VERSION-linux-$ARCH.AppImage"
# Extract-and-run: building needs no FUSE either.
APPIMAGE_EXTRACT_AND_RUN=1 ARCH="$ARCH" "$TOOL" --no-appstream --runtime-file "$RUNTIME" "$APPDIR" "$IMAGE" >/dev/null
echo "Packed $IMAGE"
