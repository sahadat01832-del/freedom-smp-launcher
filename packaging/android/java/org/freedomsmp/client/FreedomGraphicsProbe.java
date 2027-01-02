package org.freedomsmp.client;

import android.app.ActivityManager;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.FeatureInfo;
import android.content.pm.PackageManager;
import android.opengl.EGL14;
import android.opengl.EGLConfig;
import android.opengl.EGLContext;
import android.opengl.EGLDisplay;
import android.opengl.EGLSurface;
import android.opengl.GLES20;
import android.os.Build;
import android.view.Display;
import android.view.WindowManager;
import java.util.Locale;

/**
 * Universal Android Auto-GPU Probe + 60-Frame Boot-Guard Sentinel.
 * Inspects GL_RENDERER, GL_VENDOR, FEATURE_VULKAN_HARDWARE_VERSION, total RAM,
 * Android SDK level, and display max refresh rate (60 / 90 / 120 Hz) to select
 * Vulkan Fast (1.1+), OpenGL ES 3.2 Safe, or OpenGL ES 3.0 Ultra-Low before native init.
 * <p>
 * Boot-guard contract: {@link #markBootPending} stores the launched tier before
 * HorizonActivity starts; {@link #markBootSucceeded} is the single healthy mark and
 * must be called only once the session has proven healthy (60 rendered frames).
 * Until then a crash leaves the pending tier (and the unclean-session flag) in place,
 * so the next {@link #resolve} blacklists the failed tier. A Vulkan (Tier 1/2) boot
 * crash blacklists BOTH Vulkan tiers and sticks Safe Ultra-Low on (Tier 3/GLES).
 */
public final class FreedomGraphicsProbe {
    private static final String PREFS = "freedom_boot_guard";
    private static final String KEY_BOOT_PENDING = "boot_pending_tier";
    private static final String KEY_BLACKLIST_MASK = "tier_blacklist_mask";
    private static final String KEY_LAST_GPU = "last_gpu";
    private static final String KEY_MODELS_QUALITY = "models_quality_3d";
    private static final String KEY_LAST_VENDOR = "last_vendor";
    private static final String KEY_LAST_GL_VERSION = "last_gl_version";
    private static final String KEY_LAST_RAM_MB = "last_ram_mb";
    private static final String KEY_LAST_VULKAN_VER = "last_vulkan_ver";
    private static final String KEY_LAST_REFRESH_HZ = "last_refresh_hz";
    private static final String KEY_ACTIVE_PRESET = "active_graphics_preset";
    private static final String KEY_SHADER_PENDING = "shader_pending";
    private static final String KEY_ACTIVE_SHADER = "active_shader_file";
    private static final String KEY_SHADER_BLACKLIST = "shader_blacklist_csv";
    private static final String KEY_LAST_SESSION_CLEAN_EXIT = "last_session_clean_exit";
    private static final String KEY_STARTUP_CRASH_COUNT = "startup_crash_count";
    private static final String KEY_VULKAN_CRASH_COUNT = "vulkan_startup_crash_count";
    private static final String KEY_VULKAN_LOST_FALLBACK_AUTO = "vulkan_lost_fallback_auto";
    private static final String KEY_VULKAN_LOST_REASON = "vulkan_lost_reason";
    private static final String KEY_BLACKLIST_APP_VERSION = "blacklist_app_version";
    private static final String KEY_LAST_SEEN_VERSION = "last_seen_version_code";
    private static final String KEY_SAFE_ULTRA_LOW_MODE = "safe_ultra_low_mode";
    private static final String KEY_JUST_ENTERED_SAFE_MODE = "just_entered_safe_mode";
    private static final String KEY_BACKEND_OVERRIDE = "graphics_backend_override";
    private static final String KEY_DISPLAY_HZ = "display_hz_pref";
    private static final String KEY_RENDER_SCALE = "render_scale_pct";
    private static final String KEY_RENDER_DISTANCE = "render_distance_chunks";
    private static final String KEY_PRESET_MODEL = "preset_model_version";

    /** Refresh-rate selector value meaning Auto/Uncapped (highest supported panel mode). */
    public static final int DISPLAY_HZ_AUTO = 0;
    private static final int[] DISPLAY_HZ_OPTIONS = {0, 40, 60, 70, 90, 120};
    private static final int PRESET_MODEL = 5;

    public static final int VULKAN_1_1 = 0x401000;

    public static final int TIER_1_VULKAN_FAST = 1;
    public static final int TIER_2_VULKAN_COMPAT = 2;
    public static final int TIER_3_GLES_STANDARD = 3;
    public static final int TIER_4_GLES_POTATO = 4;
    public static final int TIER_5_UNSUPPORTED = 5;

    // Quality preset ladder (must match crates/horizon-client/src/freedom_bridge.rs).
    public static final int PRESET_VERY_LOW = 0;
    public static final int PRESET_LOW = 1;
    public static final int PRESET_MEDIUM = 2;
    public static final int PRESET_STANDARD = 3;
    public static final int PRESET_HIGH = 4;
    public static final int PRESET_VERY_HIGH = 5;
    public static final int PRESET_ULTRA = 6;
    public static final int PRESET_MAX = 7;
    public static final int PRESET_VANILLA = 8;

    public static final class ProbeResult {
        public final int tier;
        public final int defaultPreset;
        public final String gpuRenderer;
        public final String gpuVendor;
        public final long totalRamMb;
        public final String primaryAbi;
        public final boolean justDowngraded;
        public final int failedTier;
        public final int vulkanHardwareVersion;
        public final int maxRefreshHz;

        public ProbeResult(int tier, int defaultPreset, String gpuRenderer, String gpuVendor,
                           long totalRamMb, String primaryAbi, boolean justDowngraded, int failedTier,
                           int vulkanHardwareVersion, int maxRefreshHz) {
            this.tier = tier;
            this.defaultPreset = defaultPreset;
            this.gpuRenderer = gpuRenderer;
            this.gpuVendor = gpuVendor;
            this.totalRamMb = totalRamMb;
            this.primaryAbi = primaryAbi;
            this.justDowngraded = justDowngraded;
            this.failedTier = failedTier;
            this.vulkanHardwareVersion = vulkanHardwareVersion;
            this.maxRefreshHz = maxRefreshHz;
        }
    }

    private static SharedPreferences prefs(Context ctx) {
        return ctx.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    /** 3D Models Quality: 0=Auto, 1=Low, 2=Med, 3=High, 4=Off (default: 4=Off -> clean 2D skins). */
    public static int getModelsQualityPref(Context ctx) {
        try {
            int v = prefs(ctx).getInt(KEY_MODELS_QUALITY, 4);
            return (v < 0 || v > 4) ? 4 : v;
        } catch (Throwable ignored) {
            return 4;
        }
    }

    public static void saveModelsQualityPref(Context ctx, int quality) {
        int q = quality < 0 ? 0 : Math.min(quality, 4);
        try {
            prefs(ctx).edit().putInt(KEY_MODELS_QUALITY, q).apply();
        } catch (Throwable ignored) {}
    }

    public static ProbeResult resolve(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        // An app update starts the boot guard fresh once: a stale crash guard
        // from an older build must not pin the new build to Safe Ultra-Low.
        try {
            android.content.pm.PackageInfo pi = ctx.getApplicationContext().getPackageManager()
                    .getPackageInfo(ctx.getPackageName(), 0);
            @SuppressWarnings("deprecation")
            long version = Build.VERSION.SDK_INT >= 28 ? pi.getLongVersionCode() : (long) pi.versionCode;
            int lastVersion = sp.getInt(KEY_LAST_SEEN_VERSION, 0);
            int blVersion = sp.getInt(KEY_BLACKLIST_APP_VERSION, 0);
            if (lastVersion != (int) version || blVersion != (int) version) {
                // Any app update clears stale Vulkan blacklists & Safe Ultra-Low so
                // updated builds get a fresh Vulkan test. Only clear a GLES override
                // that was installed automatically after a Vulkan device-lost crash.
                SharedPreferences.Editor upEd = sp.edit()
                        .remove(KEY_BOOT_PENDING)
                        .remove(KEY_BLACKLIST_MASK)
                        .remove(KEY_VULKAN_LOST_REASON)
                        .putBoolean(KEY_SAFE_ULTRA_LOW_MODE, false)
                        .putBoolean(KEY_JUST_ENTERED_SAFE_MODE, false)
                        .putInt(KEY_STARTUP_CRASH_COUNT, 0)
                        .putInt(KEY_VULKAN_CRASH_COUNT, 0)
                        .putBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true)
                        .putInt(KEY_LAST_SEEN_VERSION, (int) version)
                        .putInt(KEY_BLACKLIST_APP_VERSION, (int) version);
                if (sp.getBoolean(KEY_VULKAN_LOST_FALLBACK_AUTO, false)) {
                    upEd.putString(KEY_BACKEND_OVERRIDE, "auto")
                            .putBoolean(KEY_VULKAN_LOST_FALLBACK_AUTO, false);
                }
                upEd.apply();
            }
        } catch (Throwable ignored) {}
        int pending = sp.getInt(KEY_BOOT_PENDING, 0);
        int blacklist = sp.getInt(KEY_BLACKLIST_MASK, 0);
        boolean justDowngraded = false;
        int failedTier = 0;

        // Inspect historical process exit reasons (Android 11+ / API 30+) so
        // swiping the app out of Recents (`REASON_USER_REQUESTED` / remove task)
        // or normal exit NEVER blacklists Vulkan or triggers Safe Ultra-Low Mode.
        boolean lastExitWasUserOrNormal = wasLastExitBenign(ctx);
        if (lastExitWasUserOrNormal && (pending != 0 || !sp.getBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true))) {
            android.util.Log.i("FreedomGraphicsProbe",
                    "Ignoring pending boot guard / unclean exit marker after benign exit (e.g. Recents swipe).");
            sp.edit()
                    .putInt(KEY_BOOT_PENDING, 0)
                    .putBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true)
                    .apply();
            pending = 0;
        }

        // Progressive Crash-Fallback State Machine:
        // Require 2 consecutive non-benign Vulkan startup crashes before auto-blacklisting
        // Vulkan (Tier 1/2), so a single random OS kill never traps flagships on slow GLES.
        if (pending >= TIER_1_VULKAN_FAST && pending <= TIER_4_GLES_POTATO) {
            if (pending == TIER_1_VULKAN_FAST || pending == TIER_2_VULKAN_COMPAT) {
                int vkCrashes = sp.getInt(KEY_VULKAN_CRASH_COUNT, 0) + 1;
                SharedPreferences.Editor ed = sp.edit()
                        .putInt(KEY_BOOT_PENDING, 0)
                        .putInt(KEY_VULKAN_CRASH_COUNT, vkCrashes);
                if (vkCrashes >= 2) {
                    blacklist |= (1 << TIER_1_VULKAN_FAST) | (1 << TIER_2_VULKAN_COMPAT);
                    ed.putInt(KEY_BLACKLIST_MASK, blacklist)
                            .putBoolean(KEY_SAFE_ULTRA_LOW_MODE, true)
                            .putBoolean(KEY_JUST_ENTERED_SAFE_MODE, true);
                    justDowngraded = true;
                    failedTier = pending;
                }
                ed.apply();
            } else {
                blacklist |= (1 << pending);
                sp.edit()
                        .putInt(KEY_BLACKLIST_MASK, blacklist)
                        .putInt(KEY_BOOT_PENDING, 0)
                        .apply();
                justDowngraded = true;
                failedTier = pending;
            }
        }

        // 30-Second Crash-Safe Boot Sentinel: require 2 consecutive unclean startup exits
        // before dropping into Safe Ultra-Low Mode.
        boolean lastClean = sp.getBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true);
        if (!lastClean) {
            int crashes = sp.getInt(KEY_STARTUP_CRASH_COUNT, 0) + 1;
            SharedPreferences.Editor ed = sp.edit()
                    .putInt(KEY_STARTUP_CRASH_COUNT, crashes)
                    .putBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true);
            if (crashes >= 2) {
                ed.putBoolean(KEY_SAFE_ULTRA_LOW_MODE, true)
                        .putBoolean(KEY_JUST_ENTERED_SAFE_MODE, true);
                justDowngraded = true;
            }
            ed.apply();
        }

        String[] gpuInfo = probeGpuEgl();
        String renderer = gpuInfo[0];
        String vendor = gpuInfo[1];
        String glVersion = gpuInfo.length > 2 ? gpuInfo[2] : "";
        long ramMb = getTotalRamMb(ctx);
        int vulkanVer = getVulkanHardwareVersion(ctx);
        int maxHz = getMaxRefreshHz(ctx);
        String abi = (Build.SUPPORTED_ABIS != null && Build.SUPPORTED_ABIS.length > 0)
                ? Build.SUPPORTED_ABIS[0] : "unknown";

        sp.edit()
                .putString(KEY_LAST_GPU, renderer)
                .putString(KEY_LAST_VENDOR, vendor)
                .putString(KEY_LAST_GL_VERSION, glVersion)
                .putLong(KEY_LAST_RAM_MB, ramMb)
                .putInt(KEY_LAST_VULKAN_VER, vulkanVer)
                .putInt(KEY_LAST_REFRESH_HZ, maxHz)
                .apply();

        int idealTier = computeIdealTier(renderer, vendor, vulkanVer, ramMb, Build.VERSION.SDK_INT, abi);
        int chosenTier = idealTier;
        while (chosenTier <= TIER_4_GLES_POTATO && ((blacklist & (1 << chosenTier)) != 0)) {
            chosenTier++;
        }
        if (chosenTier > TIER_4_GLES_POTATO) {
            chosenTier = TIER_5_UNSUPPORTED;
        }

        boolean safeMode = sp.getBoolean(KEY_SAFE_ULTRA_LOW_MODE, false);
        boolean budgetDev = isBudgetDeviceInternal(ctx, renderer, vendor, ramMb);
        if (safeMode && chosenTier < TIER_3_GLES_STANDARD) {
            chosenTier = TIER_3_GLES_STANDARD;
        }
        String backendOverride = getBackendOverride(ctx);
        if ("gles".equals(backendOverride)) {
            if (chosenTier < TIER_3_GLES_STANDARD) chosenTier = TIER_3_GLES_STANDARD;
        } else if ("vulkan".equals(backendOverride)) {
            if (chosenTier > TIER_2_VULKAN_COMPAT) chosenTier = TIER_2_VULKAN_COMPAT;
        }

        // Default tier per device, used only until the player picks a preset:
        // safe mode -> Very Low, <=4.2GB RAM or PowerVR -> Very Low / Low,
        // potato GPU -> Low, budget phone -> Medium, 6-8GB+ phones -> Standard (8 chunks, 100% scale).
        boolean lowRam4Gb = (ramMb > 0L && ramMb <= 4200L);
        boolean powerVr = isPowerVrGpu(renderer, vendor);
        boolean lowTierGpu = isLowTierGpu(renderer, vendor);
        boolean constrainedMaliG57 = isConstrainedMaliG57Device(ctx, renderer, glVersion, ramMb);
        String gpuLower = renderer != null ? renderer.toLowerCase(Locale.ROOT) : "";
        boolean maliBudget = gpuLower.contains("mali-g52") || gpuLower.contains("mali-g57");
        // Entry GPUs (Adreno 610/619, Mali-G31/T, Unisoc, Xclipse 5) ran at 9-16 FPS on
        // Normal (100% scale + entity shadows + fancy clouds), even with 8 GB RAM.
        // Start them on Low (6 chunks, 75%, fast leaves, no entity shadows) instead.
        boolean entryGpu = lowTierGpu && !maliBudget && !powerVr;
        int defaultPreset;
        if (safeMode || constrainedMaliG57 || (lowRam4Gb && powerVr) || (ramMb > 0L && ramMb <= 3800L)) {
            defaultPreset = PRESET_VERY_LOW;
        } else if (lowRam4Gb || powerVr || entryGpu || chosenTier >= TIER_4_GLES_POTATO) {
            defaultPreset = PRESET_LOW;
        } else if (lowTierGpu || (budgetDev && ramMb > 0L && ramMb <= 6500L)) {
            defaultPreset = PRESET_MEDIUM;
        } else {
            defaultPreset = PRESET_STANDARD;
        }
        // Version 1 stored old preset ids; versions < 5 also seeded blurry
        // 65%/70%/75% render scales by default. Migrate once to sharp 100%
        // (85% only in Safe Ultra-Low mode) while keeping later manual picks.
        int savedPreset = -1;
        if (sp.getInt(KEY_PRESET_MODEL, 1) >= PRESET_MODEL) {
            int stored = sp.getInt(KEY_ACTIVE_PRESET, -1);
            if (stored >= PRESET_VERY_LOW && stored <= PRESET_VANILLA) {
                savedPreset = stored;
            }
        } else {
            SharedPreferences.Editor migEd = sp.edit()
                    .putInt(KEY_PRESET_MODEL, PRESET_MODEL)
                    .remove(KEY_ACTIVE_PRESET);
            if (sp.contains(KEY_RENDER_SCALE) && sp.getInt(KEY_RENDER_SCALE, 100) <= 75) {
                migEd.putInt(KEY_RENDER_SCALE, safeMode ? 85 : 100);
            }
            migEd.apply();
        }
        int finalPreset = (savedPreset >= 0) ? savedPreset : defaultPreset;
        if (safeMode) {
            finalPreset = PRESET_VERY_LOW;
        }

        return new ProbeResult(
                chosenTier, finalPreset, renderer, vendor, ramMb, abi,
                justDowngraded, failedTier, vulkanVer, maxHz
        );
    }

    private static int computeIdealTier(
            String renderer, String vendor, int vulkanVersion, long ramMb, int sdkInt, String abi) {
        String r = renderer.toLowerCase(Locale.ROOT);
        String v = vendor.toLowerCase(Locale.ROOT);
        boolean is32Bit = abi.startsWith("armeabi");

        // OpenGL ES 3.0 Ultra-Low: <= 3.5 GB RAM or legacy GPUs (75% scale, 4 chunks, Vanilla OFF)
        if ((ramMb > 0 && ramMb <= 3500)
                || r.contains("mali-400")
                || r.contains("adreno (tm) 3") || r.contains("adreno 3")
                || r.contains("adreno (tm) 4") || r.contains("adreno 4")) {
            return TIER_4_GLES_POTATO;
        }

        // OpenGL ES 3.2 Safe: only genuinely legacy/Vulkan-1.0 GPUs — PowerVR,
        // Imagination, Mali-T, Mali-G31, Vulkan 1.0-only phones (< 0x401000),
        // 32-bit, or Adreno 5xx/610 on Android <= 11.
        // Fix C (v3.0.11): Unisoc is NOT forced to GLES here. Unisoc T606/T612/
        // T615/T616 with Mali-G57 + Vulkan 1.1+ falls through to Tier 2
        // (Vulkan Compatibility) below, where it runs far faster than on GLES
        // (TECNO KL4 measured 3.7 FPS on forced GLES). A Unisoc phone with a
        // legacy GPU (Mali-G31/Mali-T) or Vulkan < 1.1 still lands in Tier 3.
        boolean adrenoOld = (r.contains("adreno") && (r.contains("50") || r.contains("51")
                || r.contains("53") || r.contains("54") || r.contains("610")));
        if (is32Bit
                || vulkanVersion < VULKAN_1_1
                || r.contains("powervr") || v.contains("imagination")
                || r.contains("mali-t") || r.contains("mali-g31") || r.contains("mali-g51")
                || (adrenoOld && sdkInt <= 30)) {
            return TIER_3_GLES_STANDARD;
        }

        // Budget GPUs (Mali-G52/G57, Adreno 610/612/616/618/619, Xclipse 5xx, <= 6 GB RAM)
        // NEVER get placed in Tier 1 (Vulkan Fast); route to Tier 2 (Vulkan Compat) with
        // Vanilla OFF, 4 chunks, 70% scale, and 60 Hz cap.
        if (isLowTierGpu(renderer, vendor) || (ramMb > 0 && ramMb <= 6500L)) {
            return vulkanVersion >= VULKAN_1_1 ? TIER_2_VULKAN_COMPAT : TIER_3_GLES_STANDARD;
        }

        // High-end Vulkan Fast (Vulkan 1.1+): Adreno 620+/7xx/8xx, Mali-G610/G615/G7x/G8x,
        // Immortalis, Xclipse 9xx. (Mali-G68 / Exynos 1330 routed to Tier 2 Compat below
        // because SM-A176B measured 4.4 FPS on Tier 1 multi-draw.)
        boolean highMali = (r.contains("mali-g610") || r.contains("mali-g615")
                || r.contains("mali-g710") || r.contains("mali-g715") || r.contains("mali-g720")
                || r.contains("mali-g7") || r.contains("mali-g8") || r.contains("immortalis"))
                && sdkInt >= 30;
        boolean highAdreno = r.contains("adreno") && !adrenoOld
                && (r.contains("62") || r.contains("63") || r.contains("64") || r.contains("65")
                || r.contains("66") || r.contains("67") || r.contains("68") || r.contains("69")
                || r.contains("7") || r.contains("8") || !isLowTierGpu(renderer, vendor));
        boolean highXclipse = r.contains("xclipse") && !r.contains("xclipse 5");
        if (highMali || highAdreno || highXclipse) {
            return TIER_1_VULKAN_FAST;
        }
        return TIER_3_GLES_STANDARD;
    }

    public static int getVulkanHardwareVersion(Context ctx) {
        try {
            PackageManager pm = ctx.getApplicationContext().getPackageManager();
            if (pm != null) {
                FeatureInfo[] features = pm.getSystemAvailableFeatures();
                if (features != null) {
                    for (FeatureInfo fi : features) {
                        if (fi != null && PackageManager.FEATURE_VULKAN_HARDWARE_VERSION.equals(fi.name)) {
                            return fi.version;
                        }
                    }
                }
            }
        } catch (Throwable ignored) {}
        return 0;
    }

    public static String formatVulkanVersion(int ver) {
        if (ver <= 0) return "None";
        int major = (ver >> 22) & 0x3FF;
        int minor = (ver >> 12) & 0x3FF;
        int patch = ver & 0xFFF;
        return major + "." + minor + "." + patch + " (0x" + Integer.toHexString(ver) + ")";
    }

    @SuppressWarnings("deprecation")
    public static int getMaxRefreshHz(Context ctx) {
        int best = 60;
        try {
            WindowManager wm = (WindowManager) ctx.getSystemService(Context.WINDOW_SERVICE);
            if (wm != null) {
                Display d = wm.getDefaultDisplay();
                if (d != null) {
                    best = Math.max(best, Math.round(d.getRefreshRate()));
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                        Display.Mode[] modes = d.getSupportedModes();
                        if (modes != null) {
                            for (Display.Mode m : modes) {
                                best = Math.max(best, Math.round(m.getRefreshRate()));
                            }
                        }
                    }
                }
            }
        } catch (Throwable ignored) {}
        return best;
    }

    public static void markBootPending(Context ctx, int tier) {
        prefs(ctx).edit().putInt(KEY_BOOT_PENDING, tier).apply();
    }

    public static void markBootSucceeded(Context ctx) {
        prefs(ctx).edit()
                .putInt(KEY_BOOT_PENDING, 0)
                .putInt(KEY_VULKAN_CRASH_COUNT, 0)
                .apply();
    }

    /**
     * Immediately records a fatal Vulkan device-lost / Device::poll panic so the
     * very next launch boots safely into Tier 3 (OpenGL ES) instead of crash-looping.
     * Uses synchronous commit() so the fallback survives an immediate restart/kill.
     */
    public static void recordVulkanDeviceLostCrash(Context ctx, String reason) {
        if (ctx == null) return;
        SharedPreferences sp = prefs(ctx);
        int vkCrashes = Math.max(2, sp.getInt(KEY_VULKAN_CRASH_COUNT, 0) + 1);
        int blacklist = sp.getInt(KEY_BLACKLIST_MASK, 0)
                | (1 << TIER_1_VULKAN_FAST)
                | (1 << TIER_2_VULKAN_COMPAT);
        String cleanReason = reason != null ? reason.trim() : "Parent device is lost";
        if (cleanReason.length() > 200) {
            cleanReason = cleanReason.substring(0, 200);
        }
        String currentOverride = getBackendOverride(ctx);
        SharedPreferences.Editor ed = sp.edit()
                .putInt(KEY_BOOT_PENDING, 0)
                .putInt(KEY_VULKAN_CRASH_COUNT, vkCrashes)
                .putInt(KEY_BLACKLIST_MASK, blacklist)
                .putBoolean(KEY_SAFE_ULTRA_LOW_MODE, true)
                .putBoolean(KEY_JUST_ENTERED_SAFE_MODE, true)
                .putString(KEY_VULKAN_LOST_REASON, cleanReason);
        if (!"gles".equals(currentOverride)) {
            ed.putString(KEY_BACKEND_OVERRIDE, "gles")
                    .putBoolean(KEY_VULKAN_LOST_FALLBACK_AUTO, true);
        }
        ed.commit();
        android.util.Log.w("FreedomGraphicsProbe",
                "Recorded Vulkan device-lost panic; forcing Tier 3 GLES fallback on next launch: " + cleanReason);
    }

    public static void savePreset(Context ctx, int preset) {
        if (preset < PRESET_VERY_LOW || preset > PRESET_VANILLA) return;
        prefs(ctx).edit()
                .putInt(KEY_PRESET_MODEL, PRESET_MODEL)
                .putInt(KEY_ACTIVE_PRESET, preset)
                .apply();
    }

    public static int getSavedPreset(Context ctx, int fallback) {
        return prefs(ctx).getInt(KEY_ACTIVE_PRESET, fallback);
    }

    public static void markShaderPending(Context ctx, String shaderFile) {
        String norm = shaderFile == null ? "" : shaderFile.trim();
        String lower = norm.toLowerCase(Locale.ROOT);
        if (lower.isEmpty() || "off".equals(lower) || "vanilla".equals(lower) || "none".equals(lower)) {
            prefs(ctx).edit().remove(KEY_SHADER_PENDING).putString(KEY_ACTIVE_SHADER, "").apply();
        } else {
            prefs(ctx).edit()
                    .putString(KEY_SHADER_PENDING, norm)
                    .putString(KEY_ACTIVE_SHADER, norm)
                    .apply();
        }
    }

    /** Clears only the pending (unproven) marker; the saved active shader is untouched. */
    public static void clearShaderPending(Context ctx) {
        prefs(ctx).edit().remove(KEY_SHADER_PENDING).apply();
    }

    public static String getShaderPending(Context ctx) {
        String v = prefs(ctx).getString(KEY_SHADER_PENDING, "");
        return v != null ? v : "";
    }

    public static String getActiveShader(Context ctx) {
        String v = prefs(ctx).getString(KEY_ACTIVE_SHADER, "");
        return v != null ? v : "";
    }

    public static void saveActiveShader(Context ctx, String shaderFile) {
        String norm = shaderFile == null ? "" : shaderFile.trim();
        String lower = norm.toLowerCase(Locale.ROOT);
        if (lower.isEmpty() || "off".equals(lower) || "vanilla".equals(lower) || "none".equals(lower)) {
            norm = "";
        }
        prefs(ctx).edit().putString(KEY_ACTIVE_SHADER, norm).apply();
    }

    // ---- Display refresh rate (Hz) preference ----
    // Stored values: 0 = Auto/Uncapped, or one of 40/60/70/90/120. The default
    // before any explicit choice is 60 Hz on budget / safe-mode devices (the
    // safe default that avoids panel-mode thrash on weak phones) and Auto on
    // every other device.

    public static int sanitizeDisplayHz(int hz) {
        for (int opt : DISPLAY_HZ_OPTIONS) {
            if (hz == opt) return hz;
        }
        int best = 60;
        int bestDiff = Integer.MAX_VALUE;
        for (int i = 1; i < DISPLAY_HZ_OPTIONS.length; i++) {
            int diff = Math.abs(DISPLAY_HZ_OPTIONS[i] - hz);
            if (diff < bestDiff) {
                bestDiff = diff;
                best = DISPLAY_HZ_OPTIONS[i];
            }
        }
        return best;
    }

    public static int getDefaultDisplayHz(Context ctx) {
        if (isBudgetDevice(ctx) || isSafeUltraLowMode(ctx)) {
            return 60;
        }
        return DISPLAY_HZ_AUTO;
    }

    public static int getDisplayHzPref(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        if (!sp.contains(KEY_DISPLAY_HZ)) {
            return getDefaultDisplayHz(ctx);
        }
        return sanitizeDisplayHz(sp.getInt(KEY_DISPLAY_HZ, getDefaultDisplayHz(ctx)));
    }

    /** Saves and returns the sanitized value (0 = Auto/Uncapped). */
    public static int saveDisplayHzPref(Context ctx, int hz) {
        int clean = sanitizeDisplayHz(hz);
        prefs(ctx).edit().putInt(KEY_DISPLAY_HZ, clean).apply();
        return clean;
    }

    /** True when the panel reports a mode at this rate (Auto is always available). */
    public static boolean isDisplayHzSupported(Context ctx, int hz) {
        if (hz <= 0) return true;
        try {
            WindowManager wm = (WindowManager) ctx.getSystemService(Context.WINDOW_SERVICE);
            if (wm == null) return hz <= getMaxRefreshHz(ctx);
            Display d = wm.getDefaultDisplay();
            if (d == null) return hz <= getMaxRefreshHz(ctx);
            Display.Mode[] modes = d.getSupportedModes();
            if (modes == null || modes.length == 0) return hz <= getMaxRefreshHz(ctx);
            for (Display.Mode m : modes) {
                if (Math.abs(m.getRefreshRate() - hz) < 1.5f) return true;
            }
        } catch (Throwable ignored) {}
        return false;
    }

    // ---- Resolution scale preference (50%..100% in 5% steps) ----
    // Default is sharp 100% native resolution on normal and budget phones;
    // only Safe Ultra-Low mode drops to 85% (never 70% by default). Applied
    // offscreen by the native renderer only; the surface size is never changed.

    private static int sanitizeRenderScale(int pct) {
        int clamped = Math.max(50, Math.min(100, pct));
        return (int) (Math.round(clamped / 5.0) * 5);
    }

    public static int getDefaultRenderScale(Context ctx) {
        return isSafeUltraLowMode(ctx) ? 85 : 100;
    }

    public static int getRenderScalePref(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        if (!sp.contains(KEY_RENDER_SCALE)) {
            return getDefaultRenderScale(ctx);
        }
        return sanitizeRenderScale(sp.getInt(KEY_RENDER_SCALE, getDefaultRenderScale(ctx)));
    }

    /** Saves and returns the sanitized value (50..100, multiple of 5). */
    public static int saveRenderScalePref(Context ctx, int pct) {
        int clean = sanitizeRenderScale(pct);
        prefs(ctx).edit().putInt(KEY_RENDER_SCALE, clean).apply();
        return clean;
    }

    // ---- Render distance preference (2..16 chunks) ----
    // An explicit slider choice is never clamped by the budget migration: it
    // is exported as FREEDOM_RENDER_DISTANCE at startup. With no explicit
    // choice, safe mode uses 4, a saved preset's own distance is followed,
    // and the fallback is 5 on budget devices / 8 elsewhere.

    private static int sanitizeRenderDistance(int chunks) {
        return Math.max(2, Math.min(16, chunks));
    }

    public static int getDefaultRenderDistance(Context ctx) {
        if (isSafeUltraLowMode(ctx)) return 3;
        if (isConstrainedMaliG57Device(ctx)) return 4;
        if (isLowRamOrPowerVr(ctx)) return 3;
        if (isBudgetDevice(ctx)) return 4;
        return 8;
    }

    public static int getRenderDistancePref(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        int rd;
        if (sp.contains(KEY_RENDER_DISTANCE)) {
            rd = sanitizeRenderDistance(
                    sp.getInt(KEY_RENDER_DISTANCE, getDefaultRenderDistance(ctx)));
        } else if (isSafeUltraLowMode(ctx)) {
            rd = 4;
        } else if (sp.contains(KEY_ACTIVE_PRESET)) {
            int presetRd = presetRenderDistance(sp.getInt(KEY_ACTIVE_PRESET, -1));
            rd = presetRd > 0 ? sanitizeRenderDistance(presetRd) : getDefaultRenderDistance(ctx);
        } else {
            rd = getDefaultRenderDistance(ctx);
        }
        if (isConstrainedMaliG57Device(ctx) && rd > 4) {
            return 4;
        }
        return rd;
    }

    public static int getDefaultSimulationDistance(Context ctx) {
        if (isSafeUltraLowMode(ctx) || isConstrainedMaliG57Device(ctx) || isLowRamOrPowerVr(ctx)) {
            return 3;
        }
        if (isBudgetDevice(ctx)) {
            return 4;
        }
        return 6;
    }

    public static int getSimulationDistancePref(Context ctx) {
        int sd = getDefaultSimulationDistance(ctx);
        if (isSafeUltraLowMode(ctx) || isConstrainedMaliG57Device(ctx)) {
            return Math.min(sd, 3);
        }
        return sd;
    }

    /** True when extra offscreen render targets/FBOs should be disabled to avoid driver loss and OOM. */
    public static boolean requiresZeroExtraFbos(Context ctx) {
        return isSafeUltraLowMode(ctx) || isConstrainedMaliG57Device(ctx) || isLowRamOrPowerVr(ctx);
    }

    /** Saves and returns the sanitized value (2..16). */
    public static int saveRenderDistancePref(Context ctx, int chunks) {
        int clean = sanitizeRenderDistance(chunks);
        prefs(ctx).edit().putInt(KEY_RENDER_DISTANCE, clean).apply();
        return clean;
    }

    // ---- Quality-preset field tables (must match freedom_bridge.rs) ----
    // Used to keep the scale / render-distance slider prefs in sync when a
    // preset is applied live, so a restart never re-applies a stale slider
    // value over the preset the player picked.

    public static int presetRenderDistance(int preset) {
        switch (preset) {
            case PRESET_VERY_LOW: return 4;
            case PRESET_LOW: return 6;
            case PRESET_MEDIUM: return 8;
            case PRESET_STANDARD: return 8;
            case PRESET_HIGH: return 12;
            case PRESET_VERY_HIGH: return 10;
            case PRESET_ULTRA: return 12;
            case PRESET_MAX: return 16;
            case PRESET_VANILLA: return 12;
            default: return -1;
        }
    }

    public static int presetResolutionScale(int preset) {
        switch (preset) {
            case PRESET_VERY_LOW: return 85;
            case PRESET_LOW: return 100;
            case PRESET_MEDIUM: return 100;
            case PRESET_STANDARD: return 100;
            case PRESET_HIGH: return 100;
            case PRESET_VERY_HIGH: return 100;
            case PRESET_ULTRA: return 100;
            case PRESET_MAX: return 100;
            case PRESET_VANILLA: return 100;
            default: return -1;
        }
    }

    /** Syncs the slider prefs to a preset; the Vanilla preset also clears the saved shader. */
    public static void syncPresetPrefs(Context ctx, int preset) {
        if (preset < PRESET_VERY_LOW || preset > PRESET_VANILLA) return;
        int scale = presetResolutionScale(preset);
        if (scale > 0) saveRenderScalePref(ctx, scale);
        int rd = presetRenderDistance(preset);
        if (rd > 0) saveRenderDistancePref(ctx, rd);
        if (preset == PRESET_VANILLA) {
            saveActiveShader(ctx, "");
            clearShaderPending(ctx);
        }
    }

    public static String consumeCrashedShader(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        String pending = sp.getString(KEY_SHADER_PENDING, "");
        String active = sp.getString(KEY_ACTIVE_SHADER, "");
        boolean clean = sp.getBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true);
        // If either the shader was unproven OR the previous session crashed while a shader was active,
        // revert safely to Vanilla (empty) so players never get stuck in a shader crash loop.
        String crashed = (pending != null && !pending.trim().isEmpty())
                ? pending.trim()
                : ((!clean && active != null && !active.trim().isEmpty()) ? active.trim() : "");
        if (crashed.isEmpty()) {
            return null;
        }
        String bl = sp.getString(KEY_SHADER_BLACKLIST, "");
        if (!bl.contains(crashed)) {
            bl = bl.isEmpty() ? crashed : (bl + "," + crashed);
        }
        sp.edit()
                .remove(KEY_SHADER_PENDING)
                .putString(KEY_ACTIVE_SHADER, "")
                .putInt(KEY_ACTIVE_PRESET, PRESET_STANDARD)
                .putInt(KEY_PRESET_MODEL, PRESET_MODEL)
                .putString(KEY_SHADER_BLACKLIST, bl)
                .apply();
        return crashed;
    }

    public static void resetAutoGraphics(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        SharedPreferences.Editor ed = sp.edit()
                .remove(KEY_BOOT_PENDING)
                .remove(KEY_BLACKLIST_MASK)
                .remove(KEY_ACTIVE_PRESET)
                .remove(KEY_PRESET_MODEL)
                .remove(KEY_SHADER_PENDING)
                .remove(KEY_ACTIVE_SHADER)
                .remove(KEY_SHADER_BLACKLIST)
                .remove(KEY_VULKAN_LOST_REASON)
                // Reset must also leave Safe Ultra-Low: before this it stayed
                // on and kept the game at 3-4 chunks after the user reset.
                .putBoolean(KEY_SAFE_ULTRA_LOW_MODE, false)
                .putBoolean(KEY_JUST_ENTERED_SAFE_MODE, false)
                .putInt(KEY_STARTUP_CRASH_COUNT, 0)
                .putInt(KEY_VULKAN_CRASH_COUNT, 0)
                .putBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true);
        if (sp.getBoolean(KEY_VULKAN_LOST_FALLBACK_AUTO, false)) {
            ed.putString(KEY_BACKEND_OVERRIDE, "auto")
                    .putBoolean(KEY_VULKAN_LOST_FALLBACK_AUTO, false);
        }
        ed.apply();
    }

    public static String tierLabel(int tier) {
        switch (tier) {
            case TIER_1_VULKAN_FAST: return "Tier 1 • Vulkan Fast (1.1+)";
            case TIER_2_VULKAN_COMPAT: return "Tier 2 • Vulkan Compat";
            case TIER_3_GLES_STANDARD: return "Tier 3 • OpenGL ES 3.2 Safe";
            case TIER_4_GLES_POTATO: return "Tier 4 • OpenGL ES 3.0 Ultra-Low";
            default: return "Tier 5 • Hardware Notice";
        }
    }

    public static String buildDebugLog(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        int vk = sp.getInt(KEY_LAST_VULKAN_VER, getVulkanHardwareVersion(ctx));
        int hz = sp.getInt(KEY_LAST_REFRESH_HZ, getMaxRefreshHz(ctx));
        StringBuilder sb = new StringBuilder();
        sb.append("=== Freedom SMP Graphics Debug Log ===\n");
        sb.append("Device: ").append(Build.MANUFACTURER).append(" ").append(Build.MODEL).append("\n");
        sb.append("Android: ").append(Build.VERSION.RELEASE).append(" (API ").append(Build.VERSION.SDK_INT).append(")\n");
        sb.append("ABI: ").append(Build.SUPPORTED_ABIS != null && Build.SUPPORTED_ABIS.length > 0 ? Build.SUPPORTED_ABIS[0] : "unknown").append("\n");
        sb.append("SoC: ").append(getSocSummary()).append(isUnisocSoc() ? " (UNISOC)" : "").append("\n");
        sb.append("Total RAM: ").append(sp.getLong(KEY_LAST_RAM_MB, getTotalRamMb(ctx))).append(" MB\n");
        sb.append("Display Max Refresh: ").append(hz).append(" Hz\n");
        sb.append("Vulkan Hardware: ").append(formatVulkanVersion(vk)).append("\n");
        sb.append("GPU Vendor: ").append(sp.getString(KEY_LAST_VENDOR, "unknown")).append("\n");
        sb.append("GPU Renderer: ").append(sp.getString(KEY_LAST_GPU, "unknown")).append("\n");
        sb.append("GL Version: ").append(sp.getString(KEY_LAST_GL_VERSION, "unknown")).append("\n");
        sb.append("Constrained Mali-G57 Profile: ").append(isConstrainedMaliG57Device(ctx)).append("\n");
        sb.append("Zero Extra FBO: ").append(requiresZeroExtraFbos(ctx)).append("\n");
        String vkLostReason = sp.getString(KEY_VULKAN_LOST_REASON, "");
        if (vkLostReason != null && !vkLostReason.isEmpty()) {
            sb.append("Vulkan Lost Fallback Reason: ").append(vkLostReason).append("\n");
        }
        sb.append("Blacklisted Tiers Mask: 0x").append(Integer.toHexString(sp.getInt(KEY_BLACKLIST_MASK, 0))).append("\n");
        return sb.toString();
    }

    public static long getTotalRamMb(Context ctx) {
        try {
            ActivityManager am = (ActivityManager) ctx.getSystemService(Context.ACTIVITY_SERVICE);
            if (am != null) {
                ActivityManager.MemoryInfo mi = new ActivityManager.MemoryInfo();
                am.getMemoryInfo(mi);
                return mi.totalMem / (1024L * 1024L);
            }
        } catch (Throwable ignored) {}
        return 4096L;
    }

    private static String[] probeGpuEgl() {
        String renderer = "Unknown GPU";
        String vendor = "Unknown Vendor";
        String glVersion = "";
        EGLDisplay dpy = EGL14.EGL_NO_DISPLAY;
        EGLContext ctx = EGL14.EGL_NO_CONTEXT;
        EGLSurface surf = EGL14.EGL_NO_SURFACE;
        try {
            dpy = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
            int[] vers = new int[2];
            if (dpy != EGL14.EGL_NO_DISPLAY && EGL14.eglInitialize(dpy, vers, 0, vers, 1)) {
                int[] cfgAttr = {
                        EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
                        EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT,
                        EGL14.EGL_NONE
                };
                EGLConfig[] configs = new EGLConfig[1];
                int[] num = new int[1];
                if (EGL14.eglChooseConfig(dpy, cfgAttr, 0, configs, 0, 1, num, 0) && num[0] > 0) {
                    int[] ctxAttr = { EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE };
                    ctx = EGL14.eglCreateContext(dpy, configs[0], EGL14.EGL_NO_CONTEXT, ctxAttr, 0);
                    int[] surfAttr = { EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE };
                    surf = EGL14.eglCreatePbufferSurface(dpy, configs[0], surfAttr, 0);
                    if (ctx != EGL14.EGL_NO_CONTEXT && surf != EGL14.EGL_NO_SURFACE
                            && EGL14.eglMakeCurrent(dpy, surf, surf, ctx)) {
                        String r = GLES20.glGetString(GLES20.GL_RENDERER);
                        String v = GLES20.glGetString(GLES20.GL_VENDOR);
                        String gv = GLES20.glGetString(GLES20.GL_VERSION);
                        if (r != null && !r.isEmpty()) renderer = r;
                        if (v != null && !v.isEmpty()) vendor = v;
                        if (gv != null && !gv.isEmpty()) glVersion = gv;
                    }
                }
            }
        } catch (Throwable ignored) {
        } finally {
            try {
                if (dpy != EGL14.EGL_NO_DISPLAY) {
                    EGL14.eglMakeCurrent(dpy, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT);
                    if (surf != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(dpy, surf);
                    if (ctx != EGL14.EGL_NO_CONTEXT) EGL14.eglDestroyContext(dpy, ctx);
                    EGL14.eglTerminate(dpy);
                }
            } catch (Throwable ignored) {}
        }
        return new String[]{renderer, vendor, glVersion};
    }

    private static final String[] UNISOC_TOKENS = {
            "unisoc", "sprd", "ums", "t606", "t612", "t615", "t616", "t620", "t700", "sp9863"
    };

    /** Safe Unisoc/Spreadtrum SoC detection guarded across OEM Android versions. */
    public static boolean isUnisocSoc() {
        StringBuilder sb = new StringBuilder();
        if (Build.VERSION.SDK_INT >= 31) {
            try { if (Build.SOC_MANUFACTURER != null) sb.append(Build.SOC_MANUFACTURER).append(' '); } catch (Throwable ignored) {}
            try { if (Build.SOC_MODEL != null) sb.append(Build.SOC_MODEL).append(' '); } catch (Throwable ignored) {}
        }
        try { if (Build.HARDWARE != null) sb.append(Build.HARDWARE).append(' '); } catch (Throwable ignored) {}
        try { if (Build.BOARD != null) sb.append(Build.BOARD).append(' '); } catch (Throwable ignored) {}
        String combined = sb.toString().toLowerCase(Locale.ROOT);
        for (String tok : UNISOC_TOKENS) {
            if (combined.contains(tok)) return true;
        }
        return false;
    }

    public static String getSocSummary() {
        String m = "";
        String model = "";
        if (Build.VERSION.SDK_INT >= 31) {
            try { if (Build.SOC_MANUFACTURER != null) m = Build.SOC_MANUFACTURER.trim(); } catch (Throwable ignored) {}
            try { if (Build.SOC_MODEL != null) model = Build.SOC_MODEL.trim(); } catch (Throwable ignored) {}
        }
        String hw = "";
        String board = "";
        try { if (Build.HARDWARE != null) hw = Build.HARDWARE.trim(); } catch (Throwable ignored) {}
        try { if (Build.BOARD != null) board = Build.BOARD.trim(); } catch (Throwable ignored) {}
        String out = (m + " " + model).trim();
        if (out.isEmpty()) out = (hw + " " + board).trim();
        return out.isEmpty() ? "unknown" : out;
    }

    public static boolean isPowerVrGpu(String renderer, String vendor) {
        String r = renderer != null ? renderer.toLowerCase(Locale.ROOT) : "";
        String v = vendor != null ? vendor.toLowerCase(Locale.ROOT) : "";
        return r.contains("powervr") || v.contains("imagination")
                || r.contains("rogue") || r.contains("ge8") || r.contains("img bxm");
    }

    public static boolean isLowRam4Gb(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        long ramMb = sp.getLong(KEY_LAST_RAM_MB, 0L);
        if (ramMb <= 0L) ramMb = getTotalRamMb(ctx);
        return ramMb > 0L && ramMb <= 4200L;
    }

    public static boolean isLowRamOrPowerVr(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        String renderer = sp.getString(KEY_LAST_GPU, "");
        String vendor = sp.getString(KEY_LAST_VENDOR, "");
        return isLowRam4Gb(ctx) || isPowerVrGpu(renderer, vendor);
    }

    /**
     * Identifies Mali-G57 driver r41p0 and TECNO KL4 (Unisoc T615 + <= 4 GB RAM)
     * devices that require conservative chunk/sim caps and zero extra FBOs.
     */
    public static boolean isConstrainedMaliG57Device(Context ctx) {
        if (ctx == null) return false;
        SharedPreferences sp = prefs(ctx);
        String renderer = sp.getString(KEY_LAST_GPU, "");
        String glVersion = sp.getString(KEY_LAST_GL_VERSION, "");
        long ramMb = sp.getLong(KEY_LAST_RAM_MB, 0L);
        if (ramMb <= 0L) ramMb = getTotalRamMb(ctx);
        return isConstrainedMaliG57Device(ctx, renderer, glVersion, ramMb);
    }

    public static boolean isConstrainedMaliG57Device(
            Context ctx, String renderer, String glVersion, long ramMb) {
        String r = renderer != null ? renderer.toLowerCase(Locale.ROOT) : "";
        String gv = glVersion != null ? glVersion.toLowerCase(Locale.ROOT) : "";
        String model = Build.MODEL != null ? Build.MODEL.toLowerCase(Locale.ROOT) : "";
        String device = Build.DEVICE != null ? Build.DEVICE.toLowerCase(Locale.ROOT) : "";
        String mfg = Build.MANUFACTURER != null ? Build.MANUFACTURER.toLowerCase(Locale.ROOT) : "";
        String soc = getSocSummary().toLowerCase(Locale.ROOT);
        boolean isMaliG57 = r.contains("mali-g57");
        boolean isR41p0 = gv.contains("r41p0") || r.contains("r41p0");
        boolean isLowRam = ramMb > 0L && ramMb <= 4200L;
        boolean isT615 = soc.contains("t615");
        boolean isTecnoKl4 = (model.contains("kl4") || device.contains("kl4"))
                && (mfg.contains("tecno") || isUnisocSoc() || isMaliG57);
        return (isMaliG57 && (isR41p0 || isT615 || isLowRam)) || isTecnoKl4;
    }

    public static boolean isLowTierGpu(String renderer, String vendor) {
        String r = renderer != null ? renderer.toLowerCase(Locale.ROOT) : "";
        String v = vendor != null ? vendor.toLowerCase(Locale.ROOT) : "";
        return r.contains("mali-g52") || r.contains("mali-g57") || r.contains("mali-g68")
                || r.contains("mali-g31")
                || r.contains("mali-g51") || r.contains("mali-t") || r.contains("mali-400")
                || r.contains("powervr") || v.contains("imagination") || r.contains("img bxm")
                || r.contains("xclipse 5")
                || r.contains("adreno 610") || r.contains("adreno (tm) 610")
                || r.contains("adreno 612") || r.contains("adreno (tm) 612")
                || r.contains("adreno 616") || r.contains("adreno (tm) 616")
                || r.contains("adreno 618") || r.contains("adreno (tm) 618")
                || r.contains("adreno 619") || r.contains("adreno (tm) 619")
                || r.contains("adreno 5") || r.contains("adreno (tm) 5")
                || r.contains("adreno 4") || r.contains("adreno 3")
                || r.contains("unisoc") || r.contains("spreadtrum")
                || isUnisocSoc();
    }

    public static String getBackendOverride(Context ctx) {
        String v = prefs(ctx).getString(KEY_BACKEND_OVERRIDE, "auto");
        if ("vulkan".equals(v) || "gles".equals(v)) return v;
        return "auto";
    }

    /**
     * Records a slow-FPS watchdog event and selects a safer backend/preset for the
     * next launch without overriding shaders (caller guards shader OFF).
     * Returns a short human-readable action string for the one-tap notice.
     */
    public static String applySlowFpsFallback(Context ctx, double avgFps, int currentPreset, String currentApi) {
        SharedPreferences sp = prefs(ctx);
        String gpu = sp.getString(KEY_LAST_GPU, "unknown");
        String vendor = sp.getString(KEY_LAST_VENDOR, "unknown");
        int vkVer = sp.getInt(KEY_LAST_VULKAN_VER, 0);
        String soc = getSocSummary();
        String nextAction;
        // Never trap modern Vulkan 1.1+ GPUs (Adreno 6xx/7xx, Mali-G52/G57/G6xx)
        // on slower OpenGL ES on a transient FPS dip; step down preset first.
        boolean legacyVulkan = vkVer < VULKAN_1_1 || isPowerVrGpu(gpu, vendor);
        if (currentPreset > PRESET_VERY_LOW) {
            int safer = currentPreset > PRESET_LOW ? PRESET_LOW : PRESET_VERY_LOW;
            savePreset(ctx, safer);
            syncPresetPrefs(ctx, safer);
            nextAction = safer == PRESET_VERY_LOW
                    ? "Lowered next launch to Very Low preset"
                    : "Lowered next launch to Low preset";
        } else if (legacyVulkan && "vulkan".equals(currentApi) && !"gles".equals(getBackendOverride(ctx))) {
            setBackendOverride(ctx, "gles");
            nextAction = "Switched next launch to OpenGL ES Safe";
        } else {
            sp.edit().putBoolean(KEY_SAFE_ULTRA_LOW_MODE, true).apply();
            nextAction = "Enabled Safe Ultra-Low mode for next launch";
        }
        try {
            sp.edit()
                    .putString("slow_fps_last_diag",
                            String.format(Locale.ROOT, "fps=%.1f api=%s preset=%d gpu=%s soc=%s action=%s",
                                    avgFps, currentApi, currentPreset, gpu, soc, nextAction))
                    .putLong("slow_fps_last_ts", System.currentTimeMillis())
                    .apply();
        } catch (Throwable ignored) {}
        return nextAction;
    }

    public static void setBackendOverride(Context ctx, String mode) {
        String clean = ("vulkan".equals(mode) || "gles".equals(mode)) ? mode : "auto";
        prefs(ctx).edit().putString(KEY_BACKEND_OVERRIDE, clean).apply();
    }

    public static void resetToSafeDefaults(Context ctx) {
        prefs(ctx).edit()
                .remove(KEY_BOOT_PENDING)
                .remove(KEY_BLACKLIST_MASK)
                .remove(KEY_SHADER_PENDING)
                .remove(KEY_VULKAN_LOST_REASON)
                .putString(KEY_ACTIVE_SHADER, "")
                .putInt(KEY_PRESET_MODEL, PRESET_MODEL)
                .putInt(KEY_ACTIVE_PRESET, PRESET_LOW)
                .putString(KEY_BACKEND_OVERRIDE, "auto")
                .putBoolean(KEY_VULKAN_LOST_FALLBACK_AUTO, false)
                .putBoolean(KEY_SAFE_ULTRA_LOW_MODE, false)
                .putBoolean(KEY_JUST_ENTERED_SAFE_MODE, false)
                .putInt(KEY_STARTUP_CRASH_COUNT, 0)
                .putInt(KEY_VULKAN_CRASH_COUNT, 0)
                .putBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true)
                .apply();
    }

    private static boolean isBudgetDeviceInternal(Context ctx, String renderer, String vendor, long ramMb) {
        boolean lowRamFlag = false;
        try {
            ActivityManager am = (ActivityManager) ctx.getApplicationContext().getSystemService(Context.ACTIVITY_SERVICE);
            if (am != null) lowRamFlag = am.isLowRamDevice();
        } catch (Throwable ignored) {}
        return lowRamFlag || (ramMb > 0 && ramMb <= 6500L) || isLowTierGpu(renderer, vendor);
    }

    public static org.json.JSONObject buildDeviceSpecsJson(Context ctx) {
        org.json.JSONObject o = new org.json.JSONObject();
        try {
            SharedPreferences sp = prefs(ctx);
            String soc = "";
            if (Build.VERSION.SDK_INT >= 31) {
                try { soc = Build.SOC_MODEL != null ? Build.SOC_MODEL : ""; } catch (Throwable ignored) {}
            }
            if (soc.isEmpty()) soc = Build.HARDWARE != null ? Build.HARDWARE : Build.BOARD;
            o.put("os", "Android " + Build.VERSION.RELEASE + " (API " + Build.VERSION.SDK_INT + ")");
            o.put("device", (Build.MANUFACTURER + " " + Build.MODEL).trim());
            o.put("cpu", soc != null ? soc.trim() : "Unknown");
            o.put("cores", Runtime.getRuntime().availableProcessors());
            o.put("gpu", sp.getString(KEY_LAST_GPU, ""));
            o.put("vendor", sp.getString(KEY_LAST_VENDOR, ""));
            o.put("gl_version", sp.getString(KEY_LAST_GL_VERSION, ""));
            o.put("backend", sp.getString(KEY_BACKEND_OVERRIDE, "auto"));
            o.put("vulkan_ver", sp.getInt(KEY_LAST_VULKAN_VER, 0));
            o.put("ram_total_mb", getTotalRamMb(ctx));
            o.put("max_hz", getMaxRefreshHz(ctx));
            o.put("preset", getSavedPreset(ctx, PRESET_STANDARD));
            o.put("render_distance", getRenderDistancePref(ctx));
            o.put("simulation_distance", getSimulationDistancePref(ctx));
            o.put("zero_extra_fbo", requiresZeroExtraFbos(ctx));
            o.put("render_scale", getRenderScalePref(ctx));
            o.put("active_shader", getActiveShader(ctx));
            String vkLostReason = sp.getString(KEY_VULKAN_LOST_REASON, "");
            if (vkLostReason != null && !vkLostReason.isEmpty()) {
                o.put("vulkan_lost_reason", vkLostReason);
            }
            o.put("app_version", dev.horizon.android.BuildConfig.VERSION_NAME);
        } catch (Throwable ignored) {}
        return o;
    }

    public static boolean isBudgetDevice(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        String renderer = sp.getString(KEY_LAST_GPU, "");
        String vendor = sp.getString(KEY_LAST_VENDOR, "");
        long ramMb = sp.getLong(KEY_LAST_RAM_MB, 0L);
        if (ramMb <= 0L) ramMb = getTotalRamMb(ctx);
        return isBudgetDeviceInternal(ctx, renderer, vendor, ramMb);
    }

    public static boolean isSafeUltraLowMode(Context ctx) {
        return prefs(ctx).getBoolean(KEY_SAFE_ULTRA_LOW_MODE, false);
    }

    public static boolean consumeJustEnteredSafeMode(Context ctx) {
        SharedPreferences sp = prefs(ctx);
        boolean v = sp.getBoolean(KEY_JUST_ENTERED_SAFE_MODE, false);
        if (v) sp.edit().putBoolean(KEY_JUST_ENTERED_SAFE_MODE, false).apply();
        return v;
    }

    public static void markSessionStarted(Context ctx) {
        prefs(ctx).edit().putBoolean(KEY_LAST_SESSION_CLEAN_EXIT, false).apply();
    }

    public static void markSessionHealthy(Context ctx) {
        prefs(ctx).edit()
                .putBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true)
                .putInt(KEY_STARTUP_CRASH_COUNT, 0)
                .apply();
    }

    public static void clearSafeUltraLowMode(Context ctx) {
        prefs(ctx).edit()
                .putBoolean(KEY_SAFE_ULTRA_LOW_MODE, false)
                .putBoolean(KEY_JUST_ENTERED_SAFE_MODE, false)
                .putInt(KEY_STARTUP_CRASH_COUNT, 0)
                .putBoolean(KEY_LAST_SESSION_CLEAN_EXIT, true)
                .apply();
    }

    /**
     * Returns true when Android 11+ (API 30+) confirms the most recent process exit
     * was user-initiated (Recents swipe / `remove task`), app self-exit, permission
     * change, or OS package update — NOT a crash, native crash, ANR, or signal kill.
     */
    private static boolean wasLastExitBenign(Context ctx) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return false;
        }
        try {
            ActivityManager am = (ActivityManager) ctx.getApplicationContext()
                    .getSystemService(Context.ACTIVITY_SERVICE);
            if (am == null) return false;
            java.util.List<android.app.ApplicationExitInfo> exits =
                    am.getHistoricalProcessExitReasons(ctx.getPackageName(), 0, 2);
            if (exits == null || exits.isEmpty()) return false;
            int reason = exits.get(0).getReason();
            return reason == android.app.ApplicationExitInfo.REASON_USER_REQUESTED
                    || reason == android.app.ApplicationExitInfo.REASON_USER_STOPPED
                    || reason == android.app.ApplicationExitInfo.REASON_EXIT_SELF
                    || reason == android.app.ApplicationExitInfo.REASON_PACKAGE_STATE_CHANGE
                    || reason == android.app.ApplicationExitInfo.REASON_PACKAGE_UPDATED
                    || reason == android.app.ApplicationExitInfo.REASON_PERMISSION_CHANGE
                    || reason == android.app.ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE
                    || reason == android.app.ApplicationExitInfo.REASON_OTHER;
        } catch (Throwable ignored) {
            return false;
        }
    }
}
