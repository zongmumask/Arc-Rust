#!/bin/bash
# Build a distributable macOS .app bundle and a .dmg installer.
# Expects the release binary to already exist for $RUST_TARGET.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${RELEASE_VERSION:?RELEASE_VERSION is required}"
: "${ARCPDF_PDFIUM_TARGET:=macos_arm64}"
RUST_TARGET="${RUST_TARGET:-aarch64-apple-darwin}"
case "$ARCPDF_PDFIUM_TARGET" in
  macos_arm64)  ARCHIVE_SUFFIX="macos-arm64" ;;
  macos_x86_64) ARCHIVE_SUFFIX="macos-x86_64" ;;
  *) echo "Unsupported macOS target: $ARCPDF_PDFIUM_TARGET" >&2; exit 1 ;;
esac

APP_NAME="Arc PDF"
BIN_NAME="arc-pdf-app"
BUNDLE_ID="com.arc.pdf"
OUT_DIR="dist/release"
rm -rf "$OUT_DIR"
APP_DIR="$OUT_DIR/${APP_NAME}.app"
CONTENTS="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS/MacOS"
RES_DIR="$CONTENTS/Resources"
BIN_SRC="target/${RUST_TARGET}/release/${BIN_NAME}"
DMG_NAME="arc-pdf-${RELEASE_VERSION}-${ARCHIVE_SUFFIX}.dmg"
DMG_PATH="$OUT_DIR/$DMG_NAME"

if [ ! -f "$BIN_SRC" ]; then
  echo "Missing release binary: $BIN_SRC" >&2
  exit 1
fi

mkdir -p "$MACOS_DIR" "$RES_DIR"
cp "$BIN_SRC" "$MACOS_DIR/$BIN_NAME"
chmod +x "$MACOS_DIR/$BIN_NAME"
cp assets/AppIcon.icns "$RES_DIR/AppIcon.icns"

cat > "$CONTENTS/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleExecutable</key>
  <string>${BIN_NAME}</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${RELEASE_VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${RELEASE_VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key>
      <string>PDF Document</string>
      <key>CFBundleTypeRole</key>
      <string>Viewer</string>
      <key>LSHandlerRank</key>
      <string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>com.adobe.pdf</string>
      </array>
      <key>CFBundleTypeExtensions</key>
      <array>
        <string>pdf</string>
      </array>
    </dict>
  </array>
</dict>
</plist>
PLIST

# Optional signing/notarization: set MACOS_SIGNING_IDENTITY to a Developer ID
# identity. With MACOS_NOTARY_PROFILE, also submit and staple the DMG.
if [ -n "${MACOS_SIGNING_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$MACOS_SIGNING_IDENTITY" "$APP_DIR"
  codesign --verify --deep --strict --verbose=2 "$APP_DIR"
else
  codesign --force --sign - "$APP_DIR"
  echo "MACOS_SIGNING_IDENTITY not set; packaged app is ad-hoc signed for CI validation only." >&2
fi

hdiutil create -volname "$APP_NAME" -srcfolder "$APP_DIR" -ov -format UDZO "$DMG_PATH"

if [ -n "${MACOS_SIGNING_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$MACOS_SIGNING_IDENTITY" "$DMG_PATH"
  codesign --verify --strict --verbose=2 "$DMG_PATH"
  if [ -n "${MACOS_NOTARY_PROFILE:-}" ]; then
    xcrun notarytool submit "$DMG_PATH" --keychain-profile "$MACOS_NOTARY_PROFILE" --wait
    xcrun stapler staple "$DMG_PATH"
    xcrun stapler validate "$DMG_PATH"
    spctl --assess --type execute --verbose=2 "$DMG_PATH"
  else
    echo "MACOS_NOTARY_PROFILE not set; packaged dmg is signed but not notarized." >&2
  fi
fi

rm -rf "$APP_DIR"
(cd "$OUT_DIR" && shasum -a 256 "$DMG_NAME" > "$DMG_NAME.sha256")
echo "Packaged: $DMG_PATH"
