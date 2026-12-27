package org.freedomsmp.client;

import dev.horizon.android.HorizonActivity;
import java.util.ArrayList;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * High-level Java bridge client talking to `FreedomBridge.jar` over Minecraft's
 * chunked `freedom:bridge` plugin messaging channel (zero extra ports).
 */
public final class FreedomBridgeClient {
    public interface Listener {
        void onBridgeHandshake(JSONObject msg);
        void onBridgeResult(String action, boolean ok, String message, double balance, boolean hasBalance);
        void onBridgeMapPrivacy(boolean showLocation, String message);
        void onBridgeMapPlayers(List<JSONObject> players);
        void onBridgeBadgesPlayers(List<JSONObject> players);
        void onBridgeTradeInbox(JSONArray incoming, JSONArray outgoing);
    }

    private final Listener listener;

    public FreedomBridgeClient(Listener listener) {
        this.listener = listener;
    }

    public void pollIncoming() {
        String raw;
        try {
            raw = HorizonActivity.pollBridgeMessages();
        } catch (Throwable ignored) {
            return;
        }
        if (raw == null || raw.length() < 3) return;
        try {
            JSONArray arr = new JSONArray(raw);
            for (int i = 0; i < arr.length(); i++) {
                JSONObject msg = arr.optJSONObject(i);
                if (msg == null) continue;
                dispatch(msg);
            }
        } catch (Throwable ignored) {}
    }

    private void dispatch(JSONObject msg) {
        if (listener == null) return;
        String t = msg.optString("t", "");
        switch (t) {
            case "handshake":
                listener.onBridgeHandshake(msg);
                break;
            case "result":
                boolean hasBal = msg.has("balance");
                listener.onBridgeResult(
                        msg.optString("action", ""),
                        msg.optBoolean("ok", false),
                        msg.optString("message", ""),
                        hasBal ? msg.optDouble("balance", 0.0) : 0.0,
                        hasBal);
                break;
            case "map_privacy":
                listener.onBridgeMapPrivacy(
                        msg.optBoolean("show_location", true),
                        msg.optString("message", ""));
                break;
            case "map_players": {
                JSONArray p = msg.optJSONArray("players");
                List<JSONObject> list = new ArrayList<>();
                if (p != null) {
                    for (int i = 0; i < p.length(); i++) {
                        JSONObject o = p.optJSONObject(i);
                        if (o != null) list.add(o);
                    }
                }
                listener.onBridgeMapPlayers(list);
                break;
            }
            case "badges_players": {
                JSONArray p = msg.optJSONArray("players");
                List<JSONObject> list = new ArrayList<>();
                if (p != null) {
                    for (int i = 0; i < p.length(); i++) {
                        JSONObject o = p.optJSONObject(i);
                        if (o != null) list.add(o);
                    }
                }
                listener.onBridgeBadgesPlayers(list);
                break;
            }
            case "trade_inbox":
                listener.onBridgeTradeInbox(msg.optJSONArray("incoming"), msg.optJSONArray("outgoing"));
                break;
            default:
                break;
        }
    }

    public static void sendRaw(JSONObject o) {
        if (o == null) return;
        try {
            HorizonActivity.sendBridgeJson(o.toString());
        } catch (Throwable ignored) {}
    }

    public static void sendHello() {
        JSONObject o = new JSONObject();
        try { o.put("t", "hello"); } catch (Throwable ignored) {}
        sendRaw(o);
    }

    public static void sendShopBuy(String itemId, int qty) {
        try {
            sendRaw(new JSONObject().put("t", "shop_buy").put("item_id", itemId).put("qty", qty));
        } catch (Throwable ignored) {}
    }

    public static void sendShopSell(String itemId, int qty) {
        try {
            sendRaw(new JSONObject().put("t", "shop_sell").put("item_id", itemId).put("qty", qty));
        } catch (Throwable ignored) {}
    }

    public static void sendSellHand() {
        try { sendRaw(new JSONObject().put("t", "shop_sell_hand")); } catch (Throwable ignored) {}
    }

    public static void sendPay(String toUser, double amount) {
        try {
            sendRaw(new JSONObject().put("t", "pay").put("to", toUser).put("amount", amount));
        } catch (Throwable ignored) {}
    }

    public static void sendTradeSend(String buyer, String itemKey, int qty, double price) {
        try {
            sendRaw(new JSONObject().put("t", "trade_send")
                    .put("buyer", buyer).put("item_key", itemKey).put("qty", qty).put("price", price));
        } catch (Throwable ignored) {}
    }

    public static void sendTradeInbox() {
        try { sendRaw(new JSONObject().put("t", "trade_inbox")); } catch (Throwable ignored) {}
    }

    public static void sendTradeRespond(String tradeId, String action) {
        try {
            sendRaw(new JSONObject().put("t", "trade_respond").put("trade_id", tradeId).put("action", action));
        } catch (Throwable ignored) {}
    }

    public static void sendQuickCmd(String name, String arg) {
        try {
            JSONObject o = new JSONObject().put("t", "cmd").put("name", name);
            if (arg != null && !arg.isEmpty()) o.put("arg", arg);
            sendRaw(o);
        } catch (Throwable ignored) {}
    }

    public static void sendMapPrivacy(boolean showLocation) {
        try {
            sendRaw(new JSONObject().put("t", "map_privacy").put("show_location", showLocation));
        } catch (Throwable ignored) {}
    }

    public static void requestMapPlayers() {
        try { sendRaw(new JSONObject().put("t", "map_players")); } catch (Throwable ignored) {}
    }

    public static void sendTeamJoin(String team) {
        try { sendRaw(new JSONObject().put("t", "team_action").put("action", "join").put("team", team)); } catch (Throwable ignored) {}
    }

    public static void sendTeamLeave() {
        try { sendRaw(new JSONObject().put("t", "team_action").put("action", "leave")); } catch (Throwable ignored) {}
    }

    public static void requestBadgesPlayers() {
        try { sendRaw(new JSONObject().put("t", "badges_players")); } catch (Throwable ignored) {}
    }

    public static void sendAdminToggle(String kind, String key, boolean value) {
        try {
            sendRaw(new JSONObject().put("t", "admin_toggle").put("kind", kind).put("key", key).put("value", value));
        } catch (Throwable ignored) {}
    }

    public static void sendAdminShopAddHand(String name, String category, double buy, double sell) {
        try {
            sendRaw(new JSONObject().put("t", "admin_shop_add_hand")
                    .put("name", name).put("cat", category).put("buy", buy).put("sell", sell));
        } catch (Throwable ignored) {}
    }

    public static void sendAdminShopUpdate(String id, String name, String category, double buy, double sell) {
        try {
            sendRaw(new JSONObject().put("t", "admin_shop_update")
                    .put("id", id).put("name", name).put("cat", category).put("buy", buy).put("sell", sell));
        } catch (Throwable ignored) {}
    }

    public static void sendAdminShopRemove(String id) {
        try {
            sendRaw(new JSONObject().put("t", "admin_shop_remove").put("id", id));
        } catch (Throwable ignored) {}
    }

    public static void sendAdminReload() {
        try { sendRaw(new JSONObject().put("t", "admin_reload")); } catch (Throwable ignored) {}
    }
}
