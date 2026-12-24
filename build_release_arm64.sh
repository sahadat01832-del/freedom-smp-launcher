#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT_DIR"

: "${ANDROID_HOME:?Set ANDROID_HOME to your Android SDK path}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}"
export NDK_BIN="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CC_aarch64_linux_android="$NDK_BIN/aarch64-linux-android28-clang"
export CXX_aarch64_linux_android="$NDK_BIN/aarch64-linux-android28-clang++"
export AR_aarch64_linux_android="$NDK_BIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$NDK_BIN/aarch64-linux-android28-clang"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C relocation-model=pic -C link-arg=-Wl,-z,max-page-size=16384"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"

echo "[1/3] Building libhorizon_android.so (arm64-v8a release)..."
cargo build --target aarch64-linux-android -p horizon-android --release
mkdir -p .local/android/gradle-jni/arm64-v8a
cp -f target/aarch64-linux-android/release/libhorizon_android.so .local/android/gradle-jni/arm64-v8a/libhorizon_android.so

echo "[2/3] Verifying Android 15 ELF gates..."
for check in "STATIC_TLS:-d" "TPREL:-r" "TLS :-l"; do
  pat="${check%%:*}"
  flag="${check##*:}"
  cnt=$("$NDK_BIN/llvm-readelf" "$flag" .local/android/gradle-jni/arm64-v8a/libhorizon_android.so | grep -c "$pat" || true)
  echo "  $pat count = $cnt"
  if [ "$cnt" -ne 0 ]; then
    echo "ERROR: ELF gate failed for $pat!" >&2
    exit 1
  fi
done

echo "[3/3] Building signed release APK via Gradle..."
cd packaging/android
gradle assembleRelease -Pabi=arm64-v8a --no-daemon
echo "DONE: $ROOT_DIR/.local/android/gradle-build/outputs/apk/release/FreedomSMP-release.apk"
