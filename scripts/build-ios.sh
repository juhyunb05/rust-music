#!/usr/bin/env bash
# Builds librustmusic.a for iOS Simulator (sim) or physical iOS device (device).
# Usage: ./scripts/build-ios.sh [sim|device] [debug|release]
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

# Ensure cargo is on PATH when invoked from Xcode Run Script phases.
export PATH="$HOME/.cargo/bin:$PATH"

TARGET_KIND="${1:-sim}"
PROFILE="${2:-${CARGO_PROFILE:-release}}"

case "$TARGET_KIND" in
    sim|iphonesimulator)
        RUST_TARGET="aarch64-apple-ios-sim"
        SDK_DIR="iphonesimulator"
        ;;
    device|iphoneos)
        RUST_TARGET="aarch64-apple-ios"
        SDK_DIR="iphoneos"
        ;;
    *)
        echo "Usage: $0 [sim|device] [debug|release]" >&2
        exit 1
        ;;
esac

CARGO_FLAGS=()
if [[ "$PROFILE" == "release" ]]; then
    CARGO_FLAGS+=(--release)
fi

echo "==> Building $RUST_TARGET ($PROFILE)..."
cargo build --lib --target "$RUST_TARGET" ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"}

OUT_DIR="$ROOT_DIR/mobile/ios/libs/$SDK_DIR"
mkdir -p "$OUT_DIR"
cp "$ROOT_DIR/target/$RUST_TARGET/$PROFILE/librustmusic.a" "$OUT_DIR/librustmusic.a"
echo "    Installed $OUT_DIR/librustmusic.a"
