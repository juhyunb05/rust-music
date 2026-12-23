#!/usr/bin/env bash
# Builds librustmusic.so for Android (arm64-v8a by default, or pass "all" for arm64-v8a + x86_64)
# and copies the shared libraries into mobile/android/app/src/main/jniLibs/.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

API_LEVEL="${ANDROID_API_LEVEL:-28}"
PROFILE="${CARGO_PROFILE:-release}"
CARGO_FLAGS=()
if [[ "$PROFILE" == "release" ]]; then
    CARGO_FLAGS+=(--release)
fi

# Locate Android NDK
NDK_DIR="${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-}}"
if [[ -z "$NDK_DIR" ]]; then
    SDK_BASE="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
    if [[ -d "$SDK_BASE/ndk" ]]; then
        NDK_DIR="$(ls -d "$SDK_BASE"/ndk/* 2>/dev/null | sort -V | tail -n 1)"
    fi
fi

if [[ -z "$NDK_DIR" || ! -d "$NDK_DIR" ]]; then
    echo "Error: Android NDK not found. Set ANDROID_NDK_HOME or install NDK via Android Studio." >&2
    exit 1
fi

HOST_TAG="darwin-x86_64"
case "$(uname -s)" in
    Linux*)  HOST_TAG="linux-x86_64" ;;
    Darwin*) HOST_TAG="darwin-x86_64" ;;
esac

TOOLCHAIN="$NDK_DIR/toolchains/llvm/prebuilt/$HOST_TAG"
BIN_DIR="$TOOLCHAIN/bin"
SYSROOT_LIB="$TOOLCHAIN/sysroot/usr/lib"

build_abi() {
    local rust_target="$1"
    local abi="$2"
    local clang_prefix="$3"
    local sysroot_triple="$4"
    local env_target
    env_target="$(echo "$rust_target" | tr '-' '_')"
    local upper_target
    upper_target="$(echo "$env_target" | tr '[:lower:]' '[:upper:]')"

    echo "==> Building $rust_target ($abi, $PROFILE)..."
    env \
        "CC_${env_target}=${BIN_DIR}/${clang_prefix}${API_LEVEL}-clang" \
        "CXX_${env_target}=${BIN_DIR}/${clang_prefix}${API_LEVEL}-clang++" \
        "AR_${env_target}=${BIN_DIR}/llvm-ar" \
        "CARGO_TARGET_${upper_target}_LINKER=${BIN_DIR}/${clang_prefix}${API_LEVEL}-clang" \
        cargo build --lib --target "$rust_target" ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"}

    local out_dir="$ROOT_DIR/mobile/android/app/src/main/jniLibs/$abi"
    mkdir -p "$out_dir"
    cp "$ROOT_DIR/target/$rust_target/$PROFILE/librustmusic.so" "$out_dir/librustmusic.so"
    if [[ -f "$SYSROOT_LIB/$sysroot_triple/libc++_shared.so" ]]; then
        cp "$SYSROOT_LIB/$sysroot_triple/libc++_shared.so" "$out_dir/libc++_shared.so"
    fi
    echo "    Installed $out_dir/librustmusic.so"
}

TARGET_ARG="${1:-arm64}"
case "$TARGET_ARG" in
    arm64)
        build_abi "aarch64-linux-android" "arm64-v8a" "aarch64-linux-android" "aarch64-linux-android"
        ;;
    x86_64)
        build_abi "x86_64-linux-android" "x86_64" "x86_64-linux-android" "x86_64-linux-android"
        ;;
    all)
        build_abi "aarch64-linux-android" "arm64-v8a" "aarch64-linux-android" "aarch64-linux-android"
        build_abi "x86_64-linux-android" "x86_64" "x86_64-linux-android" "x86_64-linux-android"
        ;;
    *)
        echo "Usage: $0 [arm64|x86_64|all]" >&2
        exit 1
        ;;
esac

echo "Done! Open mobile/android in Android Studio or run Gradle to build the APK."
