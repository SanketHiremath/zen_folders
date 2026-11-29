#!/usr/bin/env bash
# Builds the release app and a styled drag-to-Applications installer:
#   target/dist/ZenFolders-<version>.dmg  (+ .sha256)
#
# The Finder window layout, background and volume icon are written by `dmgbuild`
# (https://pypi.org/project/dmgbuild/). This script does not install it; point DMGBUILD at it:
#   python3 -m venv ~/.venvs/dmgbuild && ~/.venvs/dmgbuild/bin/pip install dmgbuild
#   DMGBUILD=~/.venvs/dmgbuild/bin/dmgbuild scripts/make-dmg.sh
set -euo pipefail
cd "$(dirname "$0")/.."

DMGBUILD="${DMGBUILD:-$(command -v dmgbuild || true)}"
if [ -z "$DMGBUILD" ] || [ ! -x "$DMGBUILD" ]; then
  echo "dmgbuild not found. Install it (see the header of this script) and set DMGBUILD." >&2
  exit 1
fi

VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
ICON=crates/zen-app/assets/appicon/AppIcon.icns
scripts/bundle.sh release >/dev/null
APP="target/release/Zen Folders.app"
DIST=target/dist
WORK=target/dmg-work
rm -rf "$WORK"
mkdir -p "$WORK" "$DIST"

# Installer background at 1x + 2x, combined into a Retina-aware TIFF.
swift packaging/render-dmg-background.swift "$WORK/bg.png" 1 "$VERSION"
swift packaging/render-dmg-background.swift "$WORK/bg@2x.png" 2 "$VERSION"
tiffutil -cathidpicheck "$WORK/bg.png" "$WORK/bg@2x.png" -out "$WORK/background.tiff" >/dev/null 2>&1

DMG="$DIST/ZenFolders-$VERSION.dmg"
rm -f "$DMG"
"$DMGBUILD" -s packaging/dmg-settings.py \
  -D app="$APP" -D volume_icon="$ICON" -D background="$WORK/background.tiff" \
  "Zen Folders $VERSION" "$DMG" >/dev/null
codesign --force --sign - "$DMG" >/dev/null 2>&1 || true
# Finder icon for the .dmg file itself (visible locally; browsers strip it on download).
swift packaging/set-file-icon.swift "$ICON" "$DMG" || true
shasum -a 256 "$DMG" | awk '{print $1}' > "$DMG.sha256"
rm -rf "$WORK"
echo "$DMG"
