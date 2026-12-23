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
  echo "Generating assets/icon.icns from assets/icon.png (macOS 824/1024 HIG grid)..."
  python3 - "$ROOT_DIR/assets/icon.png" "$ROOT_DIR/assets/icon.icns" <<'PY'
import shutil, subprocess, sys, tempfile
from pathlib import Path
from PIL import Image

src_path, out_path = Path(sys.argv[1]), Path(sys.argv[2])
src = Image.open(src_path).convert("RGBA")
bbox = src.getbbox()
content = src.crop(bbox) if bbox else src

canvas_size, body_size = 1024, 824
w, h = content.size
scale = min(body_size / w, body_size / h)
nw, nh = round(w * scale), round(h * scale)
resized = content.resize((nw, nh), Image.Resampling.LANCZOS)

canvas = Image.new("RGBA", (canvas_size, canvas_size), (0, 0, 0, 0))
canvas.paste(resized, ((canvas_size - nw) // 2, (canvas_size - nh) // 2), resized)

tmp = Path(tempfile.mkdtemp())
try:
    iconset = tmp / "icon.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        canvas.resize((size, size), Image.Resampling.LANCZOS).save(iconset / f"icon_{size}x{size}.png")
        d = size * 2
        canvas.resize((d, d), Image.Resampling.LANCZOS).save(iconset / f"icon_{size}x{size}@2x.png")
    subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(out_path)], check=True)
finally:
    shutil.rmtree(tmp)
PY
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
