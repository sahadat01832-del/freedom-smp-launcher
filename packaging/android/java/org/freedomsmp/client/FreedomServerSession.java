package org.freedomsmp.client;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Single source of truth for per-server sandboxing (`server_id` isolation) and
 * 3-mode auto-detection:
 *   - FREEDOM_SMP: native Freedom SMP backend (`freedom_smp`).
 *   - BRIDGE_PLUGIN: external server with official `FreedomBridge.jar` (`freedom:bridge`).
 *   - EXTERNAL_NO_PLUGIN: external server without plugin (shaders, controls, XYZ,
 *     personal minimap/waypoints, skins & isolated 3D/team voice stay active;
 *     server-dependent features show lock badge + plugin link).
 */
public final class FreedomServerSession {
    public enum Mode {
        FREEDOM_SMP,
        BRIDGE_PLUGIN,
        EXTERNAL_NO_PLUGIN
    }

    public static final String FREEDOM_BRIDGE_URL =
            "https://github.com/sahadat01832-del/freedom-smp-config/releases/download/freedombridge-v1.0.0/FreedomBridge-v1.0.0.jar";

    public static final String[] ALL_FEATURES = {
        "shop", "fair_trade", "pay", "voice_3d", "voice_team",
        "world_map", "map_3d", "map_privacy", "teams", "badges_levels", "custom_skins"
    };

    public static final String[] ALL_COMMANDS = {
        "tpa", "home", "spawn", "back", "warp"
    };

    public static final class BridgeShopItem {
        public final String id;
        public final String key;
        public final String name;
        public final String category;
        public final double buy;
        public final double sell;
        public final int maxStack;

        public BridgeShopItem(String id, String key, String name, String category,
                              double buy, double sell, int maxStack) {
            this.id = id;
            this.key = key;
            this.name = name;
            this.category = category;
            this.buy = Math.max(0.0, buy);
            this.sell = Math.max(0.0, sell);
            this.maxStack = Math.max(1, maxStack);
        }
    }

    public static final class CommandCfg {
        public final boolean enabled;
        public final String template;

        public CommandCfg(boolean enabled, String template) {
            this.enabled = enabled;
            this.template = template != null ? template : "";
        }
    }

    private volatile Mode mode = Mode.FREEDOM_SMP;
    private volatile String serverId = "freedom_smp";
    private volatile String serverAddress = "";
    private volatile String serverName = "Freedom SMP";
    private volatile String bridgeVersion = "";
    private volatile String economySymbol = "c";
    private volatile String economyProvider = "Freedom SMP";
    private volatile boolean isAdmin = false;
    private volatile double bridgeBalance = 0.0;
    private volatile String teamName = "";
    private volatile boolean showLocation = true;
    private volatile boolean joined = false;

    private final Map<String, Boolean> features = Collections.synchronizedMap(new LinkedHashMap<String, Boolean>());
    private final Map<String, CommandCfg> commands = Collections.synchronizedMap(new LinkedHashMap<String, CommandCfg>());
    private volatile List<String> categories = new ArrayList<>();
    private volatile List<BridgeShopItem> shopItems = new ArrayList<>();
    private volatile List<JSONObject> bridgePlayers = new ArrayList<>();
    private volatile List<JSONObject> bridgeMapPlayers = new ArrayList<>();
    private volatile JSONArray bridgeIncomingTrades = new JSONArray();
    private volatile JSONArray bridgeOutgoingTrades = new JSONArray();

    public FreedomServerSession() {
        resetToFreedomDefaults();
    }

    public synchronized void enterServer(String rawAddress, String rawName) {
        String addr = rawAddress != null ? rawAddress.trim() : "";
        String name = (rawName != null && !rawName.trim().isEmpty()) ? rawName.trim() : addr;
        clearTransientState();
        this.serverAddress = addr;
        this.serverName = name.isEmpty() ? "Server" : name;
        this.joined = true;

        if (isFreedomSmpAddress(addr)) {
            resetToFreedomDefaults();
            this.serverAddress = addr;
            this.serverName = "Freedom SMP";
            this.joined = true;
        } else {
            this.mode = Mode.EXTERNAL_NO_PLUGIN;
            this.serverId = computeExternalServerId(addr);
            this.bridgeVersion = "";
            this.economySymbol = "$";
            this.economyProvider = "None";
            this.isAdmin = false;
            this.features.clear();
            // Client-side features stay unlocked on external servers without a plugin.
            for (String f : ALL_FEATURES) {
                boolean local = "voice_3d".equals(f) || "voice_team".equals(f) || "custom_skins".equals(f);
                this.features.put(f, local);
            }
            this.commands.clear();
            for (String c : ALL_COMMANDS) {
                this.commands.put(c, new CommandCfg(false, c));
            }
        }
    }

    public synchronized void leaveServer() {
        clearTransientState();
        this.joined = false;
        this.serverAddress = "";
        this.serverName = "";
        this.mode = Mode.EXTERNAL_NO_PLUGIN;
        this.serverId = "none";
        this.isAdmin = false;
        this.bridgeVersion = "";
    }

    public synchronized void applyBridgeHandshake(JSONObject msg) {
        if (msg == null) return;
        this.mode = Mode.BRIDGE_PLUGIN;
        this.bridgeVersion = msg.optString("bridge_version", "1.0.0");
        String pluginSlug = sanitizeId(msg.optString("server_id", ""));
        String hostHash = shortHostHash(serverAddress);
        // Combine plugin slug + host hash so two hosts can never spoof each other's room/map cache.
        if (isFreedomSmpAddress(serverAddress)) {
            this.serverId = "freedom_smp";
        } else {
            String base = pluginSlug.isEmpty() ? "bridge" : pluginSlug;
            if (base.length() > 28) base = base.substring(0, 28);
            this.serverId = base + "_" + hostHash;
        }
        String nm = msg.optString("server_name", "").trim();
        if (!nm.isEmpty()) this.serverName = nm;
        this.economySymbol = msg.optString("economy_symbol", "$");
        this.economyProvider = msg.optString("economy_provider", "FreedomBridge");
        this.isAdmin = msg.optBoolean("is_admin", false);
        this.bridgeBalance = msg.optDouble("balance", this.bridgeBalance);
        this.teamName = msg.optString("team", this.teamName);
        if (msg.has("show_location")) this.showLocation = msg.optBoolean("show_location", true);

        JSONObject fObj = msg.optJSONObject("features");
        if (fObj != null) {
            this.features.clear();
            for (String f : ALL_FEATURES) {
                this.features.put(f, fObj.optBoolean(f, true));
            }
        }
        JSONObject cObj = msg.optJSONObject("commands");
        if (cObj != null) {
            this.commands.clear();
            for (String c : ALL_COMMANDS) {
                JSONObject ce = cObj.optJSONObject(c);
                if (ce != null) {
                    this.commands.put(c, new CommandCfg(ce.optBoolean("enabled", false), ce.optString("template", c)));
                } else {
                    this.commands.put(c, new CommandCfg(false, c));
                }
            }
        }
        JSONArray cats = msg.optJSONArray("categories");
        List<String> newCats = new ArrayList<>();
        if (cats != null) {
            for (int i = 0; i < cats.length(); i++) {
                String c = cats.optString(i, "").trim();
                if (!c.isEmpty() && !newCats.contains(c)) newCats.add(c);
            }
        }
        this.categories = newCats;

        JSONArray shopArr = msg.optJSONArray("shop");
        List<BridgeShopItem> items = new ArrayList<>();
        if (shopArr != null) {
            for (int i = 0; i < shopArr.length(); i++) {
                JSONObject s = shopArr.optJSONObject(i);
                if (s == null) continue;
                String id = s.optString("id", "").trim();
                String key = s.optString("key", id).trim().toLowerCase(Locale.ROOT);
                if (id.isEmpty()) continue;
                items.add(new BridgeShopItem(
                        id, key,
                        s.optString("name", key),
                        s.optString("cat", "Blocks"),
                        s.optDouble("buy", 0.0),
                        s.optDouble("sell", 0.0),
                        s.optInt("max", 64)));
            }
        }
        this.shopItems = items;
    }

    private void resetToFreedomDefaults() {
        this.mode = Mode.FREEDOM_SMP;
        this.serverId = "freedom_smp";
        this.economySymbol = "c";
        this.economyProvider = "Freedom SMP";
        this.isAdmin = false;
        this.bridgeVersion = "";
        this.features.clear();
        for (String f : ALL_FEATURES) this.features.put(f, Boolean.TRUE);
        this.commands.clear();
        for (String c : ALL_COMMANDS) this.commands.put(c, new CommandCfg(true, c));
    }

    private void clearTransientState() {
        this.bridgeBalance = 0.0;
        this.teamName = "";
        this.showLocation = true;
        this.categories = new ArrayList<>();
        this.shopItems = new ArrayList<>();
        this.bridgePlayers = new ArrayList<>();
        this.bridgeMapPlayers = new ArrayList<>();
        this.bridgeIncomingTrades = new JSONArray();
        this.bridgeOutgoingTrades = new JSONArray();
    }

    public static boolean isFreedomSmpAddress(String rawAddress) {
        if (rawAddress == null) return false;
        String low = rawAddress.trim().toLowerCase(Locale.ROOT);
        if (low.isEmpty()) return false;
        return low.contains("stalling-indication.tun.ply.gg")
                || low.startsWith("192.168.110.90")
                || low.equals("freedom_smp");
    }

    public static String computeExternalServerId(String rawAddress) {
        return "ext_" + shortHostHash(rawAddress);
    }

    private static String shortHostHash(String rawAddress) {
        String norm = rawAddress == null ? "unknown" : rawAddress.trim().toLowerCase(Locale.ROOT);
        if (!norm.contains(":")) norm = norm + ":25565";
        try {
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            byte[] digest = md.digest(norm.getBytes(StandardCharsets.UTF_8));
            StringBuilder sb = new StringBuilder(12);
            for (int i = 0; i < 6; i++) sb.append(String.format(Locale.US, "%02x", digest[i] & 0xFF));
            return sb.toString();
        } catch (Throwable ignored) {
            return Integer.toHexString(norm.hashCode());
        }
    }

    public static String sanitizeId(String raw) {
        if (raw == null) return "";
        String s = raw.trim().toLowerCase(Locale.ROOT).replaceAll("[^a-z0-9_.-]+", "_");
        while (s.startsWith("_")) s = s.substring(1);
        while (s.endsWith("_")) s = s.substring(0, s.length() - 1);
        if (s.length() > 40) s = s.substring(0, 40);
        return s;
    }

    public boolean isFeatureUnlocked(String feature) {
        if (mode == Mode.FREEDOM_SMP) return true;
        Boolean b = features.get(feature);
        return Boolean.TRUE.equals(b);
    }

    public boolean isCommandUnlocked(String cmd) {
        if (mode == Mode.FREEDOM_SMP) return true;
        CommandCfg cfg = commands.get(cmd);
        return cfg != null && cfg.enabled;
    }

    public Mode getMode() { return mode; }
    public String getServerId() { return serverId; }
    public String getServerAddress() { return serverAddress; }
    public String getServerName() { return serverName; }
    public String getBridgeVersion() { return bridgeVersion; }
    public String getEconomySymbol() { return economySymbol; }
    public String getEconomyProvider() { return economyProvider; }
    public boolean isAdmin() { return mode == Mode.BRIDGE_PLUGIN && isAdmin; }
    public boolean isJoined() { return joined; }
    public double getBridgeBalance() { return bridgeBalance; }
    public void setBridgeBalance(double bal) { this.bridgeBalance = bal; }
    public String getTeamName() { return teamName; }
    public void setTeamName(String t) { this.teamName = t != null ? t : ""; }
    public boolean isShowLocation() { return showLocation; }
    public void setShowLocation(boolean show) { this.showLocation = show; }
    public List<String> getCategories() { return categories; }
    public List<BridgeShopItem> getShopItems() { return shopItems; }
    public List<JSONObject> getBridgePlayers() { return bridgePlayers; }
    public void setBridgePlayers(List<JSONObject> list) { this.bridgePlayers = list != null ? list : new ArrayList<JSONObject>(); }
    public List<JSONObject> getBridgeMapPlayers() { return bridgeMapPlayers; }
    public void setBridgeMapPlayers(List<JSONObject> list) { this.bridgeMapPlayers = list != null ? list : new ArrayList<JSONObject>(); }
    public JSONArray getBridgeIncomingTrades() { return bridgeIncomingTrades; }
    public JSONArray getBridgeOutgoingTrades() { return bridgeOutgoingTrades; }
    public void setBridgeTrades(JSONArray inc, JSONArray out) {
        this.bridgeIncomingTrades = inc != null ? inc : new JSONArray();
        this.bridgeOutgoingTrades = out != null ? out : new JSONArray();
    }
    public CommandCfg getCommandCfg(String cmd) { return commands.get(cmd); }
}
