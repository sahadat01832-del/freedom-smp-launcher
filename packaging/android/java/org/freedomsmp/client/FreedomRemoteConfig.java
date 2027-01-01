package org.freedomsmp.client;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;
import dev.horizon.android.BuildConfig;
import java.io.BufferedReader;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStreamReader;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;
import org.pumpkinvoice.app.VoicePrefs;

/**
 * 2-Tier Fallback Remote Config Loader for Freedom SMP:
 *   1. Primary URL (BuildConfig.PRIMARY_CONFIG_URL) — Freedom SMP server endpoint (3s timeout)
 *   2. Backup URL (BuildConfig.BACKUP_GITHUB_CONFIG_URL) — GitHub Pages mirror (5s timeout)
 *   3. Local Cache — Last cached config.json in SharedPreferences
 *
 * Preserves all remote controls: server IP updates, auto-add servers, voice relay host/port,
 * forced min_supported_version_code updates, maintenance banner, and announcements.
 */
public final class FreedomRemoteConfig {
    private static final String PREFS_NAME = "freedom_remote_config_prefs";
    private static final String KEY_CACHED_JSON = "cached_config_json";
    private static final String KEY_CACHED_AT_MS = "cached_at_ms";
    private static final String SHARED_FILE_NAME = "freedom_remote_config.json";

    private static final int PRIMARY_TIMEOUT_MS = 3000;
    private static final int BACKUP_TIMEOUT_MS = 5000;

    public static final String DEFAULT_SERVER_NAME = "Freedom SMP";
    public static final String DEFAULT_SERVER_HOST = "stalling-indication.tun.ply.gg";
    public static final int DEFAULT_SERVER_PORT = 39519;
    public static final String DEFAULT_VOICE_HOST = "stalling-malaria.tun.ply.gg";
    public static final int DEFAULT_VOICE_PORT = 47740;
    public static final String DEFAULT_SECURITY_UDP_HOST = "lotion-withstand.tun.ply.gg";
    public static final int DEFAULT_SECURITY_UDP_PORT = 55722;
    public static final String DEFAULT_SECURITY_API_URL =
            "udp://" + DEFAULT_SECURITY_UDP_HOST + ":" + DEFAULT_SECURITY_UDP_PORT;

    public interface Callback {
        void onLoaded(Config config);
    }

    public static final class ServerItem {
        public final String id;
        public final String name;
        public final String host;
        public final int port;
        public final boolean autoJoin;
        public final boolean pinned;

        public ServerItem(String id, String name, String host, int port, boolean autoJoin, boolean pinned) {
            this.id = id;
            this.name = name;
            this.host = host;
            this.port = port;
            this.autoJoin = autoJoin;
            this.pinned = pinned;
        }

        public String address() {
            return port > 0 && port != 25565 ? (host + ":" + port) : host;
        }
    }

    public static final class Config {
        public final int schemaVersion;
        public final int latestVersionCode;
        public final String latestVersionName;
        public final int minSupportedVersionCode;
        public final String apkDownloadUrl;
        public final String apkSha256;
        public final String updateChangelog;
        public final boolean maintenance;
        public final String maintenanceMessage;
        public final String announcement;
        public final String voiceHost;
        public final int voicePort;
        public final List<ServerItem> servers;
        public final String rawServersJson;
        public final String source; // "primary", "backup_github", "local_cache", "builtin_default"
        public final String securityApiUrl;
        public final String securityUdpHost;
        public final int securityUdpPort;
        public final String appealContact;
        public final boolean killSwitch;
        public final String killSwitchMessage;
        public final boolean forceUpdate;

        public Config(
                int schemaVersion,
                int latestVersionCode,
                String latestVersionName,
                int minSupportedVersionCode,
                String apkDownloadUrl,
                String apkSha256,
                String updateChangelog,
                boolean maintenance,
                String maintenanceMessage,
                String announcement,
                String voiceHost,
                int voicePort,
                List<ServerItem> servers,
                String rawServersJson,
                String source,
                String securityApiUrl,
                String securityUdpHost,
                int securityUdpPort,
                String appealContact,
                boolean killSwitch,
                String killSwitchMessage,
                boolean forceUpdate) {
            this.schemaVersion = schemaVersion;
            this.latestVersionCode = latestVersionCode;
            this.latestVersionName = latestVersionName;
            this.minSupportedVersionCode = minSupportedVersionCode;
            this.apkDownloadUrl = apkDownloadUrl;
            this.apkSha256 = apkSha256 != null ? apkSha256.trim().toLowerCase(java.util.Locale.ROOT) : "";
            this.updateChangelog = updateChangelog;
            this.maintenance = maintenance;
            this.maintenanceMessage = maintenanceMessage;
            this.announcement = announcement;
            this.voiceHost = voiceHost;
            this.voicePort = voicePort;
            this.servers = servers;
            this.rawServersJson = rawServersJson;
            this.source = source;
            this.securityApiUrl = securityApiUrl != null ? securityApiUrl : "";
            this.securityUdpHost = securityUdpHost != null ? securityUdpHost : "";
            this.securityUdpPort = securityUdpPort;
            this.appealContact = appealContact != null ? appealContact : "";
            this.killSwitch = killSwitch;
            this.killSwitchMessage = (killSwitchMessage != null && !killSwitchMessage.trim().isEmpty())
                    ? killSwitchMessage.trim()
                    : "This Freedom SMP version is disabled. Please update to the latest version.";
            this.forceUpdate = forceUpdate;
        }

        public boolean hasSecurityUdpEndpoint() {
            return securityUdpHost != null && !securityUdpHost.isEmpty()
                    && securityUdpPort > 0 && securityUdpPort <= 65535;
        }

        public boolean isForcedUpdateRequired(int currentVersionCode) {
            if (killSwitch) return true;
            if (minSupportedVersionCode > currentVersionCode) return true;
            return forceUpdate && latestVersionCode > currentVersionCode;
        }

        public boolean isOptionalUpdateAvailable(int currentVersionCode) {
            return latestVersionCode > currentVersionCode;
        }

        public String primaryServerName() {
            ServerItem primary = primaryServer();
            return primary != null ? primary.name : DEFAULT_SERVER_NAME;
        }

        public String primaryServerAddress() {
            ServerItem primary = primaryServer();
            return primary != null ? primary.address() : (DEFAULT_SERVER_HOST + ":" + DEFAULT_SERVER_PORT);
        }

        public ServerItem primaryServer() {
            for (ServerItem s : servers) {
                if (s.pinned || s.autoJoin) return s;
            }
            return servers.isEmpty() ? null : servers.get(0);
        }
    }

    public static void fetchAsync(final Context ctx, final Callback callback) {
        final Context appCtx = ctx.getApplicationContext();
        final Handler mainHandler = new Handler(Looper.getMainLooper());
        new Thread(new Runnable() {
            @Override
            public void run() {
                final Config cfg = fetchBlocking(appCtx);
                mainHandler.post(new Runnable() {
                    @Override
                    public void run() {
                        callback.onLoaded(cfg);
                    }
                });
            }
        }, "FreedomRemoteConfig").start();
    }

    public static Config fetchBlocking(Context ctx) {
        String primaryUrl = BuildConfig.PRIMARY_CONFIG_URL;
        String backupUrl = BuildConfig.BACKUP_GITHUB_CONFIG_URL;

        // Tier 1: Primary Freedom SMP server endpoint (3s timeout)
        if (primaryUrl != null && !primaryUrl.trim().isEmpty()) {
            String json = httpGet(primaryUrl.trim(), PRIMARY_TIMEOUT_MS);
            Config parsed = tryParse(json, "primary");
            if (parsed != null) {
                saveCache(ctx, json);
                applyVoiceOverrides(ctx, parsed);
                return parsed;
            }
        }

        // Tier 2: Backup GitHub Pages URL (5s timeout)
        if (backupUrl != null && !backupUrl.trim().isEmpty()) {
            String json = httpGet(backupUrl.trim(), BACKUP_TIMEOUT_MS);
            Config parsed = tryParse(json, "backup_github");
            if (parsed != null) {
                saveCache(ctx, json);
                applyVoiceOverrides(ctx, parsed);
                return parsed;
            }
        }

        // Tier 3: Last cached config.json in SharedPreferences
        SharedPreferences sp = ctx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        String cached = sp.getString(KEY_CACHED_JSON, null);
        Config parsedCache = tryParse(cached, "local_cache");
        if (parsedCache != null) {
            writeSharedFile(ctx, cached);
            applyVoiceOverrides(ctx, parsedCache);
            return parsedCache;
        }

        // Built-in default if never online before
        Config fallback = buildDefault();
        applyVoiceOverrides(ctx, fallback);
        return fallback;
    }

    private static String httpGet(String urlStr, int timeoutMs) {
        HttpURLConnection conn = null;
        try {
            URL url = new URL(urlStr);
            conn = (HttpURLConnection) url.openConnection();
            conn.setRequestMethod("GET");
            conn.setConnectTimeout(timeoutMs);
            conn.setReadTimeout(timeoutMs);
            conn.setInstanceFollowRedirects(true);
            conn.setUseCaches(false);
            conn.setRequestProperty("Accept", "application/json");
            conn.setRequestProperty("User-Agent", "FreedomSMP-Launcher/" + BuildConfig.VERSION_NAME);
            int code = conn.getResponseCode();
            if (code < 200 || code >= 300) {
                return null;
            }
            StringBuilder sb = new StringBuilder();
            try (BufferedReader br = new BufferedReader(
                    new InputStreamReader(conn.getInputStream(), StandardCharsets.UTF_8))) {
                String line;
                while ((line = br.readLine()) != null) {
                    sb.append(line).append('\n');
                }
            }
            return sb.toString().trim();
        } catch (Throwable ignored) {
            return null;
        } finally {
            if (conn != null) {
                try { conn.disconnect(); } catch (Throwable ignored) {}
            }
        }
    }

    private static Config tryParse(String rawJson, String source) {
        if (rawJson == null || rawJson.trim().isEmpty()) return null;
        try {
            JSONObject obj = new JSONObject(rawJson);
            int schemaVersion = obj.optInt("schema_version", 1);
            int latestCode = obj.optInt("latest_version_code", BuildConfig.VERSION_CODE);
            String latestName = obj.optString("latest_version_name", BuildConfig.VERSION_NAME);
            int minCode = obj.optInt("min_supported_version_code", 1);
            String defaultReleaseUrl = "https://github.com/" + BuildConfig.GITHUB_UPDATE_REPO + "/releases/latest";
            String apkUrl = obj.optString("direct_apk_url", obj.optString("apk_download_url", defaultReleaseUrl)).trim();
            String apkSha256 = obj.optString("apk_sha256", "").trim().toLowerCase(java.util.Locale.ROOT);
            if (!isDeviceArm64()) {
                String v7Url = obj.optString("direct_apk_armv7_url", "").trim();
                String v7Sha = obj.optString("apk_armv7_sha256", "").trim().toLowerCase(java.util.Locale.ROOT);
                boolean validV7Url = v7Url.startsWith("https://") && v7Url.toLowerCase(java.util.Locale.ROOT).contains(".apk");
                boolean validV7Sha = v7Sha.matches("[0-9a-f]{64}");
                if (validV7Url && validV7Sha) {
                    apkUrl = v7Url;
                    apkSha256 = v7Sha;
                } else {
                    // Fail closed on 32-bit devices: never silently serve arm64 APK or skip SHA check.
                    apkUrl = defaultReleaseUrl;
                    apkSha256 = "";
                }
            }
            if (apkUrl.isEmpty() || !apkUrl.startsWith("https://")) apkUrl = defaultReleaseUrl;
            if (!apkSha256.matches("[0-9a-f]{64}")) apkSha256 = "";
            String changelog = obj.optString("update_changelog", "New Freedom SMP update available.");
            boolean maintenance = obj.optBoolean("maintenance", obj.optBoolean("maintenance_mode", false));
            String securityUdpHost = obj.optString("security_udp_host", "").trim();
            int securityUdpPort = obj.optInt("security_udp_port", 0);
            if (securityUdpPort <= 0 || securityUdpPort > 65535) securityUdpPort = 0;
            String securityApiUrl = obj.optString("security_api_url", "").trim();
            if (!securityUdpHost.isEmpty() && securityUdpPort > 0) {
                securityApiUrl = "udp://" + securityUdpHost + ":" + securityUdpPort;
            } else if (securityApiUrl.isEmpty()) {
                securityApiUrl = DEFAULT_SECURITY_API_URL;
            }
            String appealContact = obj.optString("appeal_contact", "Join Freedom SMP Discord for appeal").trim();
            boolean killSwitch = obj.optBoolean("kill_switch", false);
            String killSwitchMessage = obj.optString("kill_switch_message", "").trim();
            boolean forceUpdate = obj.optBoolean("force_update", false);
            String maintMsg = obj.optString("maintenance_message",
                    "Freedom SMP is currently under maintenance. Please try again soon.");
            String announcement = obj.optString("announcement", "").trim();
            String voiceHost = obj.optString("voice_host", DEFAULT_VOICE_HOST).trim();
            if (voiceHost.isEmpty()) voiceHost = DEFAULT_VOICE_HOST;
            int voicePort = obj.optInt("voice_port", DEFAULT_VOICE_PORT);
            if (voicePort <= 0 || voicePort > 65535) voicePort = DEFAULT_VOICE_PORT;

            List<ServerItem> servers = new ArrayList<>();
            JSONArray arr = obj.optJSONArray("servers");
            if (arr != null) {
                for (int i = 0; i < arr.length(); i++) {
                    JSONObject s = arr.optJSONObject(i);
                    if (s == null) continue;
                    String host = s.optString("host", "").trim();
                    if (host.isEmpty()) continue;
                    String id = s.optString("id", "server-" + i);
                    String name = s.optString("name", DEFAULT_SERVER_NAME).trim();
                    if (name.isEmpty()) name = DEFAULT_SERVER_NAME;
                    int port = s.optInt("port", 25565);
                    boolean autoJoin = s.optBoolean("auto_join", i == 0);
                    boolean pinned = s.optBoolean("pinned", i == 0);
                    servers.add(new ServerItem(id, name, host, port, autoJoin, pinned));
                }
            }
            if (servers.isEmpty()) {
                servers.add(new ServerItem("freedom-smp-main", DEFAULT_SERVER_NAME,
                        DEFAULT_SERVER_HOST, DEFAULT_SERVER_PORT, true, true));
            }
            String rawServersJson = serializeServers(servers);
            return new Config(
                    schemaVersion, latestCode, latestName, minCode,
                    apkUrl, apkSha256, changelog, maintenance, maintMsg, announcement,
                    voiceHost, voicePort, servers, rawServersJson, source,
                    securityApiUrl, securityUdpHost, securityUdpPort, appealContact,
                    killSwitch, killSwitchMessage, forceUpdate);
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static Config buildDefault() {
        List<ServerItem> servers = new ArrayList<>();
        servers.add(new ServerItem("freedom-smp-main", DEFAULT_SERVER_NAME,
                DEFAULT_SERVER_HOST, DEFAULT_SERVER_PORT, true, true));
        return new Config(
                1,
                BuildConfig.VERSION_CODE,
                BuildConfig.VERSION_NAME,
                1,
                "https://github.com/" + BuildConfig.GITHUB_UPDATE_REPO + "/releases/latest",
                "",
                "Freedom SMP Official Launcher",
                false,
                "",
                "",
                DEFAULT_VOICE_HOST,
                DEFAULT_VOICE_PORT,
                servers,
                serializeServers(servers),
                "builtin_default",
                DEFAULT_SECURITY_API_URL,
                DEFAULT_SECURITY_UDP_HOST,
                DEFAULT_SECURITY_UDP_PORT,
                "Join Freedom SMP Discord for appeal",
                false,
                "",
                false);
    }

    private static String serializeServers(List<ServerItem> servers) {
        JSONArray arr = new JSONArray();
        for (ServerItem s : servers) {
            try {
                JSONObject o = new JSONObject();
                o.put("id", s.id);
                o.put("name", s.name);
                o.put("host", s.host);
                o.put("port", s.port);
                o.put("address", s.address());
                o.put("auto_join", s.autoJoin);
                o.put("pinned", s.pinned);
                arr.put(o);
            } catch (Throwable ignored) {}
        }
        return arr.toString();
    }

    private static void saveCache(Context ctx, String rawJson) {
        try {
            ctx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                    .edit()
                    .putString(KEY_CACHED_JSON, rawJson)
                    .putLong(KEY_CACHED_AT_MS, System.currentTimeMillis())
                    .apply();
            writeSharedFile(ctx, rawJson);
        } catch (Throwable ignored) {}
    }

    private static void writeSharedFile(Context ctx, String rawJson) {
        try {
            File f = new File(ctx.getFilesDir(), SHARED_FILE_NAME);
            try (FileOutputStream fos = new FileOutputStream(f)) {
                fos.write(rawJson.getBytes(StandardCharsets.UTF_8));
            }
        } catch (Throwable ignored) {}
    }

    private static boolean isDeviceArm64() {
        try {
            String[] abis = android.os.Build.SUPPORTED_ABIS;
            if (abis != null) {
                for (String abi : abis) {
                    if ("arm64-v8a".equalsIgnoreCase(abi)) return true;
                }
                return abis.length == 0;
            }
        } catch (Throwable ignored) {}
        return true;
    }

    private static void applyVoiceOverrides(Context ctx, Config cfg) {
        try {
            VoicePrefs vp = new VoicePrefs(ctx);
            if (cfg.voiceHost != null && !cfg.voiceHost.isEmpty()) {
                vp.setHost(cfg.voiceHost);
            }
            if (cfg.voicePort > 0 && cfg.voicePort <= 65535) {
                vp.setPort(cfg.voicePort);
            }
        } catch (Throwable ignored) {}
    }
}
