# Freedom SMP Launcher — Engineering Migration Handoff (Base Horizon -> v1.2.0)

## 1. Upstream Origin & Current Release State
- **Upstream Base:** `https://github.com/GoyDevv/Horizon-Android.git` @ commit `f1a105d`
- **Current Version:** `v1.2.0` (`versionCode = 18`, `org.freedomsmp.client`, `arm64-v8a`)
- **All v1.2.0 edits are COMPLETED, TESTED, and BUILT** (see `GIT_HISTORY.txt` for full diff).

## 2. Chronological Feature & Fix Log

### v1.1.6 (`versionCode = 14`) — Android 15 Crash Fix + Security Hub + Occlusion
- Fixed Android 15 bionic `pthread_mutex_lock` crash by enforcing NDK API 28 linking + PIC + 16 KB page alignment (`STATIC_TLS=0`, `TPREL=0`, `PT_TLS=0`).
- Eliminated panics/unwraps in `crates/horizon-client/src/official_install.rs`, `sound_engine.rs`, `audio.rs`, `game/music.rs`, `android/launcher.rs`.
- 6-face CPU occlusion BFS optimization in `crates/horizon-client-render/src/gfx/occlusion.rs`.
- 72h active security lease, anti-tamper integrity probe (`crates/horizon-client/src/freedom_integrity.rs`, `FreedomSecurityManager.java`), and pinned Freedom SMP server auto-config while allowing players to join any server freely.

### v1.1.7 (`versionCode = 15`) — Binary UDP `FSMP` v1 Security Transport
- **`packaging/android/java/org/freedomsmp/client/FreedomSecurityUdpClient.java`**:
  - Binary UDP frame layout over `DatagramSocket` (off main thread):
    - `[0..3]`: ASCII `"FSMP"` (`0x46 0x53 0x4D 0x50`)
    - `[4]`: version `0x01`
    - `[5]`: OpCode (`0x01` PING, `0x02` CHECKIN, `0x03` ACTIVITY, `0x04` TAMPER, `0x05` STATUS; reply `reqOp | 0x80` or `0xFF` error)
    - `[6..9]`: 4-byte big-endian `reqId`
    - `[10..11]`: 2-byte big-endian payload length (`0..1150`)
    - `[12..12+len]`: compact UTF-8 JSON payload
    - `[last 16 bytes]`: truncated HMAC-SHA256 verified via constant-time `MessageDigest.isEqual`
  - 3 retries with `1200ms` socket timeout.
  - Default Playit.gg UDP endpoint: `udp://lotion-withstand.tun.ply.gg:55722`.
- Wired into `FreedomRemoteConfig.java` and `FreedomSecurityManager.java` with HTTP fallback.

### v1.1.8 (`versionCode = 16`) — Native `PackageInstaller` In-App APK Updater
- **`packaging/android/java/dev/horizon/android/HorizonActivity.java` (`installApk`)** & **`packaging/android/java/org/freedomsmp/client/FreedomApkInstallReceiver.java`**:
  - Replaced broken `Uri.fromFile` + `StrictMode.disableDeathOnFileUriExposure` (which failed on Android 10–15+) with `android.content.pm.PackageInstaller` session API (`MODE_FULL_INSTALL`, streaming bytes, `fsync`, `session.commit`).
  - Checks `canRequestPackageInstalls()` and opens `Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES` if not yet granted.

### v1.1.9 (`versionCode = 17`) — Memory Budget, `onTrimMemory`, Budget GPU Auto-Profile
- **`crates/horizon-client-render/src/gfx.rs`**: Forced `PresentMode::Fifo` + `desired_maximum_frame_latency = 2` on Android; added `Renderer::trim_gpu_memory(aggressive)`.
- **`crates/horizon-client/src/freedom_bridge.rs`** & **`crates/horizon-client/src/android.rs`**: Added JNI hooks `nativeTrimMemory`, `nativeSetTargetFps`, `nativeSetRenderScale`, `nativeGetLiveDiagInfo`.
- **`crates/horizon-client/src/game.rs`**: Enabled real `wgpu` offscreen `WorldPost` resolution scaling (`0.50..=1.0`, NEVER `SurfaceHolder.setFixedSize`), strict out-of-range chunk eviction (`streaming.forget` + `renderer.remove_columns`), particle clearing, and live FPS tracking.
- **`FreedomFloatingMenu.java`**: Added 30/45/60 FPS Cap toggle and Compatibility Diagnostics card (live RSS MB from `/proc/self/statm`, GPU backend, render scale %, live FPS).

### v1.2.0 (`versionCode = 18`) — Adreno 610 Launch Crash Fix + Mali-G52 RAM/Lag Overhaul
- **Fixed Fatal Adreno 610 / Vanilla Shader Crash:**
  - `crates/horizon-client-render/src/terrain_vanilla.wgsl`: Added missing `opaque_quad`, `left_out`, `vs_terrain_opaque`, and `vs_terrain_cutout` entry points that caused `wgpu` validation panic on `'Terrain opaque (vanilla)'` / `'Terrain cutout (vanilla)'` at 0.75s on Redmi Note 12.
  - `crates/horizon-client-render/src/gfx.rs`: Wrapped all optional vanilla split-opaque/cutout/settled pipelines in `GpuChecks::push` + `ErrorFilter::Internal` error scopes with clean fallback to `Terrain solid (vanilla)`.
  - Added automated `cargo test` suite (`gfx::shader_compat_tests`) using `naga::front::wgsl::parse_str` to verify every WGSL shader and pipeline entry-point pair.
- **Disabled Fake HDR10 (PQ) on Android SDR:**
  - `crates/horizon-client-render/src/gfx/hdr.rs`: Honors `HORIZON_HDR_OUTPUT=0|off|false|none|sdr` and defaults Android to SDR (`None`) unless explicitly enabled and not in safe/budget mode.
- **Progressive Crash-Fallback State Machine:**
  - `FreedomGraphicsProbe.java`: Crash #1 on Vulkan (`Tier 1` or `Tier 2`) blacklists BOTH Vulkan tiers and immediately downgrades next launch to `Tier 3 (OpenGL ES 3.2, HORIZON_GRAPHICS_API=gles)` + `FREEDOM_SAFE_MODE=1` (Vanilla, 3 chunks, 65% scale).
  - `graphics.rs`: Added `"gles"` / `"gles3"` / `"gl"` aliases to `GraphicsApi::from_name`.
  - `freedom_bridge.rs` & `HorizonActivity.java`: Resets `startup_crash_count = 0` only after 60 rendered frames (or 20s healthy uptime).
- **Budget GPU & RAM Overhaul (`<= 6 GB` / Mali-G52 / Adreno 610):**
  - `FreedomGraphicsProbe.java`: Moved `mali-g52`, `adreno 610/612/616/618/619`, `mali-g57`, `powervr`, `xclipse 5` out of `Tier 1` into `Tier 2 (Vulkan Compat)` or `Tier 3 (GLES)`.
  - `HorizonActivity.java`: Wires ALL env vars before `loadGame()`: `HORIZON_HDR_OUTPUT=0`, `HORIZON_WORKER_THREADS` (`2` budget / `3` mid-high), `HORIZON_GRAPHICS_API`, `FREEDOM_MAX_REFRESH_HZ` (locked to `60` on budget/safe devices, also enforced in `applyHighRefreshRate`), `FREEDOM_SAFE_MODE`, `FREEDOM_PERF_BOOST`, `FREEDOM_LOW_RAM_BUDGET`, `FREEDOM_MAX_CHUNKS`, `FREEDOM_DEFAULT_RENDER_SCALE`, `FREEDOM_TARGET_FPS`.
  - `crates/horizon-client/src/android/catalog.rs` & `game.rs`: Actively reads `FREEDOM_SAFE_MODE` and `FREEDOM_PERF_BOOST`; throttles chunk uploads to 1/frame (Safe Mode) or 2/frame (budget); skips OIT target allocation on budget/safe mode; drains distant `pending_uploads` and drops OIT on `onTrimMemory`.
  - `FreedomFloatingMenu.java`: Added **Graphics Backend (`Auto / Vulkan / OpenGL ES`)** selector and **Reset Safe Defaults** button in Perf tab.

## 3. 3D Voice Relay Architecture (`pumpkin-voice/`)
- Native library: `libpumpkin_voice.so` (Rust source in `pumpkin-voice/`).
- Java bridge: `packaging/android/java/org/pumpkinvoice/app/` (`NativeVoiceEngine.java`, `VoicePrefs.java`).
- Auth flow: Server sends plugin message on channel `freedomsmp:voice_auth` (`"<code>"` or `"<code>|<host>|<port>|<username>"`) -> `freedom_bridge::push_voice_auth_raw` -> JNI callback `HorizonActivity.onFreedomVoiceAuth`.

## 4. Known Gotchas & Lessons Learned (Do NOT Repeat)
1. **NEVER use `SurfaceHolder.setFixedSize()`** for resolution scaling on Android — causes black screen / broken touch alignment on Mali & Adreno. Always use `wgpu` offscreen `WorldPost` scaling (`resolution_scale`).
2. **NEVER link `libhorizon_android.so` with NDK API 35** — introduces `STATIC_TLS` / `TPREL` relocations that crash Android 15 bionic on startup. Always use `aarch64-linux-android28-clang`.
3. **NEVER allow `PresentMode::Immediate` on mobile** — spikes `surfaceflinger` to 51% CPU, `hwcomposer` to 29% CPU, and triggers 5s+ ANRs. Always enforce `PresentMode::Fifo`.
4. **Remaining real-device telemetry check:** `v1.2.0` has been verified via unit tests, ELF/DEX binary gates, and FSMP UDP E2E tests, and is ready for physical ADB verification on Redmi Note 12 (Adreno 610) and TECNO KM5 (Mali-G52 MC2) to confirm live RSS MB stays `<= 450–550 MB` over extended gameplay sessions.
