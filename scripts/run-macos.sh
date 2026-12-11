#!/bin/bash
# Build and launch the debug app as a .app bundle, so macOS shows "Arc PDF"
# (not the executable name) as the Dock/ menu-bar app name.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build -p arc-pdf-app

APP="target/debug/Arc PDF.app"
CONTENTS="$APP/Contents"
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources"
# Overwrite in place. Using rm here can send the running bundle executable to
# the Trash on some macOS setups.
cp -f target/debug/arc-pdf-app "$CONTENTS/MacOS/arc-pdf-app"
cp assets/AppIcon.icns "$CONTENTS/Resources/AppIcon.icns"
cat > "$CONTENTS/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>Arc PDF</string>
  <key>CFBundleExecutable</key>
  <string>arc-pdf-app</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>com.arc.pdf</string>
  <key>CFBundleName</key>
  <string>Arc PDF</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>0.1.0</string>
  <key>CFBundleVersion</key>
  <string>0.1.0</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
PLIST

open "$APP" "$@"
