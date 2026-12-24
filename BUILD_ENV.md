# Freedom SMP Launcher — Exact Build Environment & Commands

## 1. Verified Toolchain Versions
- **OS:** Linux x86_64 (Debian 12 / Ubuntu 22.04+ / WSL2)
- **Rust:** `rustc 1.95.0 (59807616e 2026-04-14)` (see `rust-toolchain.toml`)
  - Required Rust target: `rustup target add aarch64-linux-android`
- **JDK:** OpenJDK 17 (`17.0.21.1`, `JAVA_HOME=/usr/lib/jvm/java-17-openjdk-amd64`)
- **Gradle:** `8.14`
- **Android SDK:** `compileSdk 35`, `targetSdk 35`, `build-tools 35.0.0`, `platforms;android-35`
- **Android NDK:** `28.2.13676358`
  - **CRITICAL:** Always link with **API 28** (`aarch64-linux-android28-clang`), NOT API 35, and pass `-C relocation-model=pic -C link-arg=-Wl,-z,max-page-size=16384`. This guarantees `STATIC_TLS=0`, `TPREL=0`, `PT_TLS=0` so Android 15 bionic does not crash in `pthread_mutex_lock` on startup.

## 2. Build `libpumpkin_voice.so` (Optional — prebuilt included)
The full Rust source is in `pumpkin-voice/`. A prebuilt `arm64-v8a` binary is already placed at `.local/android/gradle-jni/arm64-v8a/libpumpkin_voice.so`.
To rebuild from source:
```bash
cd pumpkin-voice
export NDK_BIN="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CC_aarch64_linux_android="$NDK_BIN/aarch64-linux-android28-clang"
export AR_aarch64_linux_android="$NDK_BIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$NDK_BIN/aarch64-linux-android28-clang"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C relocation-model=pic -C link-arg=-Wl,-z,max-page-size=16384"
cargo build --target aarch64-linux-android --release
cp target/aarch64-linux-android/release/libpumpkin_voice.so ../.local/android/gradle-jni/arm64-v8a/
```

## 3. Build `libhorizon_android.so` (`arm64-v8a` Release)
```bash
export ANDROID_HOME=/path/to/android-sdk
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
export NDK_BIN="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"

export CC_aarch64_linux_android="$NDK_BIN/aarch64-linux-android28-clang"
export CXX_aarch64_linux_android="$NDK_BIN/aarch64-linux-android28-clang++"
export AR_aarch64_linux_android="$NDK_BIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$NDK_BIN/aarch64-linux-android28-clang"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C relocation-model=pic -C link-arg=-Wl,-z,max-page-size=16384"
# Use CARGO_BUILD_JOBS=1 on <= 8 GB RAM hosts to avoid LLVM ThinLTO OOM
export CARGO_BUILD_JOBS=1

cargo build --target aarch64-linux-android -p horizon-android --release
mkdir -p .local/android/gradle-jni/arm64-v8a
cp -f target/aarch64-linux-android/release/libhorizon_android.so .local/android/gradle-jni/arm64-v8a/libhorizon_android.so
```

## 4. Run WGSL Shader & Pipeline Entry-Point Unit Tests
```bash
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test -p horizon-client-render --lib shader_compat_tests -- --nocapture
```

## 5. Build Signed `arm64-v8a` Release APK
```bash
cd packaging/android
gradle assembleRelease -Pabi=arm64-v8a --no-daemon
# Output: ../../.local/android/gradle-build/outputs/apk/release/FreedomSMP-release.apk
```

## 6. Post-Build Verification Gates
```bash
APK=".local/android/gradle-build/outputs/apk/release/FreedomSMP-release.apk"
"$ANDROID_HOME/build-tools/35.0.0/aapt2" dump badging "$APK" | grep -E "package:|targetSdkVersion:|native-code:|REQUEST_INSTALL_PACKAGES"
"$ANDROID_HOME/build-tools/35.0.0/apksigner" verify --verbose --print-certs "$APK"
# Expected cert SHA-256: df50dc3a5b35058394e544848b78589dfe5a436d508125ca0e76ed452c7db76d

# Android 15 ELF gates (all must be 0):
"$NDK_BIN/llvm-readelf" -d .local/android/gradle-jni/arm64-v8a/libhorizon_android.so | grep -c STATIC_TLS || true
"$NDK_BIN/llvm-readelf" -r .local/android/gradle-jni/arm64-v8a/libhorizon_android.so | grep -c TPREL || true
"$NDK_BIN/llvm-readelf" -l .local/android/gradle-jni/arm64-v8a/libhorizon_android.so | grep -c "TLS " || true
```
