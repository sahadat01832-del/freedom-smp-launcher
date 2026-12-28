package org.freedomsmp.client;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;
import dev.horizon.android.BuildConfig;
import java.io.BufferedReader;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Smooth 72-hour Active Lease, Background Integrity Check-in, Multi-Server Telemetry,
 * Tamper Forensic Reporting, and Version/Ban Kill-Switch Manager.
 *
 * Strictly executes all hashing, /proc scanning, and HTTP requests on a low-priority
 * background thread (NEVER on the UI or render thread, ZERO FPS impact).
 */
public final class FreedomSecurityManager {
    private static final String TAG = "FreedomSecurity";
    private static final String PREFS = "freedom_security_lease_prefs";
    private static final String KEY_LEASE_JSON = "signed_lease_json";
    private static final String KEY_PENDING_ACTIVITY = "pending_activity_json";
    private static final String KEY_SECURITY_API_URL = "security_api_url";
    private static final String APP_SALT = "fsmp_device_salt_v1_2026";
    public static final String PINNED_CERT_SHA256 =
            "df50dc3a5b35058394e544848b78589dfe5a436d508125ca0e76ed452c7db76d";
    // Injected at build time via the FREEDOM_HANDSHAKE_SECRET GitHub Actions secret
    // (see packaging/android/build.gradle). The fallback is for local/dev builds only.
    public static final String DEFAULT_HANDSHAKE_SECRET = BuildConfig.HANDSHAKE_SECRET;
    public static final String DEFAULT_SECURITY_API_URL =
            FreedomRemoteConfig.DEFAULT_SECURITY_API_URL;
    public static final long LEASE_DURATION_SECS = 72L * 3600L;
    private static final long PERIODIC_CHECKIN_MS = 6L * 3600L * 1000L;
    private static final int CONNECT_TIMEOUT_MS = 4000;
    private static final int READ_TIMEOUT_MS = 5000;

    private static final AtomicBoolean sPeriodicStarted = new AtomicBoolean(false);
    private static final java.util.concurrent.ScheduledExecutorService sPlaytimeExec =
            java.util.concurrent.Executors.newSingleThreadScheduledExecutor(new java.util.concurrent.ThreadFactory() {
                @Override public Thread newThread(Runnable r) {
                    Thread t = new Thread(r, "freedom-playtime-udp");
                    t.setPriority(Thread.MIN_PRIORITY);
                    t.setDaemon(true);
                    return t;
                }
            });
    private static volatile String sCachedDeviceHash = "";
    private static volatile String sCachedCertSha256 = "";
    private static volatile String sCachedDexSha256 = "";
    private static volatile String sCachedSoSha256 = "";
    private static volatile List<String> sCachedTamperFlags = new ArrayList<>();

    public enum DecisionType {
        ALLOW_SMOOTH_PLAY,
        UPDATE_BANNER_AVAILABLE,
        REQUIRE_INTERNET_VERIFY,
        FORCE_UPDATE,
        LAUNCHER_DISABLED
    }

    public static final class LeaseDecision {
        public final DecisionType type;
        public final int minVersionCode;
        public final int latestVersionCode;
        public final String apkDownloadUrl;
        public final String banReason;
        public final String appealContact;

        public LeaseDecision(
                DecisionType type,
                int minVersionCode,
                int latestVersionCode,
                String apkDownloadUrl,
                String banReason,
                String appealContact) {
            this.type = type;
            this.minVersionCode = minVersionCode;
            this.latestVersionCode = latestVersionCode;
            this.apkDownloadUrl = apkDownloadUrl != null ? apkDownloadUrl : "";
            this.banReason = banReason != null ? banReason : "";
            this.appealContact = appealContact != null ? appealContact : "";
        }
    }

    public interface CheckinCallback {
        void onDecision(LeaseDecision decision);
    }

    private FreedomSecurityManager() {}

    public static String computeDeviceHash(Context ctx) {
        if (!sCachedDeviceHash.isEmpty()) return sCachedDeviceHash;
        try {
            String androidId = Settings.Secure.getString(
                    ctx.getApplicationContext().getContentResolver(),
                    Settings.Secure.ANDROID_ID);
            if (androidId == null) androidId = "unknown";
            String raw = androidId + "|" + Build.MODEL + "|" + Build.FINGERPRINT + "|" + APP_SALT;
            sCachedDeviceHash = sha256Hex(raw.getBytes(StandardCharsets.UTF_8));
        } catch (Throwable err) {
            sCachedDeviceHash = sha256Hex((Build.MODEL + "|" + APP_SALT).getBytes(StandardCharsets.UTF_8));
        }
        return sCachedDeviceHash;
    }

    public static String deviceModelName() {
        String mfg = Build.MANUFACTURER != null ? Build.MANUFACTURER.trim() : "";
        String mdl = Build.MODEL != null ? Build.MODEL.trim() : "Android";
        if (!mfg.isEmpty() && !mdl.toLowerCase(Locale.ROOT).startsWith(mfg.toLowerCase(Locale.ROOT))) {
            return mfg + " " + mdl;
        }
        return mdl;
    }

    @SuppressWarnings("deprecation")
    public static String computeCertSha256(Context ctx) {
        if (!sCachedCertSha256.isEmpty()) return sCachedCertSha256;
        try {
            PackageInfo pi = ctx.getApplicationContext().getPackageManager()
                    .getPackageInfo(ctx.getPackageName(), PackageManager.GET_SIGNATURES);
            if (pi != null && pi.signatures != null && pi.signatures.length > 0) {
                sCachedCertSha256 = sha256Hex(pi.signatures[0].toByteArray());
            }
        } catch (Throwable err) {
            Log.w(TAG, "cert hash failed", err);
        }
        return sCachedCertSha256;
    }

    private static void ensureBinaryHashesComputed(Context ctx) {
        String cert = computeCertSha256(ctx);
        List<String> flags = new ArrayList<>();
        if (!cert.isEmpty() && !PINNED_CERT_SHA256.equalsIgnoreCase(cert)) {
            flags.add("APK_RESIGNED");
        }
        if (sCachedDexSha256.isEmpty() || sCachedSoSha256.isEmpty()) {
            try {
                String apkPath = ctx.getApplicationInfo().sourceDir;
                if (apkPath != null) {
                    try (ZipFile zf = new ZipFile(apkPath)) {
                        if (sCachedDexSha256.isEmpty()) {
                            ZipEntry dex = zf.getEntry("classes.dex");
                            if (dex != null) {
                                try (InputStream is = zf.getInputStream(dex)) {
                                    sCachedDexSha256 = sha256Stream(is);
                                }
                            }
                        }
                        if (sCachedSoSha256.isEmpty()) {
                            ZipEntry so = zf.getEntry("lib/arm64-v8a/libhorizon_android.so");
                            if (so != null) {
                                try (InputStream is = zf.getInputStream(so)) {
                                    sCachedSoSha256 = sha256Stream(is);
                                }
                            }
                        }
                    }
                }
            } catch (Throwable err) {
                Log.w(TAG, "APK binary hash probe failed", err);
            }
        }
        if (detectRuntimeHooks()) {
            flags.add("HOOK_DETECTED");
        }
        sCachedTamperFlags = flags;
    }

    private static boolean detectRuntimeHooks() {
        try {
            File status = new File("/proc/self/status");
            if (status.isFile()) {
                try (BufferedReader br = new BufferedReader(new InputStreamReader(new FileInputStream(status)))) {
                    String line;
                    while ((line = br.readLine()) != null) {
                        if (line.startsWith("TracerPid:")) {
                            String val = line.substring("TracerPid:".length()).trim();
                            if (!"0".equals(val) && !val.isEmpty()) return true;
                            break;
                        }
                    }
                }
            }
            File maps = new File("/proc/self/maps");
            if (maps.isFile()) {
                try (BufferedReader br = new BufferedReader(new InputStreamReader(new FileInputStream(maps)))) {
                    String line;
                    while ((line = br.readLine()) != null) {
                        String low = line.toLowerCase(Locale.ROOT);
                        if (low.contains("frida-agent") || low.contains("frida-gadget")
                                || low.contains("xposedbridge") || low.contains("lsposed")
                                || low.contains("libsubstrate")) {
                            return true;
                        }
                    }
                }
            }
        } catch (Throwable ignored) {}
        return false;
    }

    /**
     * Startup check-in with smooth 72-hour offline lease fallback.
     * Runs on a low-priority background thread and delivers LeaseDecision on the main thread.
     */
    public static void checkInAtLaunchAsync(
            final Context ctx,
            final String username,
            final FreedomRemoteConfig.Config remoteCfg,
            final CheckinCallback callback) {
        final Context appCtx = ctx.getApplicationContext();
        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                ensureBinaryHashesComputed(appCtx);
                String apiBase = resolveSecurityApiUrl(appCtx, remoteCfg);
                if (!apiBase.isEmpty()) {
                    appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                            .edit().putString(KEY_SECURITY_API_URL, apiBase).apply();
                }

                boolean maintenance = remoteCfg != null && remoteCfg.maintenance;
                int cfgMinVer = remoteCfg != null ? remoteCfg.minSupportedVersionCode : 1;
                int cfgLatestVer = remoteCfg != null ? remoteCfg.latestVersionCode : BuildConfig.VERSION_CODE;
                String cfgApkUrl = remoteCfg != null ? remoteCfg.apkDownloadUrl : "";
                String appeal = remoteCfg != null ? remoteCfg.appealContact : "Join Freedom SMP Discord for appeal";

                JSONObject freshLease = performCheckinHttp(appCtx, apiBase, username, "Launcher");
                if (freshLease != null) {
                    saveLease(appCtx, freshLease);
                    if (!sCachedTamperFlags.isEmpty()) {
                        sendTamperReportHttp(appCtx, apiBase, username, freshLease);
                    }
                    flushPendingActivity(appCtx, apiBase);
                }

                JSONObject lease = freshLease != null ? freshLease : loadSavedLease(appCtx);
                final LeaseDecision decision = evaluateLease(
                        lease,
                        System.currentTimeMillis() / 1000L,
                        BuildConfig.VERSION_CODE,
                        maintenance,
                        cfgMinVer,
                        cfgLatestVer,
                        cfgApkUrl,
                        appeal);

                new Handler(Looper.getMainLooper()).post(new Runnable() {
                    @Override
                    public void run() {
                        if (callback != null) callback.onDecision(decision);
                    }
                });
            }
        }, "freedom-security-checkin");
        t.setPriority(Thread.MIN_PRIORITY);
        t.setDaemon(true);
        t.start();
    }

    /**
     * Starts a silent 6-hour periodic check-in loop while the app stays open.
     * Never interrupts active gameplay.
     */
    public static void startPeriodicCheckin(final Context ctx, final String username) {
        if (!sPeriodicStarted.compareAndSet(false, true)) return;
        final Context appCtx = ctx.getApplicationContext();
        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                while (true) {
                    try {
                        Thread.sleep(PERIODIC_CHECKIN_MS);
                        ensureBinaryHashesComputed(appCtx);
                        String apiBase = appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                                .getString(KEY_SECURITY_API_URL, DEFAULT_SECURITY_API_URL);
                        if (apiBase == null || apiBase.trim().isEmpty()) apiBase = DEFAULT_SECURITY_API_URL;
                        JSONObject fresh = performCheckinHttp(appCtx, apiBase, username, "InGame");
                        if (fresh != null) {
                            saveLease(appCtx, fresh);
                            flushPendingActivity(appCtx, apiBase);
                        }
                    } catch (InterruptedException ie) {
                        return;
                    } catch (Throwable ignored) {}
                }
            }
        }, "freedom-security-periodic");
        t.setPriority(Thread.MIN_PRIORITY);
        t.setDaemon(true);
        t.start();
    }

    /**
     * Non-blocking background multi-server activity telemetry (`POST /api/security/activity`).
     * Fires when joining Freedom SMP, any external server, or Singleplayer.
     * If offline, caches only the latest 1 pending summary and skips without delaying connection.
     */
    public static void reportServerActivityAsync(
            final Context ctx,
            final String username,
            final String serverName,
            final String serverAddress) {
        final Context appCtx = ctx.getApplicationContext();
        // Phase 4: reuse the single low-priority playtime/activity executor
        // instead of spawning a new thread for every server-activity event.
        try {
            sPlaytimeExec.execute(new Runnable() {
            @Override
            public void run() {
                try {
                    ensureBinaryHashesComputed(appCtx);
                    JSONObject payload = new JSONObject();
                    payload.put("username", username != null ? username : "");
                    payload.put("device_hash", computeDeviceHash(appCtx));
                    payload.put("device_model", deviceModelName());
                    payload.put("launcher_version", BuildConfig.VERSION_NAME);
                    payload.put("version_code", BuildConfig.VERSION_CODE);
                    payload.put("integrity_status", sCachedTamperFlags.isEmpty() ? "OFFICIAL_VERIFIED" : "TAMPERED");
                    payload.put("server_name", serverName != null && !serverName.isEmpty() ? serverName : serverAddress);
                    payload.put("server_address", serverAddress != null && !serverAddress.isEmpty() ? serverAddress : "Singleplayer");
                    payload.put("timestamp", System.currentTimeMillis() / 1000L);

                    String apiBase = appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                            .getString(KEY_SECURITY_API_URL, DEFAULT_SECURITY_API_URL);
                    if (apiBase == null || apiBase.trim().isEmpty()) apiBase = DEFAULT_SECURITY_API_URL;
                    if (sendSecurityRequest(apiBase, FreedomSecurityUdpClient.OP_ACTIVITY, "/api/security/activity", payload) == null) {
                        appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                                .edit().putString(KEY_PENDING_ACTIVITY, payload.toString()).apply();
                    } else {
                        appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                                .edit().remove(KEY_PENDING_ACTIVITY).apply();
                    }
                } catch (Throwable ignored) {}
            }
            });
        } catch (Throwable ignored) {}
    }

    private static void flushPendingActivity(Context appCtx, String apiBase) {
        if (apiBase == null || apiBase.isEmpty()) return;
        try {
            SharedPreferences sp = appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
            String pending = sp.getString(KEY_PENDING_ACTIVITY, null);
            if (pending != null && !pending.isEmpty()) {
                if (sendSecurityRequest(apiBase, FreedomSecurityUdpClient.OP_ACTIVITY, "/api/security/activity", new JSONObject(pending)) != null) {
                    sp.edit().remove(KEY_PENDING_ACTIVITY).apply();
                }
            }
        } catch (Throwable ignored) {}
    }

    /**
     * Lightweight per-server playtime telemetry (join / 60s heartbeat / leave)
     * over a single dedicated low-priority daemon thread (OP_PLAYTIME = 0x06).
     */
    public static void sendPlaytimeEventAsync(
            final Context ctx,
            final String eventKind,
            final String username,
            final String mode,
            final String serverAddress,
            final String sessionId,
            final int elapsedSecs) {
        if (ctx == null || eventKind == null || eventKind.isEmpty()) return;
        final Context appCtx = ctx.getApplicationContext();
        try {
            sPlaytimeExec.execute(new Runnable() {
                @Override public void run() {
                    try {
                        JSONObject payload = new JSONObject();
                        payload.put("event", eventKind);
                        payload.put("username", username != null ? username : "");
                        payload.put("device_hash", computeDeviceHash(appCtx));
                        payload.put("device_model", deviceModelName());
                        payload.put("launcher_version", BuildConfig.VERSION_NAME);
                        payload.put("version_code", BuildConfig.VERSION_CODE);
                        payload.put("mode", mode != null && !mode.isEmpty() ? mode : "mp");
                        payload.put("server_address", serverAddress != null && !serverAddress.isEmpty() ? serverAddress : "Singleplayer");
                        payload.put("server_name", serverAddress != null && !serverAddress.isEmpty() ? serverAddress : "Singleplayer");
                        payload.put("session_id", sessionId != null ? sessionId : "");
                        payload.put("elapsed_secs", Math.max(0, elapsedSecs));
                        payload.put("timestamp", System.currentTimeMillis() / 1000L);

                        String apiBase = appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                                .getString(KEY_SECURITY_API_URL, DEFAULT_SECURITY_API_URL);
                        if (apiBase == null || apiBase.trim().isEmpty()) apiBase = DEFAULT_SECURITY_API_URL;
                        sendSecurityRequest(
                                apiBase,
                                FreedomSecurityUdpClient.OP_PLAYTIME,
                                "/api/security/playtime",
                                payload);
                    } catch (Throwable ignored) {}
                }
            });
        } catch (Throwable ignored) {}
    }

    public static String resolveSecurityApiUrl(Context appCtx, FreedomRemoteConfig.Config cfg) {
        if (cfg != null) {
            if (cfg.hasSecurityUdpEndpoint()) {
                return "udp://" + cfg.securityUdpHost.trim() + ":" + cfg.securityUdpPort;
            }
            if (cfg.securityApiUrl != null && !cfg.securityApiUrl.trim().isEmpty()) {
                return stripTrailingSlash(cfg.securityApiUrl.trim());
            }
            return DEFAULT_SECURITY_API_URL;
        }
        if (appCtx != null) {
            String saved = appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                    .getString(KEY_SECURITY_API_URL, "");
            if (saved != null && !saved.trim().isEmpty()) {
                return stripTrailingSlash(saved.trim());
            }
        }
        return DEFAULT_SECURITY_API_URL;
    }

    private static String stripTrailingSlash(String s) {
        while (s.endsWith("/")) s = s.substring(0, s.length() - 1);
        return s;
    }

    private static JSONObject performCheckinHttp(
            Context appCtx, String apiBase, String username, String currentServer) {
        if (apiBase == null || apiBase.isEmpty()) apiBase = DEFAULT_SECURITY_API_URL;
        try {
            JSONObject body = new JSONObject();
            body.put("username", username != null ? username : "");
            body.put("device_hash", computeDeviceHash(appCtx));
            body.put("device_model", deviceModelName());
            body.put("version_code", BuildConfig.VERSION_CODE);
            body.put("version_name", BuildConfig.VERSION_NAME);
            body.put("cert_sha256", computeCertSha256(appCtx));
            body.put("dex_sha256", sCachedDexSha256);
            body.put("so_sha256", sCachedSoSha256);
            body.put("current_server", currentServer != null ? currentServer : "Launcher");
            JSONArray flagsArr = new JSONArray();
            for (String f : sCachedTamperFlags) flagsArr.put(f);
            body.put("tamper_flags", flagsArr);

            String resp = sendSecurityRequest(
                    apiBase, FreedomSecurityUdpClient.OP_CHECKIN, "/api/security/checkin", body);
            if (resp != null && !resp.isEmpty()) {
                return new JSONObject(resp);
            }
        } catch (Throwable err) {
            Log.d(TAG, "Check-in offline/unreachable: " + err.getMessage());
        }
        return null;
    }

    private static void sendTamperReportHttp(
            Context appCtx, String apiBase, String username, JSONObject checkinResp) {
        if (apiBase == null || apiBase.isEmpty()) apiBase = DEFAULT_SECURITY_API_URL;
        try {
            JSONObject body = new JSONObject();
            body.put("username", username != null ? username : "");
            body.put("device_hash", computeDeviceHash(appCtx));
            body.put("device_model", deviceModelName());
            JSONArray flagsArr = new JSONArray();
            for (String f : sCachedTamperFlags) flagsArr.put(f);
            body.put("violation_codes", flagsArr);
            body.put("dex_sha256", sCachedDexSha256);
            body.put("so_sha256", sCachedSoSha256);
            body.put("cert_sha256", computeCertSha256(appCtx));
            body.put("timestamp", System.currentTimeMillis() / 1000L);
            sendSecurityRequest(
                    apiBase, FreedomSecurityUdpClient.OP_TAMPER, "/api/security/tamper-report", body);
        } catch (Throwable ignored) {}
    }

    public static JSONObject queryStatusSync(Context appCtx, String apiBase, String username) {
        if (apiBase == null || apiBase.isEmpty()) apiBase = DEFAULT_SECURITY_API_URL;
        try {
            JSONObject body = new JSONObject();
            body.put("username", username != null ? username : "");
            body.put("device_hash", computeDeviceHash(appCtx));
            String resp = sendSecurityRequest(
                    apiBase, FreedomSecurityUdpClient.OP_STATUS, "/api/security/status", body);
            if (resp != null && !resp.isEmpty()) {
                return new JSONObject(resp);
            }
        } catch (Throwable ignored) {}
        return null;
    }

    private static String sendSecurityRequest(
            String apiBase, byte udpOp, String httpPath, JSONObject payload) {
        if (apiBase == null || apiBase.trim().isEmpty()) return null;
        String base = stripTrailingSlash(apiBase.trim());
        FreedomSecurityUdpClient.UdpEndpoint udp = FreedomSecurityUdpClient.parseUdpUrl(base);
        if (udp != null) {
            return FreedomSecurityUdpClient.sendAndReceive(
                    udp.host, udp.port, udpOp, payload.toString(), DEFAULT_HANDSHAKE_SECRET);
        }
        if (base.startsWith("http://") || base.startsWith("https://")) {
            if (udpOp == FreedomSecurityUdpClient.OP_STATUS) {
                String u = java.net.URLEncoder.encode(payload.optString("username", ""));
                String d = java.net.URLEncoder.encode(payload.optString("device_hash", ""));
                return getUrlForResponse(base + httpPath + "?username=" + u + "&device_hash=" + d);
            }
            return postJsonForResponse(base + httpPath, payload);
        }
        return null;
    }

    private static String getUrlForResponse(String urlStr) {
        HttpURLConnection conn = null;
        try {
            URL url = new URL(urlStr);
            conn = (HttpURLConnection) url.openConnection();
            conn.setRequestMethod("GET");
            conn.setConnectTimeout(CONNECT_TIMEOUT_MS);
            conn.setReadTimeout(READ_TIMEOUT_MS);
            int code = conn.getResponseCode();
            if (code >= 200 && code < 300) {
                try (BufferedReader br = new BufferedReader(
                        new InputStreamReader(conn.getInputStream(), StandardCharsets.UTF_8))) {
                    StringBuilder sb = new StringBuilder();
                    String line;
                    while ((line = br.readLine()) != null) sb.append(line);
                    return sb.toString();
                }
            }
        } catch (Throwable ignored) {
        } finally {
            if (conn != null) conn.disconnect();
        }
        return null;
    }

    public static LeaseDecision evaluateLease(
            JSONObject lease,
            long nowSecs,
            int appVersionCode,
            boolean maintenanceMode,
            int fallbackMinVer,
            int fallbackLatestVer,
            String fallbackApkUrl,
            String appealContact) {
        int minVer = fallbackMinVer;
        int latestVer = fallbackLatestVer;
        String apkUrl = fallbackApkUrl != null ? fallbackApkUrl : "";

        if (lease != null) {
            int lMin = lease.optInt("min_version_code", 0);
            int lLat = lease.optInt("latest_version_code", 0);
            if (lMin > 0) minVer = Math.max(minVer, lMin);
            if (lLat > 0) latestVer = Math.max(latestVer, lLat);
            String lUrl = lease.optString("apk_download_url", "");
            if (!lUrl.isEmpty()) apkUrl = lUrl;

            String status = lease.optString("status", "ACTIVE");
            if (!maintenanceMode && "DISABLED".equalsIgnoreCase(status)) {
                String reason = lease.optString(
                        "ban_reason",
                        "Your Freedom SMP Launcher access has been disabled by administration.");
                return new LeaseDecision(
                        DecisionType.LAUNCHER_DISABLED, minVer, latestVer, apkUrl, reason, appealContact);
            }
        }

        if (minVer > 0 && appVersionCode < minVer) {
            return new LeaseDecision(
                    DecisionType.FORCE_UPDATE, minVer, latestVer, apkUrl, "", appealContact);
        }

        if (lease == null) {
            // Very first launch with no saved lease: if remoteConfig loaded from GitHub Pages,
            // allow if maintenance_mode is true; otherwise require internet verification.
            if (maintenanceMode) {
                return new LeaseDecision(
                        DecisionType.ALLOW_SMOOTH_PLAY, minVer, latestVer, apkUrl, "", appealContact);
            }
            return new LeaseDecision(
                    DecisionType.REQUIRE_INTERNET_VERIFY, minVer, latestVer, apkUrl, "", appealContact);
        }

        long expiresAt = lease.optLong("lease_expires_at", 0L);
        if (nowSecs >= expiresAt && !maintenanceMode) {
            return new LeaseDecision(
                    DecisionType.REQUIRE_INTERNET_VERIFY, minVer, latestVer, apkUrl, "", appealContact);
        }

        if (latestVer > appVersionCode) {
            return new LeaseDecision(
                    DecisionType.UPDATE_BANNER_AVAILABLE, minVer, latestVer, apkUrl, "", appealContact);
        }
        return new LeaseDecision(
                DecisionType.ALLOW_SMOOTH_PLAY, minVer, latestVer, apkUrl, "", appealContact);
    }

    private static void saveLease(Context appCtx, JSONObject lease) {
        try {
            appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                    .edit().putString(KEY_LEASE_JSON, lease.toString()).apply();
            File f = new File(appCtx.getFilesDir(), "freedom_security_lease.json");
            try (FileOutputStream fos = new FileOutputStream(f)) {
                fos.write(lease.toString().getBytes(StandardCharsets.UTF_8));
                fos.flush();
            }
        } catch (Throwable ignored) {}
    }

    public static String getSessionToken(Context ctx) {
        if (ctx == null) return "";
        JSONObject lease = loadSavedLease(ctx.getApplicationContext());
        return lease != null ? lease.optString("session_token", "") : "";
    }

    /** Returns the raw configured API endpoint (`udp://host:port` or `http(s)://host:port`). */
    public static String getRawApiBaseUrl(Context ctx) {
        String raw = DEFAULT_SECURITY_API_URL;
        if (ctx != null) {
            raw = ctx.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                    .getString(KEY_SECURITY_API_URL, DEFAULT_SECURITY_API_URL);
        }
        if (raw == null || raw.trim().isEmpty()) raw = DEFAULT_SECURITY_API_URL;
        return stripTrailingSlash(raw.trim());
    }

    /**
     * Unified GET helper: transparently tunnels `/api/*` requests through signed chunked
     * FSMP OP_API_PROXY (0x07) when the configured endpoint is `udp://`, or uses direct
     * HTTP/HTTPS when on LAN.
     */
    public static String apiGet(Context ctx, String pathAndQuery, int timeoutMs) {
        if (pathAndQuery == null || pathAndQuery.isEmpty()) return null;
        String base = getRawApiBaseUrl(ctx);
        FreedomSecurityUdpClient.UdpEndpoint udp = FreedomSecurityUdpClient.parseUdpUrl(base);
        if (udp != null) {
            int qIdx = pathAndQuery.indexOf('?');
            String path = qIdx >= 0 ? pathAndQuery.substring(0, qIdx) : pathAndQuery;
            String query = qIdx >= 0 ? pathAndQuery.substring(qIdx + 1) : "";
            FreedomSecurityUdpClient.ApiResponse res = FreedomSecurityUdpClient.apiProxy(
                    udp.host, udp.port, "GET", path, query, "", DEFAULT_HANDSHAKE_SECRET, timeoutMs);
            if (res != null && res.status >= 200 && res.status < 500) {
                return res.body;
            }
            return null;
        }
        HttpURLConnection conn = null;
        try {
            conn = (HttpURLConnection) new URL(base + pathAndQuery).openConnection();
            conn.setRequestMethod("GET");
            conn.setConnectTimeout(timeoutMs);
            conn.setReadTimeout(timeoutMs);
            int code = conn.getResponseCode();
            if (code >= 200 && code < 500) {
                return readHttpBounded(conn, code >= 400, 262_144);
            }
        } catch (Throwable ignored) {
        } finally {
            if (conn != null) conn.disconnect();
        }
        return null;
    }

    /**
     * Unified POST helper: transparently tunnels `/api/*` requests through signed chunked
     * FSMP OP_API_PROXY (0x07) when the configured endpoint is `udp://`, or uses direct
     * HTTP/HTTPS when on LAN. Returns response body for HTTP 200..499, else null.
     */
    public static String apiPost(Context ctx, String path, JSONObject payload, int timeoutMs) {
        if (path == null || path.isEmpty()) return null;
        String bodyStr = payload != null ? payload.toString() : "{}";
        String base = getRawApiBaseUrl(ctx);
        FreedomSecurityUdpClient.UdpEndpoint udp = FreedomSecurityUdpClient.parseUdpUrl(base);
        if (udp != null) {
            FreedomSecurityUdpClient.ApiResponse res = FreedomSecurityUdpClient.apiProxy(
                    udp.host, udp.port, "POST", path, "", bodyStr, DEFAULT_HANDSHAKE_SECRET, timeoutMs);
            if (res != null && res.status >= 200 && res.status < 500) {
                return res.body;
            }
            return null;
        }
        HttpURLConnection conn = null;
        try {
            conn = (HttpURLConnection) new URL(base + path).openConnection();
            conn.setRequestMethod("POST");
            conn.setConnectTimeout(timeoutMs);
            conn.setReadTimeout(timeoutMs);
            conn.setDoOutput(true);
            conn.setRequestProperty("Content-Type", "application/json; charset=utf-8");
            byte[] bytes = bodyStr.getBytes(StandardCharsets.UTF_8);
            try (OutputStream os = conn.getOutputStream()) {
                os.write(bytes);
                os.flush();
            }
            int code = conn.getResponseCode();
            if (code >= 200 && code < 500) {
                return readHttpBounded(conn, code >= 400, 262_144);
            }
        } catch (Throwable ignored) {
        } finally {
            if (conn != null) conn.disconnect();
        }
        return null;
    }

    private static String readHttpBounded(HttpURLConnection conn, boolean errorStream, int maxChars) throws Exception {
        InputStream is = errorStream ? conn.getErrorStream() : conn.getInputStream();
        if (is == null) return "";
        try (BufferedReader br = new BufferedReader(new InputStreamReader(is, StandardCharsets.UTF_8))) {
            StringBuilder sb = new StringBuilder();
            char[] buf = new char[4096];
            int n;
            while ((n = br.read(buf)) > 0 && sb.length() < maxChars) {
                sb.append(buf, 0, Math.min(n, maxChars - sb.length()));
            }
            return sb.toString();
        }
    }

    /** Maps udp://host:port or http(s)://host:port to the public HTTP Economy/Trade base URL. */
    public static String getPublicHttpBaseUrl(Context ctx) {
        String raw = getRawApiBaseUrl(ctx);
        if (raw.startsWith("udp://")) {
            return "http://" + raw.substring("udp://".length());
        }
        return raw;
    }

    private static JSONObject loadSavedLease(Context appCtx) {
        try {
            String raw = appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                    .getString(KEY_LEASE_JSON, null);
            if (raw != null && !raw.isEmpty()) {
                return new JSONObject(raw);
            }
        } catch (Throwable ignored) {}
        return null;
    }

    private static boolean postJson(String urlStr, JSONObject payload) {
        return postJsonForResponse(urlStr, payload) != null;
    }

    private static String postJsonForResponse(String urlStr, JSONObject payload) {
        HttpURLConnection conn = null;
        try {
            URL url = new URL(urlStr);
            conn = (HttpURLConnection) url.openConnection();
            conn.setRequestMethod("POST");
            conn.setConnectTimeout(CONNECT_TIMEOUT_MS);
            conn.setReadTimeout(READ_TIMEOUT_MS);
            conn.setDoOutput(true);
            conn.setRequestProperty("Content-Type", "application/json; charset=utf-8");
            byte[] bytes = payload.toString().getBytes(StandardCharsets.UTF_8);
            try (OutputStream os = conn.getOutputStream()) {
                os.write(bytes);
                os.flush();
            }
            int code = conn.getResponseCode();
            if (code >= 200 && code < 300) {
                try (BufferedReader br = new BufferedReader(
                        new InputStreamReader(conn.getInputStream(), StandardCharsets.UTF_8))) {
                    StringBuilder sb = new StringBuilder();
                    String line;
                    while ((line = br.readLine()) != null) sb.append(line);
                    return sb.toString();
                }
            }
        } catch (Throwable ignored) {
        } finally {
            if (conn != null) conn.disconnect();
        }
        return null;
    }

    private static String sha256Hex(byte[] data) {
        try {
            byte[] digest = MessageDigest.getInstance("SHA-256").digest(data);
            StringBuilder sb = new StringBuilder(digest.length * 2);
            for (byte b : digest) sb.append(String.format("%02x", b & 0xff));
            return sb.toString();
        } catch (Throwable e) {
            return "";
        }
    }

    private static String sha256Stream(InputStream is) {
        try {
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            byte[] buf = new byte[65536];
            int n;
            while ((n = is.read(buf)) > 0) md.update(buf, 0, n);
            byte[] digest = md.digest();
            StringBuilder sb = new StringBuilder(digest.length * 2);
            for (byte b : digest) sb.append(String.format("%02x", b & 0xff));
            return sb.toString();
        } catch (Throwable e) {
            return "";
        }
    }
}
