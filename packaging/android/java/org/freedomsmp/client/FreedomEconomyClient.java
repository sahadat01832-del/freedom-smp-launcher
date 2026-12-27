package org.freedomsmp.client;

import android.content.Context;
import java.net.URLEncoder;
import java.util.ArrayList;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Dedicated client for Freedom SMP Economy, 112-Item Shop, Pay, Online Players + Live Ping,
 * and Atomic P2P Trade (90s expiry, up to 3 counter-offer rounds).
 * Routes transparently over signed chunked FSMP UDP OP_API_PROXY (0x07) when configured
 * with a `udp://` Playit tunnel, or direct HTTP when on LAN. Strictly runs off the UI thread.
 */
public final class FreedomEconomyClient {
    private static final int TIMEOUT_MS = 5000;

    public static final String[] CATEGORIES = {
        "All",
        "Blocks & Building",
        "Wood & Nature",
        "Food & Farming",
        "Minerals & Ores",
        "Tools & Gear",
        "Combat & Potions",
        "Redstone & Tech",
        "Utility & Rare"
    };

    public static final class CatalogItem {
        public final int id;
        public final String itemKey;
        public final String name;
        public final String category;
        public final int qty;
        public final long price;
        public final long sellPrice;
        public final long unitBuy;
        public final long unitSell;

        public CatalogItem(int id, String itemKey, String name, String category, int qty, long price, long sellPrice) {
            this(id, itemKey, name, category, qty, price, sellPrice,
                    price > 0L ? Math.max(1L, Math.round((double) price / Math.max(1, qty))) : 0L,
                    sellPrice > 0L ? Math.max(1L, Math.round((double) sellPrice / Math.max(1, qty))) : 0L);
        }

        public CatalogItem(int id, String itemKey, String name, String category, int qty,
                           long price, long sellPrice, long unitBuy, long unitSell) {
            this.id = id;
            this.itemKey = itemKey;
            this.name = name;
            this.category = category;
            this.qty = qty;
            this.price = price;
            this.sellPrice = sellPrice;
            this.unitBuy = unitBuy;
            this.unitSell = unitSell;
        }
    }

    public static final class OnlineEntry {
        public final String username;
        public final String team;
        public final int pingMs;
        public final String dimension;
        public final boolean online;

        public OnlineEntry(String username, String team, int pingMs, String dimension, boolean online) {
            this.username = username;
            this.team = team;
            this.pingMs = pingMs;
            this.dimension = dimension;
            this.online = online;
        }
    }

    public static final class TradeItem {
        public final String itemKey;
        public final String name;
        public final int qty;

        public TradeItem(String itemKey, String name, int qty) {
            this.itemKey = itemKey;
            this.name = name;
            this.qty = qty;
        }
    }

    public static final class TradeOffer {
        public final String id;
        public final String seller;
        public final String buyer;
        public final long price;
        public final int round;
        public final String turnUser;
        public final String status;
        public final long expiresAt;
        public final List<TradeItem> items;

        public TradeOffer(String id, String seller, String buyer, long price, int round,
                          String turnUser, String status, long expiresAt, List<TradeItem> items) {
            this.id = id;
            this.seller = seller;
            this.buyer = buyer;
            this.price = price;
            this.round = round;
            this.turnUser = turnUser;
            this.status = status;
            this.expiresAt = expiresAt;
            this.items = items;
        }

        public String summary() {
            StringBuilder sb = new StringBuilder();
            for (int i = 0; i < items.size(); i++) {
                TradeItem it = items.get(i);
                if (i > 0) sb.append(", ");
                sb.append(it.name).append(" x").append(it.qty);
            }
            return sb.toString();
        }
    }

    public static final class ApiResult {
        public final boolean ok;
        public final String message;
        public final long balance;
        public final JSONObject raw;

        public ApiResult(boolean ok, String message, long balance, JSONObject raw) {
            this.ok = ok;
            this.message = message != null ? message : "";
            this.balance = balance;
            this.raw = raw;
        }
    }

    public static final class TpaRequest {
        public final String tpaId;
        public final String requester;
        public final String target;
        public final String mode; // "tpa" | "tpahere"
        public final long expiresInSecs;
        public TpaRequest(String tpaId, String requester, String target, String mode, long expiresInSecs) {
            this.tpaId = tpaId; this.requester = requester; this.target = target;
            this.mode = mode; this.expiresInSecs = expiresInSecs;
        }
    }

    public static final class ServerLiveStatus {
        public final boolean online;
        public final int pingMs;
        public final int playersOnline;
        public final int maxPlayers;
        public final long uptimeSecs;
        public final float tps;
        public final boolean homeEnabled;
        public final boolean sethomeEnabled;
        public final boolean spawnEnabled;
        public final boolean backEnabled;

        public ServerLiveStatus(boolean online, int pingMs, int playersOnline, int maxPlayers, long uptimeSecs, float tps) {
            this(online, pingMs, playersOnline, maxPlayers, uptimeSecs, tps, true, true, true, true);
        }

        public ServerLiveStatus(
                boolean online, int pingMs, int playersOnline, int maxPlayers, long uptimeSecs, float tps,
                boolean homeEnabled, boolean sethomeEnabled, boolean spawnEnabled, boolean backEnabled) {
            this.online = online;
            this.pingMs = pingMs;
            this.playersOnline = playersOnline;
            this.maxPlayers = maxPlayers;
            this.uptimeSecs = uptimeSecs;
            this.tps = tps;
            this.homeEnabled = homeEnabled;
            this.sethomeEnabled = sethomeEnabled;
            this.spawnEnabled = spawnEnabled;
            this.backEnabled = backEnabled;
        }
    }

    private static boolean optWarpFlag(JSONObject obj, String topKey, String nestedKey, boolean fallback) {
        if (obj.has(topKey)) return obj.optBoolean(topKey, fallback);
        JSONObject features = obj.optJSONObject("features");
        if (features != null && features.has(topKey)) return features.optBoolean(topKey, fallback);
        if (features != null && features.has(nestedKey)) return features.optBoolean(nestedKey, fallback);
        JSONObject warps = obj.optJSONObject("warps");
        if (warps != null && warps.has(nestedKey)) return warps.optBoolean(nestedKey, fallback);
        JSONObject cmds = obj.optJSONObject("commands");
        if (cmds != null) {
            JSONObject c = cmds.optJSONObject(nestedKey);
            if (c != null && c.has("enabled")) return c.optBoolean("enabled", fallback);
            if (cmds.has(nestedKey) && !(cmds.opt(nestedKey) instanceof JSONObject)) {
                return cmds.optBoolean(nestedKey, fallback);
            }
        }
        return fallback;
    }

    /** Calls GET /api/features/status via the active UDP OP_API_PROXY or HTTP LAN transport. */
    public static ServerLiveStatus fetchServerStatus(Context ctx) {
        long t0 = android.os.SystemClock.elapsedRealtime();
        try {
            String raw = FreedomSecurityManager.apiGet(ctx, "/api/features/status", 4000);
            int rtt = (int) Math.max(1L, android.os.SystemClock.elapsedRealtime() - t0);
            if (raw == null || raw.isEmpty()) return new ServerLiveStatus(false, -1, 0, 50, 0L, 0f);
            JSONObject obj = new JSONObject(raw);
            boolean homeOn = optWarpFlag(obj, "smp_home_enabled", "home", true);
            boolean sethomeOn = optWarpFlag(obj, "smp_sethome_enabled", "sethome", homeOn);
            boolean spawnOn = optWarpFlag(obj, "smp_spawn_enabled", "spawn", true);
            boolean backOn = optWarpFlag(obj, "smp_back_enabled", "back", true);
            return new ServerLiveStatus(
                    obj.optBoolean("online", false),
                    rtt,
                    Math.max(0, obj.optInt("players_online", 0)),
                    Math.max(1, obj.optInt("max_players", 50)),
                    Math.max(0L, obj.optLong("uptime_secs", 0L)),
                    (float) obj.optDouble("tps", 20.0),
                    homeOn, sethomeOn, spawnOn, backOn);
        } catch (Throwable ignored) {
            return new ServerLiveStatus(false, -1, 0, 50, 0L, 0f);
        }
    }

    public static ApiResult sendTpa(Context ctx, String requester, String target, String mode) {
        try {
            JSONObject req = baseAuthPayload(ctx, requester);
            req.put("requester", requester != null ? requester : "");
            req.put("target", target != null ? target : "");
            req.put("mode", "tpahere".equalsIgnoreCase(mode) ? "tpahere" : "tpa");
            return parseApiResult(FreedomSecurityManager.apiPost(ctx, "/api/features/tpa/send", req, TIMEOUT_MS));
        } catch (Throwable t) {
            return new ApiResult(false, "Network error", -1L, null);
        }
    }

    public static List<TpaRequest> fetchTpaInbox(Context ctx, String username) {
        List<TpaRequest> out = new ArrayList<>();
        if (username == null || username.trim().isEmpty()) return out;
        try {
            String u = URLEncoder.encode(username.trim(), "UTF-8");
            String d = URLEncoder.encode(FreedomSecurityManager.computeDeviceHash(ctx), "UTF-8");
            String t = URLEncoder.encode(FreedomSecurityManager.getSessionToken(ctx), "UTF-8");
            String path = "/api/features/tpa/inbox?username=" + u + "&device_hash=" + d;
            if (!t.isEmpty()) path += "&session_token=" + t;
            String body = FreedomSecurityManager.apiGet(ctx, path, TIMEOUT_MS);
            if (body == null || body.isEmpty()) return out;
            JSONObject obj = new JSONObject(body);
            JSONArray arr = obj.optJSONArray("incoming");
            if (arr != null) {
                for (int i = 0; i < arr.length(); i++) {
                    JSONObject o = arr.optJSONObject(i);
                    if (o == null) continue;
                    out.add(new TpaRequest(
                            o.optString("tpa_id", ""),
                            o.optString("requester", ""),
                            o.optString("target", ""),
                            o.optString("mode", "tpa"),
                            o.optLong("expires_in_secs", 0L)));
                }
            }
        } catch (Throwable ignored) {}
        return out;
    }

    public static ApiResult respondTpa(Context ctx, String tpaId, String username, String action) {
        try {
            JSONObject req = baseAuthPayload(ctx, username);
            req.put("tpa_id", tpaId != null ? tpaId : "");
            req.put("action", action != null ? action : "deny");
            return parseApiResult(FreedomSecurityManager.apiPost(ctx, "/api/features/tpa/respond", req, TIMEOUT_MS));
        } catch (Throwable t) {
            return new ApiResult(false, "Network error", -1L, null);
        }
    }

    public static final class InboxResult {
        public final boolean ok;
        public final List<TradeOffer> incoming;
        public final List<TradeOffer> outgoing;

        public InboxResult(boolean ok, List<TradeOffer> incoming, List<TradeOffer> outgoing) {
            this.ok = ok;
            this.incoming = incoming;
            this.outgoing = outgoing;
        }
    }

    private static volatile List<CatalogItem> sCachedCatalog = new ArrayList<>();
    private static volatile long sCatalogFetchedAtMs = 0L;

    private FreedomEconomyClient() {}

    public static List<CatalogItem> getCachedCatalog() {
        return sCachedCatalog;
    }

    public static boolean isCatalogFresh() {
        return !sCachedCatalog.isEmpty() && (System.currentTimeMillis() - sCatalogFetchedAtMs) < 120_000L;
    }

    public static List<CatalogItem> fetchCatalog(Context ctx, boolean forceRefresh) {
        long now = System.currentTimeMillis();
        if (!forceRefresh && !sCachedCatalog.isEmpty() && (now - sCatalogFetchedAtMs) < 120_000L) {
            return sCachedCatalog;
        }
        String body = FreedomSecurityManager.apiGet(ctx, "/api/economy/catalog", 4500);
        if (body == null || body.isEmpty()) return sCachedCatalog;
        try {
            JSONObject obj = new JSONObject(body);
            JSONArray arr = obj.optJSONArray("items");
            if (arr != null) {
                List<CatalogItem> list = new ArrayList<>(arr.length());
                for (int i = 0; i < arr.length(); i++) {
                    JSONObject it = arr.optJSONObject(i);
                    if (it == null || !it.optBoolean("enabled", true)) continue;
                    int pQty = Math.max(1, it.optInt("qty", 1));
                    long pBuy = Math.max(0L, it.optLong("price", 0L));
                    long pSell = Math.max(0L, it.optLong("sell_price", 0L));
                    long uBuy = it.has("unit_buy") ? Math.max(0L, it.optLong("unit_buy", 0L))
                            : (pBuy > 0L ? Math.max(1L, Math.round((double) pBuy / pQty)) : 0L);
                    long uSell = it.has("unit_sell") ? Math.max(0L, it.optLong("unit_sell", 0L))
                            : (pSell > 0L ? Math.max(1L, Math.round((double) pSell / pQty)) : 0L);
                    list.add(new CatalogItem(
                            it.optInt("id", i + 1),
                            it.optString("item_key", ""),
                            it.optString("name", it.optString("item_key", "Item")),
                            it.optString("category", "Blocks"),
                            pQty, pBuy, pSell, uBuy, uSell));
                }
                sCachedCatalog = list;
                sCatalogFetchedAtMs = now;
            }
        } catch (Throwable ignored) {}
        return sCachedCatalog;
    }

    public static long fetchBalance(Context ctx, String username) {
        try {
            JSONObject req = baseAuthPayload(ctx, username);
            String resp = FreedomSecurityManager.apiPost(ctx, "/api/economy/balance", req, TIMEOUT_MS);
            if (resp != null && !resp.isEmpty()) {
                return new JSONObject(resp).optLong("balance", 0L);
            }
        } catch (Throwable ignored) {}
        return -1L;
    }

    public static void clearCache() {
        sCachedCatalog = new ArrayList<>();
        sCatalogFetchedAtMs = 0L;
    }

    public static ApiResult buyItem(Context ctx, String username, int itemId, int qty) {
        try {
            JSONObject req = baseAuthPayload(ctx, username);
            req.put("item_id", itemId);
            req.put("qty", Math.max(1, Math.min(2304, qty)));
            return parseApiResult(FreedomSecurityManager.apiPost(ctx, "/api/economy/buy", req, TIMEOUT_MS));
        } catch (Throwable t) {
            return new ApiResult(false, "Network error", -1L, null);
        }
    }

    public static ApiResult sellItem(Context ctx, String username, int itemId, int qty) {
        try {
            JSONObject req = baseAuthPayload(ctx, username);
            req.put("item_id", itemId);
            req.put("qty", Math.max(1, Math.min(2304, qty)));
            return parseApiResult(FreedomSecurityManager.apiPost(ctx, "/api/economy/sell", req, TIMEOUT_MS));
        } catch (Throwable t) {
            return new ApiResult(false, "Network error", -1L, null);
        }
    }

    public static ApiResult sellHand(Context ctx, String username, String itemKey, int qty) {
        try {
            JSONObject req = baseAuthPayload(ctx, username);
            req.put("item_key", itemKey != null ? itemKey : "");
            req.put("qty", Math.max(1, Math.min(64, qty)));
            return parseApiResult(FreedomSecurityManager.apiPost(ctx, "/api/economy/sell-hand", req, TIMEOUT_MS));
        } catch (Throwable t) {
            return new ApiResult(false, "Network error", -1L, null);
        }
    }

    public static ApiResult payPlayer(Context ctx, String fromUser, String toUser, long amount) {
        try {
            JSONObject req = baseAuthPayload(ctx, fromUser);
            req.put("from", fromUser);
            req.put("to", toUser);
            req.put("amount", amount);
            return parseApiResult(FreedomSecurityManager.apiPost(ctx, "/api/economy/pay", req, TIMEOUT_MS));
        } catch (Throwable t) {
            return new ApiResult(false, "Network error", -1L, null);
        }
    }

    public static List<OnlineEntry> fetchOnlinePlayers(Context ctx) {
        List<OnlineEntry> out = new ArrayList<>();
        String body = FreedomSecurityManager.apiGet(ctx, "/api/economy/online", TIMEOUT_MS);
        if (body == null || body.isEmpty()) return out;
        try {
            JSONObject obj = new JSONObject(body);
            JSONArray arr = obj.optJSONArray("players");
            if (arr != null) {
                for (int i = 0; i < arr.length(); i++) {
                    JSONObject p = arr.optJSONObject(i);
                    if (p == null) continue;
                    String u = p.optString("username", "").trim();
                    if (u.isEmpty()) continue;
                    out.add(new OnlineEntry(
                            u,
                            p.optString("team", ""),
                            p.optInt("ping_ms", -1),
                            p.optString("dimension", "Overworld"),
                            p.optBoolean("online", true)));
                }
            }
        } catch (Throwable ignored) {}
        return out;
    }

    public static ApiResult sendTradeOffer(Context ctx, String seller, String buyer, JSONArray items, long price) {
        try {
            JSONObject req = baseAuthPayload(ctx, seller);
            req.put("seller", seller);
            req.put("buyer", buyer);
            req.put("items", items);
            req.put("price", price);
            return parseApiResult(FreedomSecurityManager.apiPost(ctx, "/api/economy/trade/send", req, TIMEOUT_MS));
        } catch (Throwable t) {
            return new ApiResult(false, "Network error", -1L, null);
        }
    }

    public static InboxResult fetchTradeInbox(Context ctx, String username) {
        List<TradeOffer> incoming = new ArrayList<>();
        List<TradeOffer> outgoing = new ArrayList<>();
        try {
            String u = URLEncoder.encode(username != null ? username : "", "UTF-8");
            String d = URLEncoder.encode(FreedomSecurityManager.computeDeviceHash(ctx), "UTF-8");
            String t = URLEncoder.encode(FreedomSecurityManager.getSessionToken(ctx), "UTF-8");
            String path = "/api/economy/trade/inbox?username=" + u + "&device_hash=" + d;
            if (!t.isEmpty()) path += "&session_token=" + t;
            String body = FreedomSecurityManager.apiGet(ctx, path, TIMEOUT_MS);
            if (body == null || body.isEmpty()) return new InboxResult(false, incoming, outgoing);
            JSONObject obj = new JSONObject(body);
            parseOffers(obj.optJSONArray("incoming"), incoming);
            parseOffers(obj.optJSONArray("outgoing"), outgoing);
            return new InboxResult(obj.optBoolean("ok", true), incoming, outgoing);
        } catch (Throwable ignored) {
            return new InboxResult(false, incoming, outgoing);
        }
    }

    public static ApiResult respondTrade(Context ctx, String tradeId, String username, String action, long counterPrice) {
        try {
            JSONObject req = baseAuthPayload(ctx, username);
            req.put("trade_id", tradeId);
            req.put("action", action);
            if (counterPrice > 0L) req.put("counter_price", counterPrice);
            return parseApiResult(FreedomSecurityManager.apiPost(ctx, "/api/economy/trade/respond", req, TIMEOUT_MS));
        } catch (Throwable t) {
            return new ApiResult(false, "Network error", -1L, null);
        }
    }

    private static void parseOffers(JSONArray arr, List<TradeOffer> dst) {
        if (arr == null) return;
        for (int i = 0; i < arr.length(); i++) {
            JSONObject o = arr.optJSONObject(i);
            if (o == null) continue;
            List<TradeItem> items = new ArrayList<>();
            JSONArray ia = o.optJSONArray("items");
            if (ia != null) {
                for (int j = 0; j < ia.length(); j++) {
                    JSONObject it = ia.optJSONObject(j);
                    if (it == null) continue;
                    String key = it.optString("item_key", "");
                    items.add(new TradeItem(key, it.optString("name", key), Math.max(1, it.optInt("qty", 1))));
                }
            }
            dst.add(new TradeOffer(
                    o.optString("trade_id", o.optString("id", "")),
                    o.optString("seller", ""),
                    o.optString("buyer", ""),
                    o.optLong("price", 0L),
                    o.optInt("round", 0),
                    o.optString("turn_user", ""),
                    o.optString("status", "PENDING"),
                    o.optLong("expires_at", 0L),
                    items));
        }
    }

    private static JSONObject baseAuthPayload(Context ctx, String username) throws Exception {
        JSONObject req = new JSONObject();
        req.put("username", username != null ? username : "");
        req.put("device_hash", FreedomSecurityManager.computeDeviceHash(ctx));
        String tok = FreedomSecurityManager.getSessionToken(ctx);
        if (tok != null && !tok.isEmpty()) req.put("session_token", tok);
        return req;
    }

    private static ApiResult parseApiResult(String body) {
        if (body == null || body.isEmpty()) {
            return new ApiResult(false, "Server unreachable", -1L, null);
        }
        try {
            JSONObject obj = new JSONObject(body);
            boolean ok = obj.optBoolean("ok", false);
            String msg = obj.optString("message", obj.optString("error", ok ? "Done!" : "Request failed"));
            long bal = obj.has("balance") ? obj.optLong("balance", -1L)
                    : (obj.has("balance_after") ? obj.optLong("balance_after", -1L)
                    : (obj.has("buyer_balance") ? obj.optLong("buyer_balance", -1L) : -1L));
            return new ApiResult(ok, msg, bal, obj);
        } catch (Throwable t) {
            return new ApiResult(false, "Invalid response", -1L, null);
        }
    }

}
