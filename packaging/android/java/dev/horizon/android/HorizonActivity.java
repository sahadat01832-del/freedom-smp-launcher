package dev.horizon.android;

/** SAF result callback only. The native activity, UI and file operations stay Rust. */
public final class HorizonActivity extends android.app.NativeActivity {
    private static final int REQUEST_MOD_PERMISSIONS = 3;
    private static final String RELEASE_SIGNER =
            "df50dc3a5b35058394e544848b78589dfe5a436d508125ca0e76ed452c7db76d";
    private static final java.util.regex.Pattern VALID_OFFLINE_USER =
            java.util.regex.Pattern.compile("^[A-Za-z0-9_]{3,16}$");

    private boolean loaded;
    private java.io.File nativeLibrary;

    private static volatile boolean sCancelFolderCopy = false;
    private static volatile int sCopyFilesDone = 0;
    private static volatile int sCopyFilesTotal = 0;
    private static volatile String sCopyCurrentFile = "";

    private org.freedomsmp.client.FreedomFloatingMenu freedomMenu;
    private int freedomTier = 1;
    private int freedomPreset = 1;
    private String freedomUsername = "";
    private boolean insetsListenerAttached;
    private final android.os.Handler mainHandler = new android.os.Handler(android.os.Looper.getMainLooper());
    private volatile boolean bootMarked = false;
    private volatile boolean sessionHealthyMarked = false;
    private Runnable pendingFullscreenSync;


    private native void nativeDocumentResult(int request, int result, String uri);
    private native void nativeApplyGraphicsPreset(int presetId);
    private native void nativeApplyShader(String shaderFile);
    private native void nativeSetFpsOverlay(boolean enabled);
    private native void nativeSetShowCoordinates(boolean enabled);
    private native void nativeOnLowMemory();
    private native void nativeTrimMemory(int level);
    private native void nativeSetTargetFps(int fps);
    private native void nativeSetRenderScale(int scalePct);
    private native void nativeSetDisplayHz(int hz);
    private native void nativeSetRenderDistance(int chunks);
    private native String nativeGetLiveDiagInfo();
    private native String nativeTakePendingPerfUpload();
    private native String nativeGetLatestPerfSnapshot();
    private native String nativeGetPerfOverlaySummary();
    private native void nativeSetPerfProfilerEnabled(boolean enabled);
    private native void nativeSubmitPin(String pin);
    public native void nativeRequestVoiceCommand();
    private native void nativeSetPerformanceBoost(boolean enabled, int flags);
    private native void nativeSetAutoFpsTuner(boolean enabled);
    private native String nativeGetGpuDebugInfo();
    private native String nativeGetInventoryJson();
    private static native int nativeGetSelectedHotbarSlot();
    private static native String nativeGetActiveServerJson();
    private static native String nativePollBridgeMessages();
    private static native void nativeInitModels3d(int quality, long totalRamMb, String gpuName);
    private static native void nativeSetModelsQuality(int quality);
    private static native void nativeSetRemoteModels(String json);
    private static native void nativeSetLocalModel3d(String modelId);
    private static native void nativeSetLocalUsername(String username);
    private static native void nativeSendBridgeJson(String json);
    private native void nativeSyncPlayerBadges(String json);
    private native void nativeSetMapWaypoint(String name, double x, double z, boolean clear);
    private native String nativeGetPlayerPosJson();
    private native void nativeSetMinimapActive(boolean active);
    private native int nativeCopyMinimapPixels(int[] outArgb, short[] outHeight);
    private native int nativeCopyMinimapSnapshot(int[] outArgb, short[] outHeight, long[] outMeta);
    private native void nativeSetVisualPolish(int flags);
    private native void nativeSetNameplateHud(boolean enabled);
    private native boolean nativeReloadLocalAppearance(String gameHome);
    private native boolean nativeRegisterRemoteSkin(String username, byte[] pngBytes, boolean slim);
    private native void nativeSendQuickCommand(String cmd);
    private native void nativeUpdateTitleStatus(
            boolean online, int pingMs, int playersOnline, int maxPlayers,
            long uptimeSecs, int level, String skinName);
    private native void nativeApplyControllerPreset(int presetId);
    private native void nativeApplyControllerConfig(String json);
    private native String nativeGetControllerLayoutJson();
    private volatile boolean onTitleScreen = false;
    private volatile boolean activityPaused = false;
    private final Runnable titlePollRunnable = new Runnable() {
        @Override public void run() {
            if (!onTitleScreen || activityPaused || isFinishing() || isDestroyed()) return;
            pollTitleStatusAsync();
            mainHandler.postDelayed(this, 15_000L);
        }
    };
    private final org.freedomsmp.client.FreedomControlsManager.Callbacks controlsCallbacks =
            new org.freedomsmp.client.FreedomControlsManager.Callbacks() {
                @Override public void onApplyPreset(int presetId) {
                    try { nativeApplyControllerPreset(presetId); } catch (Throwable ignored) {}
                }
                @Override public void onApplyConfigJson(String json) {
                    try { nativeApplyControllerConfig(json != null ? json : "{}"); } catch (Throwable ignored) {}
                }
                @Override public String getLiveLayoutJson() {
                    try {
                        String j = nativeGetControllerLayoutJson();
                        return j != null ? j : "";
                    } catch (Throwable ignored) { return ""; }
                }
            };
    private static native boolean nativeReadMapSnapshot(long[] out);
    private static native int nativeMinimapRevision();
    private native void nativeOnThermalStatus(int status);
    private native void nativeOnUiStall(long elapsedMs);
    private native void nativeStartIntegrityProbe(String gameHome, String apkPath, String certSha256);
    private native String nativeGetIntegrityJson();
    private native String nativeComputeHandshakeHmac(
            String nonce, String username, int versionCode, String deviceHash,
            String certSha256, String dexSha256, String soSha256, String tamperFlags);

    private static final java.util.concurrent.ExecutorService ACCOUNT_IO =
            java.util.concurrent.Executors.newSingleThreadExecutor(new java.util.concurrent.ThreadFactory() {
                @Override public Thread newThread(Runnable r) {
                    Thread t = new Thread(r, "freedom-account-io");
                    t.setPriority(Thread.MIN_PRIORITY);
                    t.setDaemon(true);
                    return t;
                }
            });

    /** Phase 4 feature flag lookup (same values Rust reads from the environment). */
    public static boolean phase4Flag(String name, boolean fallback) {
        try {
            String v = System.getenv(name);
            if (v == null) return fallback;
            v = v.trim();
            if (v.isEmpty()) return fallback;
            if ("1".equals(v) || "true".equalsIgnoreCase(v) || "on".equalsIgnoreCase(v)) return true;
            if ("0".equals(v) || "false".equalsIgnoreCase(v) || "off".equalsIgnoreCase(v)) return false;
            return fallback;
        } catch (Throwable ignored) {
            return fallback;
        }
    }

    /** Lock-free [x*1000, y*1000, z*1000, (dim<<32)|(yaw_tenths)] map snapshot. */
    public static boolean readMapSnapshot(long[] out) {
        if (out == null || out.length < 4) return false;
        try {
            return nativeReadMapSnapshot(out);
        } catch (Throwable ignored) {
            return false;
        }
    }

    /**
     * Revision of the minimap surface snapshot. It moves only when newly
     * explored terrain (or a block edit) produced a new snapshot, so the
     * world map refreshes dirty-only and stays at ~0% when idle.
     */
    public static int readMinimapRevision() {
        try {
            return nativeMinimapRevision();
        } catch (Throwable ignored) {
            return 0;
        }
    }

    public static int readSelectedHotbarSlot() {
        try {
            return nativeGetSelectedHotbarSlot();
        } catch (Throwable ignored) {
            return 0;
        }
    }

    public static String getActiveServerJson() {
        try {
            String s = nativeGetActiveServerJson();
            return s != null ? s : "";
        } catch (Throwable ignored) {
            return "";
        }
    }

    public static String pollBridgeMessages() {
        try {
            String s = nativePollBridgeMessages();
            return s != null ? s : "[]";
        } catch (Throwable ignored) {
            return "[]";
        }
    }

    public static void sendBridgeJson(String json) {
        if (json == null || json.isEmpty()) return;
        try {
            nativeSendBridgeJson(json);
        } catch (Throwable ignored) {}
    }

    public static void cancelFolderCopy() {
        sCancelFolderCopy = true;
    }

    public static String getFolderCopyProgress() {
        return sCopyFilesDone + "|" + sCopyFilesTotal + "|" + (sCopyCurrentFile != null ? sCopyCurrentFile : "");
    }

    /** Called from FreedomMapOverlay off-UI thread to push live player badges (Lv./Ping/Balance/Team) to Rust. */
    public void syncPlayerBadgesFromJava(String json) {
        if (json == null || json.isEmpty()) return;
        try {
            nativeSyncPlayerBadges(json);
        } catch (Throwable ignored) {}
    }

    /** Called from Rust when a quality preset is chosen in the in-game launcher pages. */
    public void saveGraphicsPresetFromNative(int preset) {
        org.freedomsmp.client.FreedomGraphicsProbe.savePreset(this, preset);
        // Keep the floating-menu slider prefs in sync with the preset's own
        // scale / render distance (and clear the saved shader for Vanilla),
        // so the next launch does not re-apply a stale slider value.
        org.freedomsmp.client.FreedomGraphicsProbe.syncPresetPrefs(this, preset);
    }

    /**
     * Resolves the active offline username, in order: launcher Intent extras
     * ("freedom_username" is the name the launcher sends; common aliases are
     * accepted too), then the launcher account prefs, then VoicePrefs.
     * Returns "" when no valid (3-16 chars, [A-Za-z0-9_]) name is saved —
     * there is deliberately no random fallback name.
     */
    private String resolveFreedomUsername(android.content.Intent intent) {
        if (intent != null) {
            String[] extraKeys = {
                "freedom_username", "username", "offline_username",
                "freedom_offline_username", "player_username"
            };
            for (String key : extraKeys) {
                String candidate = intent.getStringExtra(key);
                if (candidate != null) {
                    candidate = candidate.trim();
                    if (VALID_OFFLINE_USER.matcher(candidate).matches()) {
                        return candidate;
                    }
                }
            }
        }
        try {
            String saved = getSharedPreferences("freedom_account_prefs", MODE_PRIVATE)
                    .getString("offline_username", "");
            if (saved != null) {
                saved = saved.trim();
                if (VALID_OFFLINE_USER.matcher(saved).matches()) return saved;
            }
        } catch (Throwable ignored) {}
        try {
            String saved = new org.pumpkinvoice.app.VoicePrefs(this).getUsername();
            if (saved != null) {
                saved = saved.trim();
                if (VALID_OFFLINE_USER.matcher(saved).matches()) return saved;
            }
        } catch (Throwable ignored) {}
        return "";
    }

    @Override protected void onCreate(android.os.Bundle savedInstanceState) {
        org.freedomsmp.client.FreedomCrashReporter.install(this);
        org.freedomsmp.client.FreedomCrashReporter.markLaunchStarted(this);
        try {
            getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        } catch (Throwable ignored) {}
        android.content.Intent it = getIntent();
        if (it != null) {
            freedomTier = it.getIntExtra("freedom_tier", 1);
            freedomPreset = it.getIntExtra("freedom_preset", org.freedomsmp.client.FreedomGraphicsProbe.PRESET_STANDARD);
        }
        freedomUsername = resolveFreedomUsername(it);
        try {
            boolean isBudget = org.freedomsmp.client.FreedomGraphicsProbe.isBudgetDevice(this);
            boolean isLowRam4Gb = org.freedomsmp.client.FreedomGraphicsProbe.isLowRamOrPowerVr(this);
            boolean isConstrainedMaliG57 = org.freedomsmp.client.FreedomGraphicsProbe.isConstrainedMaliG57Device(this);
            boolean isSafeMode = org.freedomsmp.client.FreedomGraphicsProbe.isSafeUltraLowMode(this);
            String backendOverride = org.freedomsmp.client.FreedomGraphicsProbe.getBackendOverride(this);

            // Phase 4 safe Wave 1 defaults (never overwrite an external override).
            android.system.Os.setenv("FREEDOM_UI_ZERO_BLOCK", "1", false);
            android.system.Os.setenv("FREEDOM_TARGET_BUDGET_V2", "1", false);
            // Phase 4 P4-602: persistent Vulkan pipeline cache directory.
            try {
                android.system.Os.setenv("FREEDOM_FILES_DIR", getFilesDir().getAbsolutePath(), false);
            } catch (Throwable ignored) {}

            android.system.Os.setenv("FREEDOM_GRAPHICS_TIER", String.valueOf(freedomTier), true);
            // Always disable fake HDR10 (PQ) on Android SDR surfaces.
            android.system.Os.setenv("HORIZON_HDR_OUTPUT", "0", true);
            // Scale chunk generation/meshing workers honestly from hardware:
            // 2 on Safe Mode / <=4.2GB / PowerVR, 4 on mid-range (6-8GB), up to 6 on flagships.
            long totalRamMb = org.freedomsmp.client.FreedomGraphicsProbe.getTotalRamMb(this);
            int cores = Runtime.getRuntime().availableProcessors();
            int workerThreads;
            if (isSafeMode || isLowRam4Gb || isConstrainedMaliG57) {
                workerThreads = 2;
            } else if (totalRamMb >= 7500L && cores >= 8
                    && freedomTier == org.freedomsmp.client.FreedomGraphicsProbe.TIER_1_VULKAN_FAST) {
                workerThreads = Math.min(6, Math.max(4, cores - 2));
            } else {
                workerThreads = 4;
            }
            android.system.Os.setenv("HORIZON_WORKER_THREADS", String.valueOf(workerThreads), true);
            // Wire explicit graphics backend API to Rust (unified with Launcher UI Rendering mode
            // stored in android-launcher.json: "open-gl" | "vulkan" | "vulkan-compatibility").
            boolean isUnisoc = org.freedomsmp.client.FreedomGraphicsProbe.isUnisocSoc();
            android.system.Os.setenv("FREEDOM_SOC_UNISOC", isUnisoc ? "1" : "0", true);
            String launcherRenderer = "";
            try {
                java.io.File cfgFile = new java.io.File(getFilesDir(), "android-launcher.json");
                if (cfgFile.isFile() && cfgFile.length() < 65536L) {
                    String rawCfg = new String(
                            java.nio.file.Files.readAllBytes(cfgFile.toPath()),
                            java.nio.charset.StandardCharsets.UTF_8);
                    org.json.JSONObject obj = new org.json.JSONObject(rawCfg);
                    if (obj.has("renderer") && !obj.isNull("renderer")) {
                        launcherRenderer = obj.optString("renderer", "").trim().toLowerCase(java.util.Locale.ROOT);
                    }
                }
            } catch (Throwable ignored) {}
            String graphicsApi = "auto";
            if ("gles".equals(backendOverride)) {
                graphicsApi = "gles";
            } else if ("vulkan".equals(backendOverride)) {
                graphicsApi = "vulkan";
            } else if ("open-gl".equals(launcherRenderer)) {
                graphicsApi = "gles";
            } else if ("vulkan".equals(launcherRenderer) || "vulkan-compatibility".equals(launcherRenderer)) {
                graphicsApi = isSafeMode ? "gles" : "vulkan";
            } else if (isSafeMode || freedomTier >= org.freedomsmp.client.FreedomGraphicsProbe.TIER_3_GLES_STANDARD) {
                // Fix C (v3.0.11): Unisoc alone no longer forces GLES — Tier 2
                // Unisoc/Mali-G57 uses Vulkan Compatibility ("auto" picks
                // Vulkan first). FREEDOM_SOC_UNISOC above still disables
                // multi-draw on the Rust side.
                graphicsApi = "gles";
            }
            launchGraphicsApi = graphicsApi;
            android.system.Os.setenv("HORIZON_GRAPHICS_API", graphicsApi, true);

            int maxHz = org.freedomsmp.client.FreedomGraphicsProbe.getMaxRefreshHz(this);
            // The saved display-Hz selection (0 = Auto/Uncapped) drives the
            // panel-rate env. Budget/safe devices are no longer forced to
            // 60 Hz here: their saved default already resolves to 60, and an
            // explicit Auto/90/120 choice is honoured (clamped to the panel).
            int displayHz = org.freedomsmp.client.FreedomGraphicsProbe.getDisplayHzPref(this);
            int effectiveMaxHz = displayHz > 0 ? Math.min(displayHz, maxHz) : maxHz;
            android.system.Os.setenv("FREEDOM_MAX_REFRESH_HZ", String.valueOf(effectiveMaxHz), true);
            android.system.Os.setenv("FREEDOM_DISPLAY_HZ", String.valueOf(displayHz), true);
            android.system.Os.setenv("FREEDOM_RENDER_DISTANCE",
                    String.valueOf(org.freedomsmp.client.FreedomGraphicsProbe.getRenderDistancePref(this)), true);
            android.system.Os.setenv("FREEDOM_SIMULATION_DISTANCE",
                    String.valueOf(org.freedomsmp.client.FreedomGraphicsProbe.getSimulationDistancePref(this)), true);
            android.system.Os.setenv("FREEDOM_ZERO_EXTRA_FBO",
                    org.freedomsmp.client.FreedomGraphicsProbe.requiresZeroExtraFbos(this) ? "1" : "0", true);
            // Restore the saved built-in shader across relaunches ("" = OFF).
            // Sync any quick-toggle made inside the pre-game Rust launcher.
            String savedShader = org.freedomsmp.client.FreedomGraphicsProbe.getActiveShader(this);
            try {
                java.io.File rustShaderFile = new java.io.File(getFilesDir(), "freedom_active_shader.txt");
                if (rustShaderFile.isFile()) {
                    String rustChoice = new String(
                            java.nio.file.Files.readAllBytes(rustShaderFile.toPath()),
                            java.nio.charset.StandardCharsets.UTF_8).trim();
                    String lower = rustChoice.toLowerCase(java.util.Locale.ROOT);
                    if ("off".equals(lower) || "vanilla".equals(lower) || "none".equals(lower)) {
                        rustChoice = "";
                    }
                    if (!rustChoice.equals(savedShader)) {
                        savedShader = rustChoice;
                        org.freedomsmp.client.FreedomGraphicsProbe.saveActiveShader(this, savedShader);
                    }
                }
            } catch (Throwable ignored) {}
            if (savedShader == null || savedShader.trim().isEmpty()) {
                android.system.Os.setenv("FREEDOM_ACTIVE_SHADER", "off", true);
            } else {
                android.system.Os.setenv("FREEDOM_ACTIVE_SHADER", savedShader.trim(), true);
            }
            android.system.Os.setenv("FREEDOM_APP_VERSION_CODE", String.valueOf(BuildConfig.VERSION_CODE), true);
            android.system.Os.setenv("FREEDOM_DEVICE_MODEL", android.os.Build.MANUFACTURER + " " + android.os.Build.MODEL, true);
            android.system.Os.setenv("FREEDOM_TOTAL_RAM_MB", String.valueOf(org.freedomsmp.client.FreedomGraphicsProbe.getTotalRamMb(this)), true);
            try {
                android.system.Os.setenv("FREEDOM_DEVICE_SPECS_JSON",
                        org.freedomsmp.client.FreedomGraphicsProbe.buildDeviceSpecsJson(this).toString(), true);
            } catch (Throwable ignored) {}
            String initialRenderScale = String.valueOf(org.freedomsmp.client.FreedomGraphicsProbe.getRenderScalePref(this));
            android.system.Os.setenv("FREEDOM_DEFAULT_RENDER_SCALE", initialRenderScale, true);
            android.system.Os.setenv("FREEDOM_RENDER_SCALE", initialRenderScale, true);
            android.system.Os.setenv("FREEDOM_DEFAULT_PRESET", String.valueOf(freedomPreset), true);
            // Adaptive frame governor: steps resolution scale / OIT / particles down only
            // when frame time exceeds ~22 ms, restores after calm. Never persists settings.
            android.system.Os.setenv("FREEDOM_FRAME_GOVERNOR", "1", true);
            android.system.Os.setenv("FREEDOM_GITHUB_UPDATE_REPO", BuildConfig.GITHUB_UPDATE_REPO, true);
            // The in-game updater compares GitHub releases with this version.
            android.system.Os.setenv("FREEDOM_APP_VERSION", BuildConfig.VERSION_NAME, true);
            boolean initPbOn = org.freedomsmp.client.FreedomFloatingMenu.isPerfBoostEnabledPref(this);
            int initPbFlags = org.freedomsmp.client.FreedomFloatingMenu.getPerfBoostFlagsPref(this);
            android.system.Os.setenv("FREEDOM_PERF_BOOST", (initPbOn ? "1:" : "0:") + initPbFlags, true);

            int targetFps = org.freedomsmp.client.FreedomFloatingMenu.getTargetFpsPref(this);
            // Fix C (v3.0.11): synchronous 1-frame-in-flight is an OOM/crash
            // emergency only (<=3.5GB or Safe Mode) — budget Vulkan keeps 2.
            boolean oomEmergency = isSafeMode || (totalRamMb > 0 && totalRamMb <= 3500L);
            android.system.Os.setenv("FREEDOM_OOM_EMERGENCY", oomEmergency ? "1" : "0", true);
            if (isLowRam4Gb || isSafeMode || isConstrainedMaliG57) {
                android.system.Os.setenv("FREEDOM_LOW_RAM_BUDGET", "1", true);
                // Keep <=4.2GB/PowerVR/Mali-G57 r41p0/TECNO KL4 phones within safe RSS thresholds
                // by capping default max chunks to 4 (3 in safe mode).
                android.system.Os.setenv("FREEDOM_MAX_CHUNKS", isSafeMode ? "3" : "4", true);
                android.system.Os.setenv("FREEDOM_TARGET_FPS", String.valueOf(targetFps), true);
            } else {
                android.system.Os.setenv("FREEDOM_LOW_RAM_BUDGET", "0", true);
            }
            if (isSafeMode) {
                android.system.Os.setenv("FREEDOM_SAFE_MODE", "1", true);
                freedomPreset = org.freedomsmp.client.FreedomGraphicsProbe.PRESET_VERY_LOW;
                android.system.Os.setenv("FREEDOM_DEFAULT_PRESET", String.valueOf(freedomPreset), true);
            } else {
                android.system.Os.setenv("FREEDOM_SAFE_MODE", "0", true);
            }
            if (!freedomUsername.isEmpty() && VALID_OFFLINE_USER.matcher(freedomUsername).matches()) {
                android.system.Os.setenv("FREEDOM_USERNAME", freedomUsername, true);
                new org.pumpkinvoice.app.VoicePrefs(this).setUsername(freedomUsername);
                // Backfill the launcher account prefs too, so every later
                // launch (and the security check-in) resolves the same name
                // even when this launch had no username Intent extra.
                getSharedPreferences("freedom_account_prefs", MODE_PRIVATE)
                        .edit().putString("offline_username", freedomUsername).apply();
                syncHorizonAccountsJson(freedomUsername);
            }
            if (it != null) {
                String rName = it.getStringExtra("freedom_remote_server_name");
                String rAddr = it.getStringExtra("freedom_remote_server_addr");
                String rJson = it.getStringExtra("freedom_remote_servers_json");
                String vHost = it.getStringExtra("freedom_voice_host");
                int vPort = it.getIntExtra("freedom_voice_port", 0);
                boolean mOffline = it.getBooleanExtra("freedom_maintenance_offline", false);
                if (vHost != null && !vHost.trim().isEmpty()) {
                    try { new org.pumpkinvoice.app.VoicePrefs(this).setHost(vHost.trim()); } catch (Throwable ignored) {}
                }
                if (vPort > 0) {
                    try { new org.pumpkinvoice.app.VoicePrefs(this).setPort(vPort); } catch (Throwable ignored) {}
                }
                if (rName != null && !rName.isEmpty()) android.system.Os.setenv("FREEDOM_REMOTE_SERVER_NAME", rName, true);
                if (rAddr != null && !rAddr.isEmpty()) android.system.Os.setenv("FREEDOM_REMOTE_SERVER_ADDR", rAddr, true);
                if (rJson != null && !rJson.isEmpty()) android.system.Os.setenv("FREEDOM_REMOTE_SERVERS_JSON", rJson, true);
                if (mOffline) android.system.Os.setenv("FREEDOM_MAINTENANCE_OFFLINE", "1", true);
            }
        } catch (Throwable ignored) {}
        configureFullscreenWindowBeforeCreate();
        sActiveInstance = this;
        loadGame();
        super.onCreate(savedInstanceState);
        try {
            boolean showCoords = getSharedPreferences("freedom_ui_prefs", MODE_PRIVATE)
                    .getBoolean("show_coordinates_hud", true);
            nativeSetShowCoordinates(showCoords);
        } catch (Throwable ignored) {}
        try {
            int modelsQ = org.freedomsmp.client.FreedomGraphicsProbe.getModelsQualityPref(this);
            long ramMb = org.freedomsmp.client.FreedomGraphicsProbe.getTotalRamMb(this);
            String gpu = android.os.Build.HARDWARE + " " + android.os.Build.DEVICE;
            nativeInitModels3d(modelsQ, ramMb, gpu);
        } catch (Throwable ignored) {}
        attachFullscreenInsetsListener();
        applyImmersiveFullscreen();
        applyHighRefreshRate(this,
                org.freedomsmp.client.FreedomGraphicsProbe.getDisplayHzPref(this));
        registerPhase4Monitors();
        freedomMenu = new org.freedomsmp.client.FreedomFloatingMenu(
                this,
                new org.freedomsmp.client.FreedomFloatingMenu.Callbacks() {
                    @Override public void onApplyGraphicsPreset(int presetId) {
                        org.freedomsmp.client.FreedomGraphicsProbe
                                .syncPresetPrefs(HorizonActivity.this, presetId);
                        try { nativeApplyGraphicsPreset(presetId); } catch (Throwable ignored) {}
                    }
                    @Override public void onApplyShader(String shaderFile) {
                        // Persist first so the choice survives a relaunch: a
                        // non-empty name becomes pending+active (pending is
                        // cleared once frames prove the boot healthy), and
                        // "" / "off" clears the saved active shader permanently.
                        String norm = shaderFile == null ? "" : shaderFile.trim();
                        String lower = norm.toLowerCase(java.util.Locale.ROOT);
                        boolean turningOff = lower.isEmpty() || "off".equals(lower) || "vanilla".equals(lower) || "none".equals(lower);
                        try {
                            org.freedomsmp.client.FreedomGraphicsProbe
                                    .markShaderPending(HorizonActivity.this, turningOff ? "" : norm);
                            java.io.File f = new java.io.File(getFilesDir(), "freedom_active_shader.txt");
                            try (java.io.FileOutputStream fos = new java.io.FileOutputStream(f)) {
                                fos.write((turningOff ? "off" : norm).getBytes(java.nio.charset.StandardCharsets.UTF_8));
                            }
                        } catch (Throwable ignored) {}
                        try { nativeSetVisualPolish(0); } catch (Throwable ignored) {}
                        try { nativeApplyShader(turningOff ? "off" : norm); } catch (Throwable ignored) {}
                    }
                    @Override public void onToggleFps(boolean enabled) {
                        try { nativeSetFpsOverlay(enabled); } catch (Throwable ignored) {}
                    }
                    @Override public void onToggleShowCoordinates(boolean enabled) {
                        try { nativeSetShowCoordinates(enabled); } catch (Throwable ignored) {}
                    }
                    @Override public void onResetAutoGraphics() {
                        resetAutoGraphics();
                    }
                    @Override public void onSubmitPinNow(String pin) {
                        try { nativeSubmitPin(pin); } catch (Throwable ignored) {}
                    }
                    @Override public void onSetPerformanceBoost(boolean enabled, int flags) {
                        try { nativeSetPerformanceBoost(enabled, flags); } catch (Throwable ignored) {}
                    }
                    @Override public void onSetAutoFpsTuner(boolean enabled) {
                        try { nativeSetAutoFpsTuner(enabled); } catch (Throwable ignored) {}
                    }
                    @Override public void onSetTargetFps(int fps) {
                        try { nativeSetTargetFps(fps); } catch (Throwable ignored) {}
                    }
                    @Override public void onSetRenderScale(int scalePct) {
                        int cleanScale = org.freedomsmp.client.FreedomGraphicsProbe
                                .saveRenderScalePref(HorizonActivity.this, scalePct);
                        try { nativeSetRenderScale(cleanScale); } catch (Throwable ignored) {}
                    }
                    @Override public void onSetDisplayHz(int hz) {
                        int cleanHz = org.freedomsmp.client.FreedomGraphicsProbe
                                .saveDisplayHzPref(HorizonActivity.this, hz);
                        applyHighRefreshRate(HorizonActivity.this, cleanHz);
                        try { nativeSetDisplayHz(cleanHz); } catch (Throwable ignored) {}
                    }
                    @Override public void onSetRenderDistance(int chunks) {
                        int cleanChunks = org.freedomsmp.client.FreedomGraphicsProbe
                                .saveRenderDistancePref(HorizonActivity.this, chunks);
                        try { nativeSetRenderDistance(cleanChunks); } catch (Throwable ignored) {}
                    }
                    @Override public String getLiveDiagInfo() {
                        try {
                            String info = nativeGetLiveDiagInfo();
                            if (info != null && !info.isEmpty()) return info;
                        } catch (Throwable ignored) {}
                        return getGpuDebugInfo();
                    }
                    @Override public String getPerfOverlaySummary() {
                        try {
                            String s = nativeGetPerfOverlaySummary();
                            return s != null ? s : "";
                        } catch (Throwable ignored) { return ""; }
                    }
                    @Override public String getLatestPerfSnapshotJson() {
                        try {
                            String s = nativeGetLatestPerfSnapshot();
                            return s != null ? s : "";
                        } catch (Throwable ignored) { return ""; }
                    }
                    @Override public void onSetPerfProfilerEnabled(boolean enabled) {
                        try { nativeSetPerfProfilerEnabled(enabled); } catch (Throwable ignored) {}
                    }
                    @Override public String getGpuDebugInfo() {
                        try {
                            String info = nativeGetGpuDebugInfo();
                            if (info != null && !info.isEmpty()) return info;
                        } catch (Throwable ignored) {}
                        return org.freedomsmp.client.FreedomGraphicsProbe.tierLabel(freedomTier);
                    }
                    @Override public String getInventoryJson() {
                        try {
                            String json = nativeGetInventoryJson();
                            if (json != null && !json.isEmpty()) return json;
                        } catch (Throwable ignored) {}
                        return "[]";
                    }
                    @Override public String getPlayerPosJson() {
                        try {
                            String json = nativeGetPlayerPosJson();
                            if (json != null && !json.isEmpty()) return json;
                        } catch (Throwable ignored) {}
                        return "{}";
                    }
                    @Override public void onSetMapWaypoint(String name, double x, double z, boolean clear) {
                        try {
                            nativeSetMapWaypoint(name != null ? name : "", x, z, clear);
                        } catch (Throwable ignored) {}
                    }
                    @Override public void onSetMinimapActive(boolean active) {
                        try { nativeSetMinimapActive(active); } catch (Throwable ignored) {}
                    }
                    @Override public int copyMinimapPixels(int[] outArgb, short[] outHeight) {
                        try { return nativeCopyMinimapPixels(outArgb, outHeight); } catch (Throwable ignored) { return 0; }
                    }
                    @Override public int copyMinimapSnapshot(int[] outArgb, short[] outHeight, long[] outMeta) {
                        try { return nativeCopyMinimapSnapshot(outArgb, outHeight, outMeta); } catch (Throwable ignored) { return 0; }
                    }
                    @Override public void onSetVisualPolish(int flags) {
                        try { nativeSetVisualPolish(flags); } catch (Throwable ignored) {}
                    }
                    @Override public void onSetNameplateHud(boolean enabled) {
                        try { nativeSetNameplateHud(enabled); } catch (Throwable ignored) {}
                    }
                    @Override public void onSendQuickCommand(String cmd) {
                        try { nativeSendQuickCommand(cmd != null ? cmd : ""); } catch (Throwable ignored) {}
                    }
                    @Override public org.freedomsmp.client.FreedomControlsManager.Callbacks getControlsCallbacks() {
                        return controlsCallbacks;
                    }
                },
                freedomTier,
                freedomPreset,
                freedomUsername);
        freedomMenu.attach();
        startLivePerfTelemetryWorker();
        org.freedomsmp.client.FreedomControlsManager.applySavedOnBoot(this, controlsCallbacks);
        // 30-second Crash-Safe Boot tracking
        org.freedomsmp.client.FreedomGraphicsProbe.markSessionStarted(this);
        if (org.freedomsmp.client.FreedomGraphicsProbe.consumeJustEnteredSafeMode(this)) {
            new android.os.Handler(android.os.Looper.getMainLooper()).postDelayed(new Runnable() {
                @Override public void run() {
                    android.widget.Toast.makeText(
                            HorizonActivity.this,
                            "ক্র্যাশ প্রতিরোধে Safe Very Low মোড চালু করা হয়েছে (৩ চাঙ্ক, ৫০% স্কেল)",
                            android.widget.Toast.LENGTH_LONG).show();
                }
            }, 1500L);
        }
        new android.os.Handler(android.os.Looper.getMainLooper()).postDelayed(new Runnable() {
            @Override public void run() {
                if (!isFinishing() && !isDestroyed()) {
                    org.freedomsmp.client.FreedomGraphicsProbe.markSessionHealthy(HorizonActivity.this);
                    // Safe Ultra-Low is a one-crash fallback, not a permanent
                    // downgrade: a session that stayed healthy for 20 s
                    // restores the normal budget limits on the next launch.
                    if (org.freedomsmp.client.FreedomGraphicsProbe.isSafeUltraLowMode(HorizonActivity.this)) {
                        org.freedomsmp.client.FreedomGraphicsProbe.clearSafeUltraLowMode(HorizonActivity.this);
                    }
                }
            }
        }, 20000L);
        // Offload APK/certificate hashing and integrity probe off the UI thread to prevent ANR stalls.
        new Thread(new Runnable() {
            @Override public void run() {
                try {
                    String certSha = org.freedomsmp.client.FreedomSecurityManager.computeCertSha256(HorizonActivity.this);
                    String apkPath = getApplicationInfo() != null ? getApplicationInfo().sourceDir : "";
                    nativeStartIntegrityProbe(getFilesDir().getAbsolutePath(), apkPath != null ? apkPath : "", certSha);
                } catch (Throwable ignored) {}
            }
        }, "freedom-integrity-init").start();
        try {
            org.freedomsmp.client.FreedomSecurityManager.startPeriodicCheckin(this, freedomUsername);
            org.freedomsmp.client.FreedomSkinsTab.syncManualEventAsync(this);
        } catch (Throwable ignored) {}
    }

    /**
     * Writes/updates the first-launch offline username into Horizon's exact accounts.json
     * schema (`accounts`, `selected`, `offline`, `offline_selected`) before Rust starts.
     */
    /** Registers thermal status (API 29+) and main-thread stall pulse when enabled. */
    private void registerPhase4Monitors() {
        if (!phase4Flag("FREEDOM_UI_ZERO_BLOCK", true)) return;
        if (android.os.Build.VERSION.SDK_INT >= 29) {
            try {
                android.os.PowerManager pm =
                        (android.os.PowerManager) getSystemService(android.content.Context.POWER_SERVICE);
                if (pm != null) {
                    pm.addThermalStatusListener(
                            new android.os.PowerManager.OnThermalStatusChangedListener() {
                                @Override public void onThermalStatusChanged(int status) {
                                    try { nativeOnThermalStatus(status); } catch (Throwable ignored) {}
                                }
                            });
                    try { nativeOnThermalStatus(pm.getCurrentThermalStatus()); } catch (Throwable ignored) {}
                }
            } catch (Throwable ignored) {}
        }
        try {
            final android.view.Choreographer choreographer = android.view.Choreographer.getInstance();
            final long[] lastNanos = new long[]{0L};
            choreographer.postFrameCallback(new android.view.Choreographer.FrameCallback() {
                @Override public void doFrame(long frameTimeNanos) {
                    long previous = lastNanos[0];
                    lastNanos[0] = frameTimeNanos;
                    if (previous > 0L) {
                        long gapMs = (frameTimeNanos - previous) / 1_000_000L;
                        if (gapMs >= 200L) {
                            try { nativeOnUiStall(gapMs); } catch (Throwable ignored) {}
                        }
                    }
                    choreographer.postFrameCallback(this);
                }
            });
        } catch (Throwable ignored) {}
    }

    private void syncHorizonAccountsJson(String username) {
        if (username == null || !VALID_OFFLINE_USER.matcher(username).matches()) return;
        if (phase4Flag("FREEDOM_UI_ZERO_BLOCK", true)
                && android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            final String name = username;
            ACCOUNT_IO.execute(new Runnable() {
                @Override public void run() { syncHorizonAccountsJsonNow(name); }
            });
            return;
        }
        syncHorizonAccountsJsonNow(username);
    }

    private void syncHorizonAccountsJsonNow(String username) {
        if (username == null || !VALID_OFFLINE_USER.matcher(username).matches()) return;
        try {
            java.io.File filesDir = getFilesDir();
            if (filesDir != null && !filesDir.exists()) filesDir.mkdirs();
            java.io.File accFile = new java.io.File(filesDir, "accounts.json");
            org.json.JSONObject root;
            if (accFile.exists() && accFile.length() > 0) {
                byte[] data = new byte[(int) accFile.length()];
                try (java.io.FileInputStream fis = new java.io.FileInputStream(accFile)) {
                    int off = 0, n;
                    while (off < data.length && (n = fis.read(data, off, data.length - off)) > 0) {
                        off += n;
                    }
                }
                String raw = new String(data, java.nio.charset.StandardCharsets.UTF_8);
                root = new org.json.JSONObject(raw);
            } else {
                root = new org.json.JSONObject();
                root.put("accounts", new org.json.JSONArray());
                root.put("selected", org.json.JSONObject.NULL);
            }
            if (!root.has("accounts")) {
                root.put("accounts", new org.json.JSONArray());
            }
            org.json.JSONArray offline = root.optJSONArray("offline");
            if (offline == null) {
                offline = new org.json.JSONArray();
            }
            boolean exists = false;
            for (int i = 0; i < offline.length(); i++) {
                String item = offline.optString(i, "");
                if (item.equalsIgnoreCase(username)) {
                    exists = true;
                    break;
                }
            }
            if (!exists) {
                offline.put(username);
            }
            root.put("offline", offline);
            if (root.isNull("selected") || root.optString("selected", "").isEmpty()) {
                root.put("selected", org.json.JSONObject.NULL);
                root.put("offline_selected", username);
            }
            java.io.File tmp = new java.io.File(filesDir, "accounts.json.tmp");
            try (java.io.FileOutputStream fos = new java.io.FileOutputStream(tmp)) {
                fos.write(root.toString(2).getBytes(java.nio.charset.StandardCharsets.UTF_8));
                fos.flush();
            }
            if (!tmp.renameTo(accFile)) {
                try (java.io.FileOutputStream fos = new java.io.FileOutputStream(accFile)) {
                    fos.write(root.toString(2).getBytes(java.nio.charset.StandardCharsets.UTF_8));
                    fos.flush();
                }
                tmp.delete();
            }
        } catch (Throwable err) {
            android.util.Log.w("HorizonActivity", "syncHorizonAccountsJson failed", err);
        }
    }

    @Override protected void onPause() {
        activityPaused = true;
        mainHandler.removeCallbacks(titlePollRunnable);
        if (freedomMenu != null) freedomMenu.onPause();
        super.onPause();
    }

    @Override protected void onDestroy() {
        stopLivePerfTelemetryWorker();
        if (sActiveInstance == this) sActiveInstance = null;
        org.freedomsmp.client.FreedomGraphicsProbe.markSessionHealthy(this);
        if (freedomMenu != null) freedomMenu.onDestroy();
        super.onDestroy();
        // A genuine exit kills the process so every launch starts with fresh
        // native memory, no leaked Vulkan swapchain and no stale worker threads.
        // Rotation/config changes and recents-backgrounding keep the process.
        if (pendingFullscreenSync != null) {
            mainHandler.removeCallbacks(pendingFullscreenSync);
            pendingFullscreenSync = null;
        }
        if (isFinishing() && !isChangingConfigurations()) {
            final int pid = android.os.Process.myPid();
            mainHandler.postDelayed(new Runnable() {
                @Override public void run() {
                    android.os.Process.killProcess(pid);
                    Runtime.getRuntime().exit(0);
                }
            }, 150L);
        }
    }

    @Override public void onConfigurationChanged(android.content.res.Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        applyImmersiveFullscreen();
        scheduleFullscreenSync();
    }

    /** Sets edge-to-edge fullscreen before the native window and surface exist. */
    private void configureFullscreenWindowBeforeCreate() {
        try {
            android.view.Window window = getWindow();
            if (window == null) return;
            android.view.WindowManager.LayoutParams lp = window.getAttributes();
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                lp.layoutInDisplayCutoutMode =
                        android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
                window.setDecorFitsSystemWindows(false);
            } else if (android.os.Build.VERSION.SDK_INT >= 28) {
                lp.layoutInDisplayCutoutMode =
                        android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            }
            window.setAttributes(lp);
        } catch (Throwable ignored) {}
    }

    /** Hides status and navigation bars with swipe-to-reveal transient bars. */
    @SuppressWarnings("deprecation")
    private void applyImmersiveFullscreen() {
        try {
            android.view.Window window = getWindow();
            if (window == null) return;
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                window.setDecorFitsSystemWindows(false);
                android.view.WindowInsetsController controller = window.getInsetsController();
                if (controller != null) {
                    controller.setSystemBarsBehavior(
                            android.view.WindowInsetsController
                                    .BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                    controller.hide(android.view.WindowInsets.Type.systemBars());
                }
            }
            // Layers must fill the whole panel on every API level so a delayed
            // navigation-bar inset never leaves a 23 px cut at the bottom.
            android.view.View decor = window.getDecorView();
            if (decor != null) {
                decor.setSystemUiVisibility(
                        android.view.View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                                | android.view.View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                                | android.view.View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                                | android.view.View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                                | android.view.View.SYSTEM_UI_FLAG_FULLSCREEN
                                | android.view.View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
            }
        } catch (Throwable ignored) {}
    }

    /** Re-syncs bars and layout once rotation/inset animations settle. */
    private void attachFullscreenInsetsListener() {
        if (insetsListenerAttached) return;
        try {
            android.view.Window window = getWindow();
            if (window == null) return;
            android.view.View decor = window.getDecorView();
            if (decor == null) return;
            decor.setOnApplyWindowInsetsListener(new android.view.View.OnApplyWindowInsetsListener() {
                @Override public android.view.WindowInsets onApplyWindowInsets(
                        android.view.View v, android.view.WindowInsets insets) {
                    scheduleFullscreenSync();
                    return v.onApplyWindowInsets(insets);
                }
            });
            insetsListenerAttached = true;
        } catch (Throwable ignored) {}
    }

    /** Debounced (250 ms) re-apply after rotation/insets; never resizes the surface. */
    private void scheduleFullscreenSync() {
        if (pendingFullscreenSync != null) mainHandler.removeCallbacks(pendingFullscreenSync);
        pendingFullscreenSync = new Runnable() {
            @Override public void run() {
                pendingFullscreenSync = null;
                if (isFinishing() || isDestroyed()) return;
                applyImmersiveFullscreen();
                applyHighRefreshRate(HorizonActivity.this,
                        org.freedomsmp.client.FreedomGraphicsProbe.getDisplayHzPref(HorizonActivity.this));
            }
        };
        mainHandler.postDelayed(pendingFullscreenSync, 250L);
    }

    @Override public void onLowMemory() {
        super.onLowMemory();
        try {
            if (freedomMenu != null) {
                freedomMenu.onTrimMemory(android.content.ComponentCallbacks2.TRIM_MEMORY_COMPLETE);
            }
        } catch (Throwable ignored) {}
        try {
            nativeOnLowMemory();
        } catch (Throwable ignored) {}
    }

    @Override public void onTrimMemory(int level) {
        super.onTrimMemory(level);
        if (level >= android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE
                || level == android.content.ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN
                || level >= android.content.ComponentCallbacks2.TRIM_MEMORY_BACKGROUND) {
            try {
                if (freedomMenu != null) {
                    freedomMenu.onTrimMemory(level);
                }
            } catch (Throwable ignored) {}
            try {
                nativeTrimMemory(level);
            } catch (Throwable ignored) {}
        }
    }

    @Override public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == org.freedomsmp.client.FreedomFloatingMenu.REQ_RECORD_AUDIO
                && grantResults != null && grantResults.length > 0
                && grantResults[0] == android.content.pm.PackageManager.PERMISSION_GRANTED) {
            if (freedomMenu != null) freedomMenu.onMicPermissionGranted();
        }
    }

    private volatile String launchGraphicsApi = "auto";
    private volatile long fpsWindowStartMs = 0L;
    private volatile int fpsWindowFrames = 0;
    private volatile long slowFpsSinceMs = 0L;
    private volatile boolean slowFpsFallbackApplied = false;

    public void onNativeFrameRendered(int frameNum) {
        if (frameNum >= 10 && !bootMarked) {
            bootMarked = true;
            org.freedomsmp.client.FreedomGraphicsProbe.markBootSucceeded(this);
            // Only the pending (crash-guard) marker is cleared once the boot
            // is proven healthy; the saved active shader pref intentionally
            // stays, so the shader is restored on the next relaunch.
            org.freedomsmp.client.FreedomGraphicsProbe.clearShaderPending(this);
        }
        if (frameNum >= 60 && !sessionHealthyMarked) {
            sessionHealthyMarked = true;
            org.freedomsmp.client.FreedomGraphicsProbe.markSessionHealthy(this);
        }
        // Slow-FPS Auto-Watchdog: after boot settles, if FPS < 10 continuously for 8+ s
        // while Shader is OFF, record diagnostics and step down next launch safely.
        if (frameNum >= 90 && !slowFpsFallbackApplied) {
            long now = android.os.SystemClock.elapsedRealtime();
            if (fpsWindowStartMs == 0L) {
                fpsWindowStartMs = now;
                fpsWindowFrames = 1;
            } else {
                fpsWindowFrames++;
                long elapsed = now - fpsWindowStartMs;
                if (elapsed >= 1000L) {
                    final double fps = (fpsWindowFrames * 1000.0) / elapsed;
                    fpsWindowStartMs = now;
                    fpsWindowFrames = 0;
                    String shader = "";
                    try { shader = org.freedomsmp.client.FreedomGraphicsProbe.getActiveShader(this); } catch (Throwable ignored) {}
                    boolean shaderOff = (shader == null || shader.trim().isEmpty());
                    if (shaderOff && fps > 0.1 && fps < 10.0) {
                        if (slowFpsSinceMs == 0L) {
                            slowFpsSinceMs = now;
                        } else if ((now - slowFpsSinceMs) >= 8000L) {
                            slowFpsFallbackApplied = true;
                            final String action = org.freedomsmp.client.FreedomGraphicsProbe
                                    .applySlowFpsFallback(this, fps, freedomPreset, launchGraphicsApi);
                            runOnUiThread(new Runnable() {
                                @Override public void run() {
                                    try {
                                        if (!isFinishing() && !isDestroyed()) {
                                            android.widget.Toast.makeText(
                                                    HorizonActivity.this,
                                                    "Low FPS detected (" + Math.round(fps) + " FPS) — " + action,
                                                    android.widget.Toast.LENGTH_LONG).show();
                                        }
                                    } catch (Throwable ignored) {}
                                }
                            });
                        }
                    } else {
                        slowFpsSinceMs = 0L;
                    }
                }
            }
        }
    }

    public void onShaderStatusChanged(final String status) {
        // An explicit OFF status (including the Vanilla preset) clears the
        // saved active shader; any other status only clears the pending
        // crash-guard marker and leaves the saved active shader intact.
        if (status != null && (status.startsWith("OFF") || status.startsWith("Shader Error"))) {
            org.freedomsmp.client.FreedomGraphicsProbe.saveActiveShader(this, "");
        }
        org.freedomsmp.client.FreedomGraphicsProbe.clearShaderPending(this);
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (freedomMenu != null) freedomMenu.onShaderStatusChanged(status);
            }
        });
    }

    public void setPerformanceBoostFromRust(final boolean enabled, final int flags) {
        org.freedomsmp.client.FreedomFloatingMenu.savePerfBoostPref(this, enabled, flags);
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (freedomMenu != null) freedomMenu.syncPerfBoostState(enabled, flags);
            }
        });
    }

    public void onShaderReverted() {
        // A genuine shader failure/revert: clear the saved active shader so
        // the crashing shader is not restored again on the next launch.
        org.freedomsmp.client.FreedomGraphicsProbe.saveActiveShader(this, "");
        org.freedomsmp.client.FreedomGraphicsProbe.clearShaderPending(this);
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (freedomMenu != null) freedomMenu.onShaderReverted();
            }
        });
    }

    public void onFreedomVoiceAuth(final String username, final String code, final String host, final int port) {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!isFinishing() && !isDestroyed() && freedomMenu != null) {
                    freedomMenu.onAutoVoiceAuth(username, code, host, port);
                }
            }
        });
    }

    public void onFreedomServerJoined(final String username) {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!isFinishing() && !isDestroyed() && freedomMenu != null) {
                    freedomMenu.onServerJoined(username);
                }
            }
        });
    }

    public void onFreedomPlaytimeEvent(
            String kind, String username, String mode, String serverAddr, String sessionId, int elapsedSecs) {
        String activeUser = username != null ? username.trim() : "";
        if (activeUser.isEmpty()) activeUser = freedomUsername != null ? freedomUsername.trim() : "";
        if (activeUser.isEmpty()) activeUser = resolveFreedomUsername(null);
        org.freedomsmp.client.FreedomSecurityManager.sendPlaytimeEventAsync(
                this, kind, activeUser, mode, serverAddr, sessionId, elapsedSecs);
    }

    public void onFreedomServerActivity(String username, String serverName, String serverAddress) {
        // Use the same active offline username everywhere: the Rust-passed
        // name when non-empty, otherwise the launcher-entered saved name.
        String activeUser = username != null ? username.trim() : "";
        if (activeUser.isEmpty()) {
            activeUser = freedomUsername != null ? freedomUsername.trim() : "";
        }
        if (activeUser.isEmpty()) {
            activeUser = resolveFreedomUsername(null);
        }
        org.freedomsmp.client.FreedomSecurityManager.reportServerActivityAsync(
                this, activeUser, serverName, serverAddress);
    }

    public void showFreedomToast(final String msg) {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                android.widget.Toast.makeText(HorizonActivity.this, msg, android.widget.Toast.LENGTH_LONG).show();
            }
        });
    }

    public void onTitleScreenChanged(final boolean onTitle) {
        onTitleScreen = onTitle;
        mainHandler.post(new Runnable() {
            @Override public void run() {
                mainHandler.removeCallbacks(titlePollRunnable);
                if (onTitle && !activityPaused && !isFinishing() && !isDestroyed()) {
                    mainHandler.post(titlePollRunnable);
                }
            }
        });
    }

    private void pollTitleStatusAsync() {
        ACCOUNT_IO.execute(new Runnable() {
            @Override public void run() {
                if (!onTitleScreen || activityPaused || isFinishing() || isDestroyed()) return;
                org.freedomsmp.client.FreedomEconomyClient.ServerLiveStatus st =
                        org.freedomsmp.client.FreedomEconomyClient.fetchServerStatus(HorizonActivity.this);
                int level = 1;
                try {
                    String rawName = freedomUsername != null && !freedomUsername.isEmpty()
                            ? freedomUsername : resolveFreedomUsername(null);
                    if (rawName != null && !rawName.isEmpty()) {
                        String u = java.net.URLEncoder.encode(rawName, "UTF-8");
                        String prof = org.freedomsmp.client.FreedomSecurityManager.apiGet(
                                HorizonActivity.this, "/api/features/profile?username=" + u, 3500);
                        if (prof != null && !prof.isEmpty()) {
                            org.json.JSONObject po = new org.json.JSONObject(prof);
                            level = Math.max(1, po.optInt("level", 1));
                        }
                    }
                } catch (Throwable ignored) {}
                String skinId = org.freedomsmp.client.FreedomSkinsTab.getSelectedSkinId(HorizonActivity.this);
                String skinName = skinId != null ? skinId.replace("custom:", "").replace(".png", "").replace("_", " ") : "Default";
                try {
                    nativeUpdateTitleStatus(
                            st.online, st.pingMs, st.playersOnline, st.maxPlayers,
                            st.uptimeSecs, level, skinName);
                } catch (Throwable ignored) {}
            }
        });
    }

    public void onOpenControlsManager() {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!isFinishing() && !isDestroyed()) {
                    if (freedomMenu != null) {
                        freedomMenu.openTabDirectly(5);
                    } else {
                        org.freedomsmp.client.FreedomControlsManager.showManagerModal(
                                HorizonActivity.this, controlsCallbacks);
                    }
                }
            }
        });
    }

    public void onOpenSkinWardrobe() {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!isFinishing() && !isDestroyed() && freedomMenu != null) {
                    freedomMenu.openTabDirectly(3);
                }
            }
        });
    }

    public void setFloatingOrbEnabled(final boolean enabled) {
        org.freedomsmp.client.FreedomFloatingMenu.setOrbEnabledPref(this, enabled);
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (freedomMenu != null) {
                    freedomMenu.setOrbEnabled(enabled);
                }
            }
        });
    }

    public void resetAutoGraphics() {
        org.freedomsmp.client.FreedomGraphicsProbe.resetAutoGraphics(this);
    }

    private void loadGame() {
        if (loaded) {
            return;
        }
        loaded = true;
        java.io.File build = NativeMods.chosen(this, versionName());
        if (build != null) {
            try {
                android.system.Os.setenv("HORIZON_GAME_LIBRARY", build.getPath(), true);
                System.load(build.getPath());
                nativeLibrary = build;
                return;
            } catch (Throwable e) {
                NativeMods.setAside(
                        this,
                        "The native-mod build could not be loaded ("
                                + e.getClass().getSimpleName()
                                + "); starting without native mods.");
            }
        }
        try {
            android.system.Os.unsetenv("HORIZON_GAME_LIBRARY");
        } catch (android.system.ErrnoException ignored) {
        }
        System.loadLibrary("horizon_android");
    }

    public String versionName() {
        try {
            String v = getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
            return v != null ? v : "";
        } catch (android.content.pm.PackageManager.NameNotFoundException e) {
            return "";
        }
    }

    @SuppressWarnings("deprecation")
    public boolean releaseBuild() {
        try {
            android.content.pm.Signature[] sigs =
                    getPackageManager()
                            .getPackageInfo(
                                    getPackageName(),
                                    android.content.pm.PackageManager.GET_SIGNATURES)
                            .signatures;
            if (sigs == null || sigs.length == 0) {
                return false;
            }
            byte[] digest =
                    java.security.MessageDigest.getInstance("SHA-256")
                            .digest(sigs[0].toByteArray());
            StringBuilder hex = new StringBuilder(digest.length * 2);
            for (byte b : digest) {
                hex.append(String.format("%02x", b & 0xff));
            }
            return RELEASE_SIGNER.equals(hex.toString());
        } catch (Exception e) {
            return false;
        }
    }

    public void firstFrame() {
        org.freedomsmp.client.FreedomCrashReporter.markFirstFrameReached(this);
        // Upload pending crash reports now that the remote config (security API
        // URL) is saved and the game thread is running.
        org.freedomsmp.client.FreedomCrashReporter.syncPendingReportsAsync(this);
        NativeMods.started(this);
        askModPermissions();
        try {
            boolean tunerOn = org.freedomsmp.client.FreedomFloatingMenu.isAutoFpsTunerEnabledPref(this);
            nativeSetAutoFpsTuner(tunerOn);
        } catch (Throwable ignored) {}
    }

    private void askModPermissions() {
        if (nativeLibrary == null) {
            return;
        }
        final java.util.Map<String, java.util.List<String>> wanted = NativeMods.permissions(nativeLibrary);
        if (wanted == null || wanted.isEmpty() || NativeMods.permissionsDeclined(nativeLibrary)) {
            return;
        }
        java.util.ArrayList<String> permList = new java.util.ArrayList<>();
        for (String key : wanted.keySet()) {
            if ("microphone".equalsIgnoreCase(key)) {
                permList.add(android.Manifest.permission.RECORD_AUDIO);
            }
        }
        if (permList.isEmpty()) {
            return;
        }
        final String[] permissions = permList.toArray(new String[0]);
        runOnUiThread(
                new Runnable() {
                    @Override
                    public void run() {
                        java.util.ArrayList<String> missing = new java.util.ArrayList<>();
                        for (String p : permissions) {
                            if (checkSelfPermission(p)
                                    != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                                missing.add(p);
                            }
                        }
                        if (!missing.isEmpty()) {
                            requestPermissions(
                                    missing.toArray(new String[0]), REQUEST_MOD_PERMISSIONS);
                        }
                    }
                });
    }

    public void restart() {
        runOnUiThread(
                new Runnable() {
                    @Override
                    public void run() {
                        android.content.Intent launch =
                                getPackageManager().getLaunchIntentForPackage(getPackageName());
                        if (launch == null) {
                            launch =
                                    new android.content.Intent(
                                            HorizonActivity.this, HorizonActivity.class);
                        }
                        if (freedomUsername != null && !freedomUsername.isEmpty()) {
                            launch.putExtra("freedom_username", freedomUsername);
                        }
                        launch.addFlags(
                                android.content.Intent.FLAG_ACTIVITY_NEW_TASK
                                        | android.content.Intent.FLAG_ACTIVITY_CLEAR_TASK);
                        startActivity(launch);
                        Runtime.getRuntime().exit(0);
                    }
                });
    }

    private boolean gameStateApplied = false;

    /** Reports active gameplay to Android GameManager (API 31+) without per-frame IPC. */
    private void reportGameStateIfNeeded() {
        if (gameStateApplied || android.os.Build.VERSION.SDK_INT < 31) return;
        gameStateApplied = true;
        try {
            android.app.GameManager gm = getSystemService(android.app.GameManager.class);
            if (gm != null && android.os.Build.VERSION.SDK_INT >= 33) {
                gm.setGameState(new android.app.GameState(
                        false, android.app.GameState.MODE_GAMEPLAY_INTERRUPTIBLE));
            }
        } catch (Throwable ignored) {}
    }

    @Override protected void onResume() {
        super.onResume();
        activityPaused = false;
        if (onTitleScreen) {
            mainHandler.removeCallbacks(titlePollRunnable);
            mainHandler.post(titlePollRunnable);
        }
        if (freedomMenu != null) {
            freedomMenu.onResume();
        }
        applyImmersiveFullscreen();
        applyHighRefreshRate(this,
                org.freedomsmp.client.FreedomGraphicsProbe.getDisplayHzPref(this));
        reportGameStateIfNeeded();
    }

    @Override public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus && freedomMenu != null) {
            freedomMenu.ensureAttached();
        }
        if (hasFocus) {
            applyImmersiveFullscreen();
            applyHighRefreshRate(this,
                    org.freedomsmp.client.FreedomGraphicsProbe.getDisplayHzPref(this));
            scheduleFullscreenSync();
        }
    }

    public static void applyHighRefreshRate(final android.app.Activity activity, final int preferredHz) {
        if (activity == null) return;
        activity.runOnUiThread(new Runnable() {
            @Override public void run() {
                try {
                    android.view.Window window = activity.getWindow();
                    if (window == null) return;
                    android.view.Display display = window.getWindowManager().getDefaultDisplay();
                    if (display == null) return;
                    // preferredHz <= 0 means "use the saved selection" for
                    // legacy callers; the saved pref itself resolves to
                    // 60 Hz on budget/safe devices before any explicit
                    // choice, and to Auto (0) otherwise. An explicit
                    // 40/60/70/90/120 is honoured as-is, and an explicit
                    // saved Auto (0 after resolution) picks the highest
                    // supported mode instead of forcing 60.
                    int effectivePreferredHz = preferredHz;
                    if (effectivePreferredHz <= 0) {
                        effectivePreferredHz = org.freedomsmp.client.FreedomGraphicsProbe
                                .getDisplayHzPref(activity);
                    }
                    android.view.Display.Mode current = display.getMode();
                    android.view.Display.Mode[] modes = display.getSupportedModes();
                    android.view.Display.Mode best = current;
                    android.view.Display.Mode closest = null;
                    float closestDiff = Float.MAX_VALUE;
                    if (modes != null) {
                        for (android.view.Display.Mode m : modes) {
                            if (current != null && (m.getPhysicalWidth() != current.getPhysicalWidth()
                                    || m.getPhysicalHeight() != current.getPhysicalHeight())) {
                                continue;
                            }
                            if (effectivePreferredHz > 0) {
                                float diff = Math.abs(m.getRefreshRate() - effectivePreferredHz);
                                if (diff < 1.5f) {
                                    best = m;
                                    closest = m;
                                    break;
                                }
                                if (diff < closestDiff) {
                                    closestDiff = diff;
                                    closest = m;
                                }
                            } else if (best == null || m.getRefreshRate() > best.getRefreshRate()) {
                                best = m;
                            }
                        }
                    }
                    // Unsupported explicit rate: clamp gracefully to the
                    // closest supported mode at this resolution.
                    if (effectivePreferredHz > 0 && closest != null) {
                        best = closest;
                    }
                    android.view.WindowManager.LayoutParams lp = window.getAttributes();
                    float targetRate = 0.0f;
                    int targetModeId = -1;
                    if (best != null) {
                        targetModeId = best.getModeId();
                        targetRate = best.getRefreshRate();
                    } else if (effectivePreferredHz > 0) {
                        targetRate = (float) effectivePreferredHz;
                    }
                    // Only mutate the window when the target actually differs;
                    // repeated setAttributes fights SurfaceFlinger (120<->60 Hz).
                    boolean modeAlreadySet = current != null && best != null
                            && current.getModeId() == best.getModeId()
                            && Math.abs(current.getRefreshRate() - targetRate) < 0.5f
                            && lp.preferredDisplayModeId == targetModeId
                            && Math.abs(lp.preferredRefreshRate - targetRate) < 0.5f;
                    if (!modeAlreadySet && targetRate > 0.0f) {
                        if (targetModeId >= 0) lp.preferredDisplayModeId = targetModeId;
                        lp.preferredRefreshRate = targetRate;
                        window.setAttributes(lp);
                    }

                    if (android.os.Build.VERSION.SDK_INT >= 30 && targetRate > 0.0f) {
                        try {
                            android.view.View decor = window.getDecorView();
                            applyFrameRateToSurfaceViews(decor, targetRate);
                        } catch (Throwable ignored) {}
                    }
                } catch (Throwable ignored) {}
            }
        });
    }

    /** Finds every SurfaceView below the decor and pins its frame rate. */
    private static boolean applyFrameRateToSurfaceViews(android.view.View view, float rate) {
        if (view == null) return false;
        boolean applied = false;
        if (view instanceof android.view.SurfaceView) {
            android.view.Surface s = ((android.view.SurfaceView) view).getHolder().getSurface();
            if (s != null && s.isValid()) {
                s.setFrameRate(rate, android.view.Surface.FRAME_RATE_COMPATIBILITY_DEFAULT);
                applied = true;
            }
        } else if (view instanceof android.view.ViewGroup) {
            android.view.ViewGroup vg = (android.view.ViewGroup) view;
            for (int i = 0; i < vg.getChildCount(); i++) {
                if (applyFrameRateToSurfaceViews(vg.getChildAt(i), rate)) applied = true;
            }
        }
        return applied;
    }

    @Override protected void onActivityResult(int request, int result, android.content.Intent data) {
        super.onActivityResult(request, result, data);
        if (request == org.freedomsmp.client.FreedomSkinsTab.REQ_PICK_SKIN) {
            if (result == -1 && data != null && data.getData() != null && freedomMenu != null) {
                freedomMenu.onSkinPicked(data.getData());
            }
            return;
        }
        if (request == org.freedomsmp.client.FreedomControlsManager.REQ_IMPORT_LAYOUT) {
            if (result == -1 && data != null && data.getData() != null) {
                org.freedomsmp.client.FreedomControlsManager.handleImportedLayoutUri(
                        this, data.getData(), controlsCallbacks);
            }
            return;
        }
        if (request != 4101 && request != 4102 && request != 4103) return;
        try {
            android.net.Uri uri = (data == null) ? null : data.getData();
            if (result == -1 && uri != null && request == 4102) {
                try {
                    final int takeFlags = data.getFlags()
                            & (android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION
                             | android.content.Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
                    getContentResolver().takePersistableUriPermission(
                            uri,
                            takeFlags != 0 ? takeFlags : android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION);
                } catch (Throwable ignored) {}
            }
            nativeDocumentResult(request, result, uri == null ? null : uri.toString());
        } catch (Throwable err) {
            android.util.Log.e("HorizonActivity", "onActivityResult failed", err);
            try {
                nativeDocumentResult(request, 0, null);
            } catch (Throwable ignored) {}
        }
    }

    public static String copyFolderTree(android.content.Context context, String treeUriString, String destDirPath) {
        sCancelFolderCopy = false;
        sCopyFilesDone = 0;
        sCopyFilesTotal = 0;
        sCopyCurrentFile = "Scanning folder...";
        try {
            if (context == null || treeUriString == null || destDirPath == null) {
                return "ERROR: Invalid folder import arguments";
            }
            android.net.Uri treeUri = android.net.Uri.parse(treeUriString);
            String treeDocId;
            try {
                treeDocId = android.provider.DocumentsContract.getTreeDocumentId(treeUri);
            } catch (Throwable e) {
                treeDocId = android.provider.DocumentsContract.getDocumentId(treeUri);
            }
            if (treeDocId == null || treeDocId.isEmpty()) {
                return "ERROR: Could not resolve selected folder ID";
            }

            String folderName = null;
            try {
                android.net.Uri docUri = android.provider.DocumentsContract.buildDocumentUriUsingTree(treeUri, treeDocId);
                try (android.database.Cursor c = context.getContentResolver().query(
                        docUri,
                        new String[]{android.provider.DocumentsContract.Document.COLUMN_DISPLAY_NAME},
                        null, null, null)) {
                    if (c != null && c.moveToFirst() && !c.isNull(0)) {
                        String name = c.getString(0);
                        if (name != null && !name.trim().isEmpty()) {
                            folderName = name.trim();
                        }
                    }
                }
            } catch (Throwable ignored) {}

            if (folderName == null || folderName.isEmpty()) {
                String fallback = treeDocId;
                int slash = Math.max(fallback.lastIndexOf('/'), fallback.lastIndexOf(':'));
                if (slash >= 0 && slash + 1 < fallback.length()) {
                    fallback = fallback.substring(slash + 1).trim();
                }
                folderName = fallback.isEmpty() ? "imported_world" : fallback;
            }

            folderName = folderName.replaceAll("[/\\\\:*?\"<>|\\p{Cntrl}]", "_").trim();
            if (folderName.isEmpty() || ".".equals(folderName) || "..".equals(folderName)) {
                folderName = "imported_world";
            }

            java.io.File baseDir = new java.io.File(destDirPath);
            if (!baseDir.exists()) {
                baseDir.mkdirs();
            }
            java.io.File destFolder = new java.io.File(baseDir, folderName);
            int suffix = 1;
            while (destFolder.exists()) {
                destFolder = new java.io.File(baseDir, folderName + " (" + suffix + ")");
                suffix++;
            }
            if (!destFolder.mkdirs() && !destFolder.exists()) {
                return "ERROR: Failed to create destination folder " + destFolder.getName();
            }

            int[] totalCounter = new int[]{0};
            countFolderFiles(context.getContentResolver(), treeUri, treeDocId, 0, totalCounter);
            sCopyFilesTotal = Math.max(totalCounter[0], 1);

            int[] fileCount = new int[]{0};
            copyFolderChildren(context.getContentResolver(), treeUri, treeDocId, destFolder, 0, fileCount);
            if (sCancelFolderCopy) {
                deleteRecursive(destFolder);
                return "ERROR: Import cancelled";
            }
            if (fileCount[0] == 0) {
                deleteRecursive(destFolder);
                return "ERROR: Selected folder was empty or required direct SAF stream";
            }
            return destFolder.getName();
        } catch (Throwable err) {
            android.util.Log.e("HorizonActivity", "copyFolderTree failed", err);
            String msg = err.getMessage();
            return "ERROR: " + (msg != null && !msg.isEmpty() ? msg : err.getClass().getSimpleName());
        }
    }

    private static void deleteRecursive(java.io.File f) {
        if (f == null || !f.exists()) return;
        if (f.isDirectory()) {
            java.io.File[] children = f.listFiles();
            if (children != null) {
                for (java.io.File c : children) {
                    deleteRecursive(c);
                }
            }
        }
        try { f.delete(); } catch (Throwable ignored) {}
    }

    private static void countFolderFiles(android.content.ContentResolver resolver,
            android.net.Uri treeUri, String parentDocId, int depth, int[] count) {
        if (sCancelFolderCopy || resolver == null || treeUri == null || parentDocId == null) return;
        if (depth > 20 || count[0] > 20000) return;
        android.net.Uri childrenUri;
        try {
            childrenUri = android.provider.DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId);
        } catch (Throwable e) {
            return;
        }
        String[] projection = new String[] {
            android.provider.DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            android.provider.DocumentsContract.Document.COLUMN_MIME_TYPE
        };
        java.util.ArrayList<String> subDirs = new java.util.ArrayList<>();
        try (android.database.Cursor c = resolver.query(childrenUri, projection, null, null, null)) {
            if (c != null) {
                while (!sCancelFolderCopy && c.moveToNext()) {
                    String childId = c.isNull(0) ? null : c.getString(0);
                    String mime = c.isNull(1) ? "" : c.getString(1);
                    if (childId == null) continue;
                    if (android.provider.DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                        subDirs.add(childId);
                    } else {
                        count[0]++;
                    }
                }
            }
        } catch (Throwable ignored) {}
        for (String subId : subDirs) {
            if (sCancelFolderCopy) return;
            countFolderFiles(resolver, treeUri, subId, depth + 1, count);
        }
    }

    private static void copyFolderChildren(android.content.ContentResolver resolver,
            android.net.Uri treeUri, String parentDocId, java.io.File destDir) {
        copyFolderChildren(resolver, treeUri, parentDocId, destDir, 0, new int[]{0});
    }

    private static void copyFolderChildren(android.content.ContentResolver resolver,
            android.net.Uri treeUri, String parentDocId, java.io.File destDir, int depth, int[] fileCount) {
        if (sCancelFolderCopy || resolver == null || treeUri == null || parentDocId == null || destDir == null) return;
        if (depth > 20 || fileCount[0] > 20000) return;
        if (!destDir.exists()) {
            destDir.mkdirs();
        }
        android.net.Uri childrenUri;
        try {
            childrenUri = android.provider.DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId);
        } catch (Throwable e) {
            android.util.Log.w("HorizonActivity", "Failed to build children URI for " + parentDocId, e);
            return;
        }
        String[] projection = new String[] {
            android.provider.DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            android.provider.DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            android.provider.DocumentsContract.Document.COLUMN_MIME_TYPE
        };
        java.util.ArrayList<String[]> entries = new java.util.ArrayList<>();
        try (android.database.Cursor c = resolver.query(childrenUri, projection, null, null, null)) {
            if (c != null) {
                while (!sCancelFolderCopy && c.moveToNext()) {
                    try {
                        String childDocId = c.isNull(0) ? null : c.getString(0);
                        String childName = c.isNull(1) ? null : c.getString(1);
                        String mimeType = c.isNull(2) ? null : c.getString(2);
                        if (childDocId != null && childName != null && !childName.isEmpty()) {
                            entries.add(new String[]{childDocId, childName, mimeType != null ? mimeType : ""});
                        }
                    } catch (Throwable rowErr) {
                        android.util.Log.w("HorizonActivity", "Skipped malformed cursor row", rowErr);
                    }
                }
            }
        } catch (Throwable queryErr) {
            android.util.Log.w("HorizonActivity", "Failed querying children for " + parentDocId, queryErr);
            return;
        }

        byte[] buffer = new byte[65536];
        for (String[] entry : entries) {
            if (sCancelFolderCopy) return;
            String childDocId = entry[0];
            String rawName = entry[1];
            String mimeType = entry[2];
            String childName = rawName.replaceAll("[/\\\\:*?\"<>|\\p{Cntrl}]", "_").trim();
            if (childName.isEmpty() || ".".equals(childName) || "..".equals(childName)) {
                continue;
            }
            boolean isDir = android.provider.DocumentsContract.Document.MIME_TYPE_DIR.equals(mimeType);
            if (isDir) {
                try {
                    java.io.File subDir = new java.io.File(destDir, childName);
                    if (!subDir.exists()) subDir.mkdirs();
                    copyFolderChildren(resolver, treeUri, childDocId, subDir, depth + 1, fileCount);
                } catch (Throwable dirErr) {
                    android.util.Log.w("HorizonActivity", "Failed copying subfolder " + childName, dirErr);
                }
            } else {
                if (++fileCount[0] > 20000) break;
                sCopyCurrentFile = childName;
                java.io.File targetFile = new java.io.File(destDir, childName);
                try {
                    android.net.Uri childUri = android.provider.DocumentsContract.buildDocumentUriUsingTree(treeUri, childDocId);
                    try (java.io.InputStream in = resolver.openInputStream(childUri)) {
                        if (in != null) {
                            try (java.io.FileOutputStream out = new java.io.FileOutputStream(targetFile)) {
                                int read;
                                while (!sCancelFolderCopy && (read = in.read(buffer)) != -1) {
                                    out.write(buffer, 0, read);
                                }
                                out.flush();
                            }
                        } else if ("session.lock".equalsIgnoreCase(childName) && !targetFile.exists()) {
                            new java.io.FileOutputStream(targetFile).close();
                        }
                    }
                } catch (Throwable fileErr) {
                    android.util.Log.w("HorizonActivity", "Skipped unreadable file " + childName, fileErr);
                }
                sCopyFilesDone = fileCount[0];
            }
        }
    }

    private static volatile HorizonActivity sActiveInstance;

    public static boolean reloadLocalAppearance(android.content.Context ctx) {
        HorizonActivity inst = sActiveInstance;
        if (inst == null || ctx == null) return false;
        try {
            return inst.nativeReloadLocalAppearance(ctx.getFilesDir().getAbsolutePath());
        } catch (Throwable t) {
            android.util.Log.w("HorizonActivity", "reloadLocalAppearance failed", t);
            return false;
        }
    }

    /** Live 3D Models Quality change (0=Auto, 1=Low, 2=Med, 3=High, 4=Off). */
    public static void setModelsQualityFromJava(int quality) {
        try { nativeSetModelsQuality(quality); } catch (Throwable ignored) {}
    }

    /** Syncs `GET /api/features/models/list` JSON map into the GLB runtime. */
    public static void setRemoteModelsFromJava(String json) {
        if (json == null || json.isEmpty()) return;
        try { nativeSetRemoteModels(json); } catch (Throwable ignored) {}
    }

    public static void setLocalModel3dFromJava(String modelId) {
        try { nativeSetLocalModel3d(modelId == null ? "" : modelId); } catch (Throwable ignored) {}
    }

    public static void setLocalUsernameFromJava(String username) {
        if (username == null || username.isEmpty()) return;
        try { nativeSetLocalUsername(username); } catch (Throwable ignored) {}
    }

    public static boolean registerRemoteSkin(String username, byte[] pngBytes, boolean slim) {
        HorizonActivity inst = sActiveInstance;
        if (inst == null || username == null || pngBytes == null || pngBytes.length == 0) return false;
        try {
            return inst.nativeRegisterRemoteSkin(username, pngBytes, slim);
        } catch (Throwable t) {
            return false;
        }
    }

    public static void installApk(android.content.Context context, String apkFilePath) {
        if (context == null || apkFilePath == null || apkFilePath.trim().isEmpty()) return;
        final java.io.File file = new java.io.File(apkFilePath);
        if (!file.exists() || !file.isFile() || file.length() <= 0L) return;

        final android.content.Context appCtx = context.getApplicationContext();

        final Runnable commitTask = new Runnable() {
            @Override
            public void run() {
                // Verify APK package name and signing cert off the UI main thread so a
                // 75 MB archive read never freezes the loading screen or triggers ANR.
                if (!verifyApkMatchesReleaseSigner(appCtx, apkFilePath)) {
                    showInstallerToast(appCtx, "Update blocked: APK signature verification failed.");
                    try { file.delete(); } catch (Throwable ignored) {}
                    return;
                }
                try {
                    if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O
                            && !appCtx.getPackageManager().canRequestPackageInstalls()) {
                        showInstallerToast(appCtx, "Allow 'Install unknown apps' to finish updating.");
                        android.content.Intent permIntent = new android.content.Intent(
                                android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                android.net.Uri.parse("package:" + appCtx.getPackageName()));
                        permIntent.addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK);
                        appCtx.startActivity(permIntent);
                        return;
                    }
                } catch (Throwable permErr) {
                    android.util.Log.w("HorizonActivity", "Unknown sources permission check failed", permErr);
                }

                android.content.pm.PackageInstaller.Session session = null;
                try {
                    android.content.pm.PackageInstaller installer =
                            appCtx.getPackageManager().getPackageInstaller();
                    android.content.pm.PackageInstaller.SessionParams params =
                            new android.content.pm.PackageInstaller.SessionParams(
                                    android.content.pm.PackageInstaller.SessionParams.MODE_FULL_INSTALL);
                    params.setSize(file.length());
                    params.setAppPackageName(appCtx.getPackageName());
                    int sessionId = installer.createSession(params);
                    session = installer.openSession(sessionId);

                    try (java.io.InputStream in = new java.io.FileInputStream(file);
                         java.io.OutputStream out = session.openWrite("freedom_update.apk", 0L, file.length())) {
                        byte[] buf = new byte[65536];
                        int n;
                        while ((n = in.read(buf)) > 0) {
                            out.write(buf, 0, n);
                        }
                        out.flush();
                        session.fsync(out);
                    }

                    android.content.Intent callbackIntent = new android.content.Intent(
                            appCtx, org.freedomsmp.client.FreedomApkInstallReceiver.class);
                    int piFlags = android.app.PendingIntent.FLAG_UPDATE_CURRENT;
                    if (android.os.Build.VERSION.SDK_INT >= 31) {
                        piFlags |= android.app.PendingIntent.FLAG_MUTABLE;
                    }
                    android.app.PendingIntent pendingIntent = android.app.PendingIntent.getBroadcast(
                            appCtx, sessionId, callbackIntent, piFlags);
                    session.commit(pendingIntent.getIntentSender());
                    session.close();
                    session = null;
                } catch (Throwable error) {
                    android.util.Log.e("HorizonActivity", "PackageInstaller session failed", error);
                    showInstallerToast(appCtx, "Update install failed: " + error.getMessage());
                    if (session != null) {
                        try { session.abandon(); } catch (Throwable ignored) {}
                        try { session.close(); } catch (Throwable ignored) {}
                    }
                }
            }
        };

        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            Thread t = new Thread(commitTask, "freedom-apk-installer");
            t.setDaemon(true);
            t.start();
        } else {
            commitTask.run();
        }
    }

    private static void showInstallerToast(final android.content.Context ctx, final String msg) {
        new android.os.Handler(android.os.Looper.getMainLooper()).post(new Runnable() {
            @Override public void run() {
                try {
                    android.widget.Toast.makeText(ctx, msg, android.widget.Toast.LENGTH_LONG).show();
                } catch (Throwable ignored) {}
            }
        });
    }

    private Thread perfTelemetryThread;
    private volatile boolean perfWorkerRunning = false;
    private static volatile String sLatestPerfJson = "";

    public static String getLatestPerfJson() {
        return sLatestPerfJson;
    }

    private void stopLivePerfTelemetryWorker() {
        perfWorkerRunning = false;
        Thread t = perfTelemetryThread;
        perfTelemetryThread = null;
        if (t != null) {
            t.interrupt();
        }
    }

    private void startLivePerfTelemetryWorker() {
        stopLivePerfTelemetryWorker();
        perfWorkerRunning = true;
        final android.content.Context appCtx = getApplicationContext();
        final java.lang.ref.WeakReference<HorizonActivity> selfRef =
                new java.lang.ref.WeakReference<>(this);
        Thread t = new Thread(new Runnable() {
            @Override public void run() {
                while (perfWorkerRunning) {
                    HorizonActivity act = selfRef.get();
                    if (act == null || act.isFinishing() || act.isDestroyed()) {
                        break;
                    }
                    try {
                        Thread.sleep(5000L);
                    } catch (InterruptedException ignored) {
                        break;
                    }
                    if (!perfWorkerRunning) break;
                    act = selfRef.get();
                    if (act == null || act.isFinishing() || act.isDestroyed()) {
                        break;
                    }
                    try {
                        String json = act.nativeTakePendingPerfUpload();
                        if (json != null && !json.trim().isEmpty()) {
                            sLatestPerfJson = json.trim();
                            org.json.JSONObject obj = new org.json.JSONObject(sLatestPerfJson);
                            if (!obj.has("specs") || obj.optJSONObject("specs") == null || obj.optJSONObject("specs").length() == 0) {
                                obj.put("specs", org.freedomsmp.client.FreedomGraphicsProbe.buildDeviceSpecsJson(appCtx));
                            }
                            org.freedomsmp.client.FreedomSecurityManager.apiPost(
                                    appCtx, "/api/security/perf-live", obj, 3000);
                        } else if (sLatestPerfJson.isEmpty()) {
                            org.json.JSONObject hb = new org.json.JSONObject();
                            String uname = appCtx.getSharedPreferences("freedom_account_prefs", android.content.Context.MODE_PRIVATE)
                                    .getString("offline_username", "Android");
                            org.json.JSONObject specs = org.freedomsmp.client.FreedomGraphicsProbe.buildDeviceSpecsJson(appCtx);
                            hb.put("username", (uname == null || uname.trim().isEmpty()) ? "Android" : uname.trim());
                            hb.put("platform", "android");
                            hb.put("state", "LAUNCHER");
                            hb.put("server", "Pre-Game Launcher");
                            hb.put("device_model", (android.os.Build.MANUFACTURER + " " + android.os.Build.MODEL).trim());
                            hb.put("app_version", BuildConfig.VERSION_NAME);
                            hb.put("gpu", specs.optString("gpu", ""));
                            hb.put("backend", specs.optString("backend", "auto"));
                            hb.put("fps", 0.0);
                            hb.put("ram_total_mb", org.freedomsmp.client.FreedomGraphicsProbe.getTotalRamMb(appCtx));
                            hb.put("active_shader", specs.optString("active_shader", ""));
                            hb.put("specs", specs);
                            org.freedomsmp.client.FreedomSecurityManager.apiPost(
                                    appCtx, "/api/security/perf-live", hb, 3000);
                        }
                    } catch (Throwable ignored) {}
                }
                perfWorkerRunning = false;
            }
        }, "freedom-perf-live");
        t.setDaemon(true);
        perfTelemetryThread = t;
        t.start();
    }

    private static boolean verifyApkMatchesReleaseSigner(android.content.Context ctx, String apkPath) {
        try {
            android.content.pm.PackageManager pm = ctx.getPackageManager();
            int flags = android.os.Build.VERSION.SDK_INT >= 28
                    ? android.content.pm.PackageManager.GET_SIGNING_CERTIFICATES
                    : android.content.pm.PackageManager.GET_SIGNATURES;
            android.content.pm.PackageInfo info = pm.getPackageArchiveInfo(apkPath, flags);
            if (info == null || !ctx.getPackageName().equals(info.packageName)) {
                android.util.Log.e("HorizonActivity", "APK package mismatch or unreadable archive");
                return false;
            }
            android.content.pm.Signature[] sigs = null;
            if (android.os.Build.VERSION.SDK_INT >= 28 && info.signingInfo != null) {
                sigs = info.signingInfo.hasMultipleSigners()
                        ? info.signingInfo.getApkContentsSigners()
                        : info.signingInfo.getSigningCertificateHistory();
            } else {
                sigs = info.signatures;
            }
            if (sigs == null || sigs.length == 0) {
                return false;
            }
            byte[] digest = java.security.MessageDigest.getInstance("SHA-256")
                    .digest(sigs[0].toByteArray());
            StringBuilder hex = new StringBuilder(digest.length * 2);
            for (byte b : digest) {
                hex.append(String.format("%02x", b & 0xff));
            }
            return RELEASE_SIGNER.equals(hex.toString());
        } catch (Throwable t) {
            android.util.Log.e("HorizonActivity", "APK signature check failed", t);
            return false;
        }
    }
}
