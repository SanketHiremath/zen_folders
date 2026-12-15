#!/usr/bin/env bash
# Builds "Zen Folders.app" into target/<profile>/.  Usage: scripts/bundle.sh [debug|release]
set -euo pipefail
PROFILE="${1:-release}"
cd "$(dirname "$0")/.."
if [ "$PROFILE" = "release" ]; then cargo build --release -p zen-app; else cargo build -p zen-app; fi
APP="target/$PROFILE/Zen Folders.app"
VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "target/$PROFILE/zen" "$APP/Contents/MacOS/zen"
cp crates/zen-app/assets/appicon/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Zen Folders</string>
  <key>CFBundleDisplayName</key><string>Zen Folders</string>
  <key>CFBundleIdentifier</key><string>dev.zen.folders</string>
  <key>CFBundleExecutable</key><string>zen</string>
  <!-- Lets macOS return tag colour names in the system language. -->
  <key>CFBundleAllowMixedLocalizations</key><true/>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>NSHumanReadableCopyright</key><string>Zen Folders $VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
  <key>NSRemovableVolumesUsageDescription</key><string>Zen browses files on USB drives and SD cards.</string>
  <key>NSDocumentsFolderUsageDescription</key><string>Zen browses your Documents folder.</string>
  <key>NSDesktopFolderUsageDescription</key><string>Zen browses your Desktop folder.</string>
  <key>NSDownloadsFolderUsageDescription</key><string>Zen browses your Downloads folder.</string>
  <key>NSServices</key>
  <array><dict>
    <key>NSMenuItem</key><dict><key>default</key><string>Open in Zen Folders</string></dict>
    <key>NSMessage</key><string>openInZen</string>
    <key>NSPortName</key><string>Zen Folders</string>
    <key>NSRequiredContext</key><dict/>
    <key>NSSendTypes</key><array><string>public.file-url</string><string>NSFilenamesPboardType</string></array>
    <key>NSSendFileTypes</key><array><string>public.item</string><string>public.folder</string></array>
  </dict></array>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Folder</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.folder</string><string>public.directory</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Any item</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.item</string></array>
    </dict>
  </array>
  <key>CFBundleURLTypes</key>
  <array><dict>
    <key>CFBundleURLName</key><string>dev.zen.folders.open</string>
    <key>CFBundleURLSchemes</key><array><string>zen</string></array>
  </dict></array>
</dict></plist>
PLIST
codesign --force --sign - "$APP" >/dev/null 2>&1 || true
echo "$APP"
