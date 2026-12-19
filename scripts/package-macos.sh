#!/bin/bash
# Build a distributable macOS .app bundle and zip it.
# Expects the release binary to already exist for $RUST_TARGET.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${RELEASE_VERSION:?RELEASE_VERSION is required}"
: "${ARCPDF_PDFIUM_TARGET:=macos_arm64}"
RUST_TARGET="${RUST_TARGET:-aarch64-apple-darwin}"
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
ZIP_NAME="arc-pdf-${RELEASE_VERSION}-${ARCPDF_PDFIUM_TARGET}.zip"

if [ ! -f "$BIN_SRC" ]; then
  echo "Missing release binary: $BIN_SRC" >&2
  exit 1
fi

rm -rf "$APP_DIR"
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

# Optional signing: set MACOS_SIGNING_IDENTITY to a Developer ID identity.
# If MACOS_NOTARY_PROFILE is also set, submit, wait, staple, and assess.
if [ -n "${MACOS_SIGNING_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$MACOS_SIGNING_IDENTITY" "$APP_DIR"
  codesign --verify --deep --strict --verbose=2 "$APP_DIR"
  if [ -n "${MACOS_NOTARY_PROFILE:-}" ]; then
    ditto -c -k --norsrc --noextattr --noqtn --keepParent "$APP_DIR" "$OUT_DIR/notarization.zip"
    xcrun notarytool submit "$OUT_DIR/notarization.zip" --keychain-profile "$MACOS_NOTARY_PROFILE" --wait
    xcrun stapler staple "$APP_DIR"
    xcrun stapler validate "$APP_DIR"
    spctl --assess --type execute --verbose=2 "$APP_DIR"
  else
    echo "MACOS_NOTARY_PROFILE not set; packaged app is signed but not notarized." >&2
  fi
else
  codesign --force --sign - "$APP_DIR"
  echo "MACOS_SIGNING_IDENTITY not set; packaged app is ad-hoc signed for CI validation only." >&2
fi

mkdir -p "$OUT_DIR"
rm -f "$OUT_DIR/$ZIP_NAME" "$OUT_DIR/$ZIP_NAME.sha256"
ditto -c -k --norsrc --noextattr --noqtn --keepParent "$APP_DIR" "$OUT_DIR/$ZIP_NAME"
(cd "$OUT_DIR" && shasum -a 256 "$ZIP_NAME" > "$ZIP_NAME.sha256")
echo "Packaged: $OUT_DIR/$ZIP_NAME"
