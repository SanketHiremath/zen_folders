#!/usr/bin/env bash
# Produces the three files a GitHub release needs for Zen's auto-updater:
#   target/dist/ZenFolders-<version>.dmg, .dmg.sha256, .dmg.sig
# It uploads nothing — create the GitHub release (tag v<version>) and attach these files yourself.
#
# Prerequisites (one-time):
#   cargo run -p zen-update --bin zen-sign -- keygen     # private key → ~/.config/zen/update-signing.key
#   commit packaging/update-public-key.txt and build with ZEN_UPDATE_REPO=owner/repo
#   DMGBUILD=/path/to/dmgbuild (see scripts/make-dmg.sh)
set -euo pipefail
cd "$(dirname "$0")/.."

if [ ! -s packaging/update-public-key.txt ]; then
  echo "No update public key yet. Run: cargo run -p zen-update --bin zen-sign -- keygen" >&2
  exit 1
fi
if [ -z "${ZEN_UPDATE_REPO:-}" ]; then
  echo "Set ZEN_UPDATE_REPO=owner/repo so this build knows where to look for updates." >&2
  exit 1
fi

VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
DMG=$(scripts/make-dmg.sh | tail -1)
cargo build --release -q -p zen-update --bin zen-sign
target/release/zen-sign sign "$DMG" >/dev/null
target/release/zen-sign verify "$DMG"

echo
echo "Release v$VERSION — attach these to a GitHub release tagged v$VERSION on $ZEN_UPDATE_REPO:"
ls -1 "$DMG" "$DMG.sha256" "$DMG.sig"
