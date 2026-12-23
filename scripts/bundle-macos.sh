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

if [[ -d "$ROOT_DIR/assets/rustmusic.icon" ]] && xcrun --find actool >/dev/null 2>&1; then
  if [[ ! -f "$ROOT_DIR/assets/Assets.car" || ! -f "$ROOT_DIR/assets/icon.icns" ]]; then
    echo "Compiling assets/rustmusic.icon with actool..."
    TMP_ICON_OUT="$(mktemp -d)"
    xcrun actool "$ROOT_DIR/assets/rustmusic.icon" \
      --compile "$TMP_ICON_OUT" \
      --platform macosx \
      --minimum-deployment-target 11.0 \
      --app-icon rustmusic \
      --output-partial-info-plist "$TMP_ICON_OUT/partial.plist" >/dev/null
    cp "$TMP_ICON_OUT/Assets.car" "$ROOT_DIR/assets/Assets.car"
    cp "$TMP_ICON_OUT/rustmusic.icns" "$ROOT_DIR/assets/icon.icns"
    rm -rf "$TMP_ICON_OUT"
  fi
fi

echo "Packaging ${APP_DIR}..."
rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"

cp "$ROOT_DIR/target/release/${BIN_NAME}" "$MACOS_DIR/${BIN_NAME}"
cp "$ROOT_DIR/assets/icon.icns" "$RESOURCES_DIR/rustmusic.icns"
if [[ -f "$ROOT_DIR/assets/Assets.car" ]]; then
  cp "$ROOT_DIR/assets/Assets.car" "$RESOURCES_DIR/Assets.car"
fi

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
    <string>rustmusic</string>
    <key>CFBundleIconName</key>
    <string>rustmusic</string>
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
