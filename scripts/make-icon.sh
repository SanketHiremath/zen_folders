#!/usr/bin/env bash
# Regenerates AppIcon.icns + AppIcon-1024.png (transparent) from AppIcon.svg. macOS only.
set -euo pipefail
cd "$(dirname "$0")/.."
DIR=crates/zen-app/assets/appicon
TMP=$(mktemp -d)
SET="$TMP/AppIcon.iconset"; mkdir -p "$SET"
render() { swift scripts/render-icon.swift "$DIR/AppIcon.svg" "$2" "$1"; }
for s in 16 32 128 256 512; do
  render $s "$SET/icon_${s}x${s}.png"
  render $((s*2)) "$SET/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$SET" -o "$DIR/AppIcon.icns"
cp "$SET/icon_512x512@2x.png" "$DIR/AppIcon-1024.png"
rm -rf "$TMP"
echo "$DIR/AppIcon.icns"
