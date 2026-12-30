#!/usr/bin/env bash
set -euo pipefail

# Cross-compiles libchesspp_iroh.so for Android arm64-v8a and copies it into
# library/p2p/src/main/jniLibs/arm64-v8a/. Requires rustup target aarch64-linux-android
# and an Android NDK (set ANDROID_NDK_HOME or install under $ANDROID_HOME/ndk/).

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

NDK_DIR="${ANDROID_NDK_HOME:-}"
if [ -z "$NDK_DIR" ] && [ -n "${ANDROID_HOME:-}" ] && [ -d "$ANDROID_HOME/ndk" ]; then
  NDK_DIR="$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -n 1)"
fi
if [ -z "$NDK_DIR" ] || [ ! -d "$NDK_DIR" ]; then
  echo "error: set ANDROID_NDK_HOME (or ANDROID_HOME with an installed NDK)" >&2
  exit 1
fi

NDK_BIN="$NDK_DIR/toolchains/llvm/prebuilt/linux-x86_64/bin"
CLANG="$NDK_BIN/aarch64-linux-android30-clang"
if [ ! -x "$CLANG" ]; then
  CLANG="$NDK_BIN/aarch64-linux-android26-clang"
fi
if [ ! -x "$CLANG" ]; then
  echo "error: expected clang in $NDK_BIN" >&2
  exit 1
fi

cd "$SCRIPT_DIR"
if [ -z "${ATLIFY_RELAY_TOKEN+x}" ] && [ -f "$REPO_ROOT/.env.local" ]; then
  set -a
  # shellcheck disable=SC1091
  source "$REPO_ROOT/.env.local"
  set +a
fi
CC_aarch64_linux_android="$CLANG" \
AR_aarch64_linux_android="$NDK_BIN/llvm-ar" \
CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CLANG" \
CFLAGS_aarch64_linux_android="-ffile-prefix-map=$HOME=/build" \
RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384 --remap-path-prefix=$HOME=/build --remap-path-prefix=$REPO_ROOT=/src" \
  cargo build --release --target aarch64-linux-android

OUT_DIR="$REPO_ROOT/library/p2p/src/main/jniLibs/arm64-v8a"
mkdir -p "$OUT_DIR"
cp "$SCRIPT_DIR/target/aarch64-linux-android/release/libchesspp_iroh.so" "$OUT_DIR/libchesspp_iroh.so"
"$NDK_BIN/llvm-strip" --strip-unneeded "$OUT_DIR/libchesspp_iroh.so" || true

ls -lh "$OUT_DIR/libchesspp_iroh.so"
