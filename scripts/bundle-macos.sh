#!/usr/bin/env bash
set -euo pipefail

APP_NAME="Rust Music"
BIN_NAME="rustmusic"
BUNDLE_ID="com.rustmusic.player"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(grep '^version' "$ROOT_DIR/Cargo.toml" | head -n1 | sed -E 's/.*"([^"]+)".*/\1/')"
APP_DIR="$ROOT_DIR/target/release/${APP_NAME}.app"
CONTENTS_DIR="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"

echo "Building ${BIN_NAME} (release)..."
cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml"

if [[ ! -f "$ROOT_DIR/assets/icon.icns" ]]; then
  echo "Generating assets/icon.icns from assets/icon.png..."
  TMP_ICONSET="$(mktemp -d)/icon.iconset"
  mkdir -p "$TMP_ICONSET"
  for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$ROOT_DIR/assets/icon.png" --out "$TMP_ICONSET/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$ROOT_DIR/assets/icon.png" --out "$TMP_ICONSET/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$TMP_ICONSET" -o "$ROOT_DIR/assets/icon.icns"
  rm -rf "$(dirname "$TMP_ICONSET")"
fi

echo "Packaging ${APP_DIR}..."
rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"

cp "$ROOT_DIR/target/release/${BIN_NAME}" "$MACOS_DIR/${BIN_NAME}"
cp "$ROOT_DIR/assets/icon.icns" "$RESOURCES_DIR/AppIcon.icns"

cat > "$CONTENTS_DIR/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>ko</string>
    <key>CFBundleDisplayName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleExecutable</key>
    <string>${BIN_NAME}</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>${BUNDLE_ID}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

echo "Done: ${APP_DIR}"
echo "To install, copy it to /Applications:"
echo "  cp -R \"${APP_DIR}\" /Applications/"
