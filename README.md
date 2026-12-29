<p align="center">
  <img src="packaging/android/res/drawable-nodpi/launcher_icon.png" width="128" height="128" alt="Freedom SMP Launcher icon" />
</p>

# <p align="center">Freedom SMP Launcher</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-4527A0?style=for-the-badge" alt="License: MIT" /></a>
  <img src="https://img.shields.io/badge/Android-ARM64%20(API%2028--35)-3DDC84?style=for-the-badge&logo=android&logoColor=white" alt="Android ARM64 API 28-35" />
  <img src="https://img.shields.io/badge/PC-Windows%20%7C%20Linux%20%7C%20macOS%20(x64%20%2B%20ARM64)-0078D6?style=for-the-badge&logo=windows&logoColor=white" alt="PC Windows, Linux and macOS x64 + ARM64" />
  <img src="https://img.shields.io/badge/Rust-2024%20(wgpu)-B7410E?style=for-the-badge&logo=rust&logoColor=white" alt="Rust 2024" />
</p>

**Freedom SMP Launcher** is the official launcher and mobile client for the **Freedom SMP** Minecraft: Java Edition server. It ships as:

- **Android ARM64** (`arm64-v8a`, Android 9+ / API 28–35): the native Freedom SMP Launcher APK with the in-game Freedom Hub, Smart Shop, skins, world map, voice chat, mods and touch controls.
- **PC Windows, Linux and macOS (x64 + ARM64)**: the native single-binary Freedom SMP Launcher with the Freedom Hub, Smart Shop, mods and packs manager, real shaders, voice chat, world map, remote one-click upgrades, game diagnostics and simple performance presets for 2 GB to 12 GB+ RAM.

Built on an open-source pure Rust + `wgpu` engine (Vulkan, DirectX 12, Metal and OpenGL), with the obsidian + aurora teal "Freedom Moonlight" user interface across the launcher and in-game screens.

---

## Features

- **Unified Launcher UI**: clean Freedom Midnight design, smooth animations and clear navigation on Android and PC.
- **Freedom Hub**: scrollable in-game hub with Smart Shop (real Minecraft item icons), TPA inbox, players, achievements, graphics, shaders, voice and admin tabs.
- **Smart Shop & Economy**: live balance, buy/sell, search and categories from the Freedom SMP server.
- **Java Multiplayer**: connect to the Freedom SMP server and other Minecraft: Java Edition servers, with online/offline mode support.
- **3D / Team Voice & World Map**: cross-server isolated voice chat, 2D/2.5D map, TPA and online player lists.
- **Performance presets for every PC and phone**: one-click Auto / 2 GB Lite / Balanced / 12 GB+ Ultra profiles with real Freedom Native WGSL shaders (Fast, Balanced, Ultra), resolution scaling, frame pacing, GPU-cached minimap and uncapped FPS.
- **Real shader support**: Freedom Native `.hshader` plus Iris / OptiFine Java `.zip` packs, import by button or drag-and-drop, with clear on-screen shader error reporting.
- **Remote upgrades**: update checks, one-click verified PC updates (SHA-256), in-app Android APK updates, remote server/voice endpoints, announcements and maintenance flags from `config.json`.
- **Game-data diagnostics**: hardware specs (CPU/GPU/RAM), FPS, backend, active shader and latest log tail sent with one click, plus automatic crash reports and performance telemetry.
- **Touch & Pad Controls (Android)**: 4 control styles, floating Hub bubble, button editor and physical controller support.
- **Mods & Packs**: `.hmod` mod support and resource/shader pack management.

---

## Building from Source

All releases are built on GitHub Actions. Local builds need the Android SDK (API 35, Build-Tools 35.0.0), Android NDK 28.2.13676358, Rust 1.95+ and JDK 17+.

- **Android ARM64**: run the `Freedom SMP Release (arm64-v8a)` workflow with `workflow_dispatch`, or follow [docs/android.md](docs/android.md).
- **PC Windows / Linux / macOS (x64 + ARM64)**: run the `Freedom SMP Release (PC: Windows / Linux / macOS, x64 + ARM64)` workflow with `workflow_dispatch`.

Release workflows inject the production handshake secret from the repository secret `FREEDOM_HANDSHAKE_SECRET`. Local/dev builds fall back to a safe non-admin secret.

---

## Remote Config & Upgrades

The launcher reads `config.json` from `freedom-smp-config` for remote upgrades, announcements, maintenance flags and server/voice endpoints. Supported PC keys:

- Existing: `pc_version`, `pc_changelog`, `pc_windows_url` / `pc_windows_sha256`, `pc_linux_url` / `pc_linux_sha256`.
- New platforms: `pc_macos_arm64_url` / `pc_macos_arm64_sha256`, `pc_macos_x64_url` / `pc_macos_x64_sha256`, `pc_linux_arm64_url` / `pc_linux_arm64_sha256`, `pc_windows_arm64_url` / `pc_windows_arm64_sha256`.
- If a new-platform URL is missing, the launcher derives the official URL from the release naming pattern (`Freedom-SMP-Launcher-v<version>-<platform>.<zip|tar.gz>`) in the `freedom-smp-config` release.
- The Download & Install button requires a matching SHA-256 checksum, extracts safely, replaces the install after exit and restarts the new version.

---

## License & Legal

- Code is licensed under the **[MIT License](LICENSE)**.
- This project is derived from **Horizon** by Ludovic Marie and the Horizon contributors (MIT License). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for third-party notices.
- The **Freedom SMP** name, emblem, official server assets, and Freedom SMP Launcher branding are exclusive to Freedom SMP and are not part of the MIT-licensed upstream Horizon project. You may not use this branding to imply endorsement by or affiliation with Freedom SMP.
- Minecraft is a trademark of Mojang Synergies AB. This project is not affiliated with, endorsed by, or associated with Mojang or Microsoft.
- No proprietary game assets, jars, or binary resources are stored within this repository.
