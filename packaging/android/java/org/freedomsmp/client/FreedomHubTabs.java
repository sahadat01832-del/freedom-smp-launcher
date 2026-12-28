package org.freedomsmp.client;

import android.app.Activity;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Handler;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.EditText;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;
import java.io.File;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * AAA Dark-Obsidian UI Renderer for Freedom SMP Floating Bar:
 * - Pro 112-Item Shop (8 categories, Search, Low->High/High->Low, Buy/Sell toggle, x1/x8/x16/x64, Pay)
 * - Fair P2P Trade (Live 36-slot in-game inventory grid, buyer picker, counter-offer up to 3 rounds, 90s TTL)
 * - Realtime Online Players + Live Color-Coded Ping & Quick Actions (Mute / Pay / Trade)
 */
public final class FreedomHubTabs {
    private static final int COL_CARD = 0xFF0F1724;
    private static final int COL_CARD_SEL = 0xFF172A3C;
    private static final int COL_BORDER = 0xFF1E3048;
    private static final int COL_GOLD = 0xFF2DD4BF;
    private static final int COL_GOLD_BRIGHT = 0xFF5EEAD4;
    private static final int COL_CYAN = 0xFF60A5FA;
    private static final int COL_EMERALD = 0xFF34D399;
    private static final int COL_ROSE = 0xFFFB7185;
    private static final int COL_TEXT = 0xFFF8FAFC;
    private static final int COL_MUTED = 0xFF94A3B8;

    // Real Minecraft pixel-art item/block icon cache (nearest-neighbour, zero network).
    private static final Map<String, Bitmap> ITEM_ICON_CACHE =
            new LinkedHashMap<String, Bitmap>(64, 0.75f, true) {
                @Override protected boolean removeEldestEntry(Map.Entry<String, Bitmap> eldest) {
                    return size() > 160;
                }
            };
    // Negative cache: avoids repeated disk lookups for items without a texture on every redraw.
    private static final java.util.Set<String> ITEM_ICON_MISSING =
            java.util.Collections.newSetFromMap(new java.util.HashMap<String, Boolean>());

    /** Frees icon bitmaps under memory pressure (called from FloatingMenu.onTrimMemory). */
    public static void clearIconCache() {
        ITEM_ICON_CACHE.clear();
        ITEM_ICON_MISSING.clear();
    }

    private static String itemTextureStem(String key) {
        String k = key == null ? "" : key.trim().toLowerCase(Locale.ROOT);
        if (k.startsWith("minecraft:")) k = k.substring("minecraft:".length());
        int cut = k.indexOf('[');
        if (cut >= 0) k = k.substring(0, cut);
        cut = k.indexOf('{');
        if (cut >= 0) k = k.substring(0, cut);
        if (k.equals("grass_block")) return "grass_block_side";
        if (k.equals("crafting_table")) return "crafting_table_front";
        if (k.equals("furnace") || k.equals("blast_furnace") || k.equals("smoker")
                || k.equals("carved_pumpkin") || k.equals("jack_o_lantern")) return k + "_front";
        if (k.endsWith("_log") || k.endsWith("_wood") || k.endsWith("_stem")) return k + "_side";
        return k;
    }

    private static Bitmap loadItemBitmap(Activity activity, String key) {
        String stem = itemTextureStem(key);
        if (stem.isEmpty() || ITEM_ICON_MISSING.contains(stem)) return null;
        Bitmap cached = ITEM_ICON_CACHE.get(stem);
        if (cached != null && !cached.isRecycled()) return cached;
        try {
            File root = new File(activity.getFilesDir(), ".local/horizon-client/26.3/assets/minecraft/textures");
            File f = new File(root, "item/" + stem + ".png");
            if (!f.isFile()) f = new File(root, "block/" + stem + ".png");
            if (!f.isFile()) {
                ITEM_ICON_MISSING.add(stem);
                return null;
            }
            BitmapFactory.Options opts = new BitmapFactory.Options();
            opts.inScaled = false;
            opts.inDither = false;
            opts.inPreferredConfig = Bitmap.Config.ARGB_8888;
            Bitmap raw = BitmapFactory.decodeFile(f.getAbsolutePath(), opts);
            if (raw == null) {
                ITEM_ICON_MISSING.add(stem);
                return null;
            }
            Bitmap scaled = Bitmap.createScaledBitmap(raw, 32, 32, false);
            if (scaled != raw) raw.recycle();
            ITEM_ICON_CACHE.put(stem, scaled);
            return scaled;
        } catch (Throwable ignored) {
            ITEM_ICON_MISSING.add(stem);
            return null;
        }
    }

    private static View makeItemIcon(Activity a, String itemKey, String category) {
        Bitmap bmp = loadItemBitmap(a, itemKey);
        if (bmp == null) return makeCategoryBadge(a, category);
        ImageView iv = new ImageView(a);
        iv.setImageBitmap(bmp);
        iv.setScaleType(ImageView.ScaleType.FIT_CENTER);
        iv.setPadding(dp(a, 2), dp(a, 2), dp(a, 2), dp(a, 2));
        iv.setBackground(null);
        return iv;
    }

    public interface Host {
        void onRequestFocusable(boolean focusable);
        void onJumpToPay(String targetUser);
        void onJumpToTrade(String targetUser);
        void onRefreshActiveTab();
        void onTradeBadgeChanged(int incomingCount);
        String getInventoryJson();
    }

    public interface TpaBadgeHost {
        void onTpaBadgeChanged(int incomingCount);
    }

    public static final class InvSlot {
        public final int slot;
        public final String key;
        public final String name;
        public final int count;

        public InvSlot(int slot, String key, String name, int count) {
            this.slot = slot;
            this.key = key;
            this.name = name;
            this.count = count;
        }
    }

    public static final class State {
        public String shopCategory = "All";
        public String shopSearch = "";
        public boolean shopSortAsc = true;
        public String shopMode = "buy"; // "buy" | "sell" | "pay"
        public String shopSubTab = "shop"; // "shop" | "trade"
        public String voiceSubTab = "voice"; // "voice" | "team"
        public int shopQtyMult = 1; // 1 | 8 | 16 | 64
        public long economyBalance = 0L;
        public String payTarget = "";
        public String tradeBuyer = "";
        public String tradeSubTab = "send"; // "send" | "inbox"
        public final Map<String, InvSlot> selectedTradeItems = new LinkedHashMap<>();
        public final Map<String, Integer> selectedTradeQty = new LinkedHashMap<>();
        public List<FreedomEconomyClient.OnlineEntry> onlinePlayers = new ArrayList<>();
        public List<FreedomEconomyClient.TradeOffer> incomingTrades = new ArrayList<>();
        public List<FreedomEconomyClient.TradeOffer> outgoingTrades = new ArrayList<>();
        public List<FreedomEconomyClient.TpaRequest> incomingTpa = new ArrayList<>();
        public boolean busy = false;
        public volatile boolean catalogSyncing = false;
        public volatile long catalogSyncStartedMs = 0L;
        public boolean catalogFetchFailed = false;
        public long lastCatalogAutoFetchMs = 0L;
        public boolean tradeInvRetryScheduled = false;
        // Live server warp feature flags (updated from /api/features/status).
        public boolean homeEnabled = true;
        public boolean sethomeEnabled = true;
        public boolean spawnEnabled = true;
        public boolean backEnabled = true;
        public long lastStatusFetchMs = 0L;
    }

    private FreedomHubTabs() {}

    public static List<InvSlot> parseInventory(String json) {
        List<InvSlot> out = new ArrayList<>();
        if (json == null || json.isEmpty()) return out;
        try {
            JSONArray arr = new JSONArray(json);
            for (int i = 0; i < arr.length(); i++) {
                JSONObject o = arr.optJSONObject(i);
                if (o == null) continue;
                int count = o.optInt("count", 0);
                if (count <= 0) continue;
                String key = o.optString("key", "").trim();
                if (key.isEmpty()) continue;
                out.add(new InvSlot(
                        o.optInt("slot", i),
                        key,
                        o.optString("name", key),
                        count));
            }
        } catch (Throwable ignored) {}
        return out;
    }

    public static void refreshEconomyDataAsync(
            final Activity activity,
            final String username,
            final State st,
            final ExecutorService exec,
            final Handler ui,
            final Host host,
            final boolean forceCatalog) {
        exec.execute(new Runnable() {
            @Override public void run() {
                try {
                    long now = System.currentTimeMillis();
                    if (forceCatalog || (now - st.lastStatusFetchMs) >= 15_000L) {
                        FreedomEconomyClient.ServerLiveStatus srv = FreedomEconomyClient.fetchServerStatus(activity);
                        if (srv != null && srv.online) {
                            st.homeEnabled = srv.homeEnabled;
                            st.sethomeEnabled = srv.sethomeEnabled;
                            st.spawnEnabled = srv.spawnEnabled;
                            st.backEnabled = srv.backEnabled;
                            st.lastStatusFetchMs = now;
                        }
                    }
                    // Keep Smart Shop catalog fetch completely decoupled from Pay / Balance / Trade.
                    if (forceCatalog || FreedomEconomyClient.getCachedCatalog().isEmpty()) {
                        st.catalogSyncing = true;
                        st.catalogSyncStartedMs = now;
                        List<FreedomEconomyClient.CatalogItem> loaded = FreedomEconomyClient.fetchCatalog(activity, forceCatalog);
                        st.catalogSyncing = false;
                        st.catalogFetchFailed = (loaded == null || loaded.isEmpty());
                    }
                    long bal = FreedomEconomyClient.fetchBalance(activity, username);
                    if (bal >= 0L) st.economyBalance = bal;
                    List<FreedomEconomyClient.OnlineEntry> online = FreedomEconomyClient.fetchOnlinePlayers(activity);
                    if (online != null) st.onlinePlayers = online;
                    FreedomEconomyClient.InboxResult inbox = FreedomEconomyClient.fetchTradeInbox(activity, username);
                    if (inbox.ok) {
                        st.incomingTrades = inbox.incoming;
                        st.outgoingTrades = inbox.outgoing;
                    }
                    List<FreedomEconomyClient.TpaRequest> tpaIn = FreedomEconomyClient.fetchTpaInbox(activity, username);
                    st.incomingTpa = tpaIn;
                    final int inc = st.incomingTrades.size();
                    final int tpaCnt = st.incomingTpa.size();
                    ui.post(new Runnable() {
                        @Override public void run() {
                            if (activity.isFinishing() || activity.isDestroyed()) return;
                            host.onTradeBadgeChanged(inc);
                            if (host instanceof TpaBadgeHost) {
                                ((TpaBadgeHost) host).onTpaBadgeChanged(tpaCnt);
                            }
                            host.onRefreshActiveTab();
                        }
                    });
                } catch (Throwable ignored) {
                    st.catalogSyncing = false;
                }
            }
        });
    }

    // ==================== SMART SHOP v2.5 (UNIFIED MODE A + MODE B) ====================
    public static final class ShopCard {
        public final boolean isBridge;
        public final int nativeId;
        public final String bridgeId;
        public final String itemKey;
        public final String name;
        public final String category;
        public final double unitBuy;
        public final double unitSell;
        public final int maxStack;

        public ShopCard(boolean isBridge, int nativeId, String bridgeId, String itemKey,
                        String name, String category, double unitBuy, double unitSell, int maxStack) {
            this.isBridge = isBridge;
            this.nativeId = nativeId;
            this.bridgeId = bridgeId;
            this.itemKey = itemKey;
            this.name = name;
            this.category = category;
            this.unitBuy = Math.max(0.0, unitBuy);
            this.unitSell = Math.max(0.0, unitSell);
            this.maxStack = Math.max(1, maxStack);
        }
    }

    private static String fmtShopMoney(double val, String sym) {
        String s = (sym == null || sym.isEmpty()) ? "c" : sym;
        String num = (Math.abs(val - Math.rint(val)) < 0.005)
                ? String.valueOf(Math.round(val))
                : String.format(Locale.US, "%.2f", val);
        return "c".equals(s) ? (num + "c") : (s + num);
    }

    private static int countHeldInInventory(List<InvSlot> inv, String itemKey) {
        if (inv == null || itemKey == null || itemKey.isEmpty()) return 0;
        String target = itemKey.toLowerCase(Locale.ROOT).replace("minecraft:", "");
        int total = 0;
        for (InvSlot sl : inv) {
            if (sl == null || sl.key == null) continue;
            if (sl.key.toLowerCase(Locale.ROOT).replace("minecraft:", "").equals(target)) {
                total += sl.count;
            }
        }
        return total;
    }

    private static void showSmartQtySheet(
            final Activity activity,
            final ShopCard card,
            final FreedomServerSession session,
            final String username,
            final State st,
            final ExecutorService exec,
            final Handler ui,
            final Host host,
            final Runnable rerender) {
        final boolean bridge = card.isBridge;
        final String sym = (bridge && session != null) ? session.getEconomySymbol() : "c";
        final double bal = (bridge && session != null) ? session.getBridgeBalance() : st.economyBalance;
        final int invHave = countHeldInInventory(parseInventory(host.getInventoryJson()), card.itemKey);
        final int[] qtyRef = {Math.min(card.maxStack, 1)};

        LinearLayout sheet = new LinearLayout(activity);
        sheet.setOrientation(LinearLayout.VERTICAL);
        sheet.setPadding(dp(activity, 16), dp(activity, 14), dp(activity, 16), dp(activity, 14));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xFF0E131D);
        bg.setCornerRadius(dp(activity, 14));
        bg.setStroke(dp(activity, 1), 0xFF334155);
        sheet.setBackground(bg);

        LinearLayout hdr = makeRow(activity, 0);
        View icon = makeItemIcon(activity, card.itemKey, card.category);
        LinearLayout.LayoutParams ilp = new LinearLayout.LayoutParams(dp(activity, 34), dp(activity, 34));
        ilp.rightMargin = dp(activity, 10);
        hdr.addView(icon, ilp);
        LinearLayout titleCol = new LinearLayout(activity);
        titleCol.setOrientation(LinearLayout.VERTICAL);
        TextView title = makeInfo(activity, card.name, COL_TEXT);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextSize(14f);
        TextView sub = makeInfo(activity, card.category + "  •  1x Buy " + fmtShopMoney(card.unitBuy, sym)
                + " | Sell " + fmtShopMoney(card.unitSell, sym) + "  •  In bag: " + invHave, COL_MUTED);
        sub.setTextSize(10f);
        titleCol.addView(title);
        titleCol.addView(sub);
        hdr.addView(titleCol, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        sheet.addView(hdr);

        final TextView summary = makeInfo(activity, "", COL_GOLD_BRIGHT);
        summary.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        summary.setTextSize(12f);
        summary.setGravity(Gravity.CENTER);
        summary.setPadding(0, dp(activity, 10), 0, dp(activity, 8));
        sheet.addView(summary);

        final android.app.AlertDialog dlg = new android.app.AlertDialog.Builder(activity)
                .setView(sheet).setCancelable(true).create();

        final Button buyBtn = makePillBtn(activity, "BUY", COL_EMERALD, null);
        final Button sellBtn = makePillBtn(activity, "SELL", COL_GOLD, null);
        final Runnable refreshSheet = new Runnable() {
            @Override public void run() {
                int q = Math.max(1, Math.min(2304, qtyRef[0]));
                qtyRef[0] = q;
                double bTot = card.unitBuy * q;
                double sTot = card.unitSell * q;
                summary.setText(q + "× " + card.name + "  •  Buy: " + fmtShopMoney(bTot, sym)
                        + "  |  Sell: " + fmtShopMoney(sTot, sym));
                buyBtn.setEnabled(card.unitBuy > 0.0);
                buyBtn.setAlpha(card.unitBuy > 0.0 ? 1f : 0.4f);
                buyBtn.setText(card.unitBuy > 0.0 ? ("BUY " + fmtShopMoney(bTot, sym)) : "SELL ONLY");
                sellBtn.setEnabled(card.unitSell > 0.0);
                sellBtn.setAlpha(card.unitSell > 0.0 ? 1f : 0.4f);
                sellBtn.setText(card.unitSell > 0.0 ? ("SELL +" + fmtShopMoney(sTot, sym)) : "BUY ONLY");
            }
        };

        // Quick pills: 1x | 16x | 32x | 64x | Max + - / + stepper
        LinearLayout pills = makeRow(activity, 4);
        int[] presets = {1, 16, 32, 64};
        for (final int pq : presets) {
            Button pb = makeSmallBtn(activity, pq + "x", COL_CARD, new View.OnClickListener() {
                @Override public void onClick(View v) { qtyRef[0] = pq; refreshSheet.run(); }
            });
            pills.addView(pb, weightLp(activity, 1f));
        }
        Button maxBtn = makeSmallBtn(activity, "Max", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                int afford = (card.unitBuy > 0.0) ? (int) Math.floor(bal / card.unitBuy) : 0;
                int maxQ = Math.max(invHave, Math.min(card.maxStack, afford));
                qtyRef[0] = Math.max(1, Math.min(2304, maxQ > 0 ? maxQ : card.maxStack));
                refreshSheet.run();
            }
        });
        pills.addView(maxBtn, weightLp(activity, 1f));
        sheet.addView(pills);

        LinearLayout stepper = makeRow(activity, 6);
        stepper.addView(makeSmallBtn(activity, "−1", COL_BORDER, new View.OnClickListener() {
            @Override public void onClick(View v) { qtyRef[0] = Math.max(1, qtyRef[0] - 1); refreshSheet.run(); }
        }), weightLp(activity, 1f));
        stepper.addView(makeSmallBtn(activity, "+1", COL_BORDER, new View.OnClickListener() {
            @Override public void onClick(View v) { qtyRef[0] = Math.min(2304, qtyRef[0] + 1); refreshSheet.run(); }
        }), weightLp(activity, 1f));
        sheet.addView(stepper);

        LinearLayout actions = makeRow(activity, 10);
        buyBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (card.unitBuy <= 0.0) return;
                final int q = qtyRef[0];
                dlg.dismiss();
                if (bridge) {
                    FreedomBridgeClient.sendShopBuy(card.bridgeId, q);
                    Toast.makeText(activity, "Buying " + q + "× " + card.name + "...", Toast.LENGTH_SHORT).show();
                } else {
                    st.busy = true;
                    exec.execute(new Runnable() {
                        @Override public void run() {
                            final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.buyItem(activity, username, card.nativeId, q);
                            if (res.balance >= 0L) st.economyBalance = res.balance;
                            ui.post(new Runnable() {
                                @Override public void run() {
                                    st.busy = false;
                                    if (activity.isFinishing() || activity.isDestroyed()) return;
                                    Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                                    rerender.run();
                                }
                            });
                        }
                    });
                }
            }
        });
        sellBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (card.unitSell <= 0.0) return;
                final int q = qtyRef[0];
                dlg.dismiss();
                if (bridge) {
                    FreedomBridgeClient.sendShopSell(card.bridgeId, q);
                    Toast.makeText(activity, "Selling " + q + "× " + card.name + "...", Toast.LENGTH_SHORT).show();
                } else {
                    st.busy = true;
                    exec.execute(new Runnable() {
                        @Override public void run() {
                            final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.sellItem(activity, username, card.nativeId, q);
                            if (res.balance >= 0L) st.economyBalance = res.balance;
                            ui.post(new Runnable() {
                                @Override public void run() {
                                    st.busy = false;
                                    if (activity.isFinishing() || activity.isDestroyed()) return;
                                    Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                                    rerender.run();
                                }
                            });
                        }
                    });
                }
            }
        });
        actions.addView(buyBtn, weightLp(activity, 1f));
        actions.addView(sellBtn, weightLp(activity, 1f));
        sheet.addView(actions);

        refreshSheet.run();
        if (dlg.getWindow() != null) dlg.getWindow().setBackgroundDrawableResource(android.R.color.transparent);
        dlg.show();
    }

    public static void renderShopTab(
            final Activity activity,
            final LinearLayout container,
            final String username,
            final State st,
            final ExecutorService exec,
            final Handler ui,
            final Host host) {
        renderShopTab(activity, container, username, st, exec, ui, host, null);
    }

    public static void renderShopTab(
            final Activity activity,
            final LinearLayout container,
            final String username,
            final State st,
            final ExecutorService exec,
            final Handler ui,
            final Host host,
            final FreedomServerSession session) {
        container.removeAllViews();
        final boolean isBridge = session != null && session.getMode() == FreedomServerSession.Mode.BRIDGE_PLUGIN;
        final String sym = isBridge ? session.getEconomySymbol() : "c";
        final double displayBal = isBridge ? session.getBridgeBalance() : st.economyBalance;
        final Runnable rerender = new Runnable() {
            @Override public void run() {
                renderShopTab(activity, container, username, st, exec, ui, host, session);
            }
        };

        // Top Bar: Balance Pill + Sell Hand + Refresh
        LinearLayout top = makeRow(activity, 2);
        TextView balPill = new TextView(activity);
        balPill.setText("💰 " + fmtShopMoney(displayBal, sym));
        balPill.setTextColor(COL_GOLD_BRIGHT);
        balPill.setTextSize(12f);
        balPill.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        balPill.setPadding(dp(activity, 10), dp(activity, 6), dp(activity, 10), dp(activity, 6));
        GradientDrawable bpBg = new GradientDrawable();
        bpBg.setColor(COL_CARD);
        bpBg.setCornerRadius(dp(activity, 10));
        bpBg.setStroke(dp(activity, 1), 0x882DD4BF);
        balPill.setBackground(bpBg);
        top.addView(balPill, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        top.addView(makeSmallBtn(activity, "Sell Hand", COL_GOLD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (isBridge) {
                    FreedomBridgeClient.sendSellHand();
                    Toast.makeText(activity, "Selling held item...", Toast.LENGTH_SHORT).show();
                    return;
                }
                List<InvSlot> inv = parseInventory(host.getInventoryJson());
                int selSlot = 0;
                try { selSlot = dev.horizon.android.HorizonActivity.readSelectedHotbarSlot(); } catch (Throwable ignored) {}
                InvSlot held = null;
                for (InvSlot sl : inv) {
                    if (sl != null && sl.slot == selSlot) { held = sl; break; }
                }
                if (held == null || held.count <= 0) {
                    Toast.makeText(activity, "Hold an item in your hand first", Toast.LENGTH_SHORT).show();
                    return;
                }
                final InvSlot fHeld = held;
                exec.execute(new Runnable() {
                    @Override public void run() {
                        final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.sellHand(
                                activity, username, fHeld.key, fHeld.count);
                        if (res.balance >= 0L) st.economyBalance = res.balance;
                        ui.post(new Runnable() {
                            @Override public void run() {
                                if (activity.isFinishing() || activity.isDestroyed()) return;
                                Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                                rerender.run();
                            }
                        });
                    }
                });
            }
        }));
        top.addView(makeSmallBtn(activity, "↻", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (isBridge) {
                    FreedomBridgeClient.sendHello();
                    Toast.makeText(activity, "Syncing server shop.yml...", Toast.LENGTH_SHORT).show();
                } else {
                    refreshEconomyDataAsync(activity, username, st, exec, ui, host, true);
                    Toast.makeText(activity, "Syncing Smart Shop...", Toast.LENGTH_SHORT).show();
                }
            }
        }));
        container.addView(top);

        // Mode Switcher: SHOP | PAY
        LinearLayout modeRow = makeRow(activity, 4);
        boolean payMode = "pay".equals(st.shopMode);
        modeRow.addView(makePillBtn(activity, "Catalog", !payMode ? COL_EMERALD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) { st.shopMode = "buy"; rerender.run(); }
        }), weightLp(activity, 1f));
        modeRow.addView(makePillBtn(activity, "Pay Player", payMode ? COL_CYAN : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (isBridge && !session.isFeatureUnlocked("pay")) {
                    FreedomLockDialog.show(activity, "Pay Player", true);
                    return;
                }
                st.shopMode = "pay";
                rerender.run();
            }
        }), weightLp(activity, 1f));
        container.addView(modeRow);

        if (payMode) {
            renderPayPanel(activity, container, username, st, exec, ui, host);
            return;
        }

        // Instant Search + Sort
        LinearLayout searchRow = makeRow(activity, 4);
        final EditText searchBox = makeInput(activity, "Search items...", InputType.TYPE_CLASS_TEXT, host);
        if (!st.shopSearch.isEmpty()) searchBox.setText(st.shopSearch);
        searchBox.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
            @Override public void afterTextChanged(Editable s) {
                st.shopSearch = s != null ? s.toString().trim() : "";
            }
        });
        searchRow.addView(searchBox, weightLp(activity, 1.6f));
        searchRow.addView(makeSmallBtn(activity, "Go", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                st.shopSearch = searchBox.getText().toString().trim();
                rerender.run();
            }
        }));
        searchRow.addView(makeSmallBtn(activity, st.shopSortAsc ? "↑$" : "↓$", COL_BORDER, new View.OnClickListener() {
            @Override public void onClick(View v) {
                st.shopSortAsc = !st.shopSortAsc;
                rerender.run();
            }
        }));
        container.addView(searchRow);

        // Unified Catalog Items + Dynamic Category Tabs
        List<ShopCard> allCards = new ArrayList<>();
        List<String> catList = new ArrayList<>();
        catList.add("All");
        if (isBridge) {
            for (String c : session.getCategories()) if (!catList.contains(c)) catList.add(c);
            for (FreedomServerSession.BridgeShopItem b : session.getShopItems()) {
                if (!catList.contains(b.category)) catList.add(b.category);
                allCards.add(new ShopCard(true, 0, b.id, b.key, b.name, b.category, b.buy, b.sell, b.maxStack));
            }
        } else {
            List<FreedomEconomyClient.CatalogItem> source = FreedomEconomyClient.getCachedCatalog();
            if (source.isEmpty()) {
                long now = System.currentTimeMillis();
                // Explicit 8s watchdog so "Syncing Smart Shop..." never gets stuck forever.
                if (st.catalogSyncing && (now - st.catalogSyncStartedMs) >= 8_000L) {
                    st.catalogSyncing = false;
                    st.catalogFetchFailed = true;
                }
                if (st.catalogSyncing) {
                    container.addView(makeInfo(activity, "Syncing Smart Shop catalog... You can still use Pay Player.", COL_MUTED));
                    container.addView(makePillBtn(activity, "Pay Player Now", COL_CYAN, new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            st.shopMode = "pay";
                            rerender.run();
                        }
                    }), fullLp(activity, 4));
                } else if (!st.catalogFetchFailed && (now - st.lastCatalogAutoFetchMs) >= 15_000L) {
                    st.lastCatalogAutoFetchMs = now;
                    st.catalogSyncing = true;
                    st.catalogSyncStartedMs = now;
                    container.addView(makeInfo(activity, "Syncing Smart Shop catalog... You can still use Pay Player.", COL_MUTED));
                    container.addView(makePillBtn(activity, "Pay Player Now", COL_CYAN, new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            st.shopMode = "pay";
                            rerender.run();
                        }
                    }), fullLp(activity, 4));
                    final long reqStarted = now;
                    ui.postDelayed(new Runnable() {
                        @Override public void run() {
                            if (st.catalogSyncing && st.catalogSyncStartedMs == reqStarted
                                    && FreedomEconomyClient.getCachedCatalog().isEmpty()) {
                                st.catalogSyncing = false;
                                st.catalogFetchFailed = true;
                                if (!activity.isFinishing() && !activity.isDestroyed()) {
                                    host.onRefreshActiveTab();
                                }
                            }
                        }
                    }, 8_000L);
                    exec.execute(new Runnable() {
                        @Override public void run() {
                            try {
                                List<FreedomEconomyClient.CatalogItem> loaded = FreedomEconomyClient.fetchCatalog(activity, true);
                                st.catalogFetchFailed = (loaded == null || loaded.isEmpty());
                            } finally {
                                if (st.catalogSyncStartedMs == reqStarted) {
                                    st.catalogSyncing = false;
                                }
                            }
                            ui.post(new Runnable() {
                                @Override public void run() {
                                    if (!activity.isFinishing() && !activity.isDestroyed()) host.onRefreshActiveTab();
                                }
                            });
                        }
                    });
                } else {
                    container.addView(makeInfo(activity, "Shop catalog timed out or offline. Tap Retry, or use Pay Player anytime.", COL_MUTED));
                    LinearLayout actions = makeRow(activity, 4);
                    actions.addView(makePillBtn(activity, "↻ Retry Shop", COL_CYAN, new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            st.catalogFetchFailed = false;
                            st.catalogSyncing = false;
                            st.lastCatalogAutoFetchMs = 0L;
                            refreshEconomyDataAsync(activity, username, st, exec, ui, host, true);
                            rerender.run();
                        }
                    }), weightLp(activity, 1f));
                    actions.addView(makePillBtn(activity, "Pay Player", COL_EMERALD, new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            st.shopMode = "pay";
                            rerender.run();
                        }
                    }), weightLp(activity, 1f));
                    container.addView(actions);
                }
                return;
            }
            for (FreedomEconomyClient.CatalogItem it : source) {
                if (!catList.contains(it.category)) catList.add(it.category);
                allCards.add(new ShopCard(false, it.id, "", it.itemKey, it.name, it.category,
                        it.unitBuy, it.unitSell, 64));
            }
        }

        HorizontalScrollView catScroll = new HorizontalScrollView(activity);
        catScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout catRow = new LinearLayout(activity);
        catRow.setOrientation(LinearLayout.HORIZONTAL);
        for (final String cat : catList) {
            boolean sel = cat.equalsIgnoreCase(st.shopCategory);
            catRow.addView(makeSmallBtn(activity, cat, sel ? COL_GOLD : COL_CARD, new View.OnClickListener() {
                @Override public void onClick(View v) { st.shopCategory = cat; rerender.run(); }
            }));
        }
        catScroll.addView(catRow);
        container.addView(catScroll, fullLp(activity, 4));

        String qLow = st.shopSearch.toLowerCase(Locale.ROOT);
        List<ShopCard> filtered = new ArrayList<>();
        for (ShopCard c : allCards) {
            if (!"All".equalsIgnoreCase(st.shopCategory) && !c.category.equalsIgnoreCase(st.shopCategory)) continue;
            if (!qLow.isEmpty() && !c.name.toLowerCase(Locale.ROOT).contains(qLow)
                    && !c.itemKey.toLowerCase(Locale.ROOT).contains(qLow)) continue;
            filtered.add(c);
        }
        final boolean asc = st.shopSortAsc;
        Collections.sort(filtered, new Comparator<ShopCard>() {
            @Override public int compare(ShopCard a, ShopCard b) {
                int cmp = Double.compare(a.unitBuy > 0 ? a.unitBuy : a.unitSell, b.unitBuy > 0 ? b.unitBuy : b.unitSell);
                return asc ? cmp : -cmp;
            }
        });

        container.addView(makeSection(activity, filtered.size() + " ITEMS • TAP ANY CARD FOR 1x / 16x / 32x / 64x / MAX"));
        int limit = Math.min(filtered.size(), 90);
        // Clean 2-column responsive Card Grid (per-unit 1x Buy/Sell)
        for (int i = 0; i < limit; i += 2) {
            LinearLayout gridRow = new LinearLayout(activity);
            gridRow.setOrientation(LinearLayout.HORIZONTAL);
            for (int col = 0; col < 2; col++) {
                int idx = i + col;
                if (idx >= limit) {
                    gridRow.addView(new View(activity), weightLp(activity, 1f));
                    continue;
                }
                final ShopCard card = filtered.get(idx);
                LinearLayout tile = new LinearLayout(activity);
                tile.setOrientation(LinearLayout.VERTICAL);
                tile.setPadding(dp(activity, 8), dp(activity, 7), dp(activity, 8), dp(activity, 7));
                GradientDrawable tg = new GradientDrawable();
                tg.setColor(COL_CARD);
                tg.setCornerRadius(dp(activity, 10));
                tg.setStroke(dp(activity, 1), COL_BORDER);
                tile.setBackground(tg);

                LinearLayout head = new LinearLayout(activity);
                head.setOrientation(LinearLayout.HORIZONTAL);
                head.setGravity(Gravity.CENTER_VERTICAL);
                View badge = makeItemIcon(activity, card.itemKey, card.category);
                LinearLayout.LayoutParams blp = new LinearLayout.LayoutParams(dp(activity, 28), dp(activity, 28));
                blp.rightMargin = dp(activity, 6);
                head.addView(badge, blp);
                TextView nm = makeInfo(activity, card.name, COL_TEXT);
                nm.setTypeface(Typeface.DEFAULT_BOLD);
                nm.setTextSize(10.8f);
                nm.setSingleLine(true);
                head.addView(nm, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
                tile.addView(head);

                String buyStr = card.unitBuy > 0 ? ("B " + fmtShopMoney(card.unitBuy, sym)) : "Sell Only";
                String sellStr = card.unitSell > 0 ? ("S " + fmtShopMoney(card.unitSell, sym)) : "Buy Only";
                TextView price = makeInfo(activity, buyStr + "  |  " + sellStr + "  (1x)", COL_GOLD_BRIGHT);
                price.setTextSize(9.5f);
                price.setPadding(0, dp(activity, 4), 0, 0);
                tile.addView(price);

                FreedomGlassKit.attachPressAnim(tile);
                tile.setOnClickListener(new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        showSmartQtySheet(activity, card, session, username, st, exec, ui, host, rerender);
                    }
                });
                LinearLayout.LayoutParams tlp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
                tlp.setMargins(col == 0 ? 0 : dp(activity, 4), dp(activity, 3), col == 0 ? dp(activity, 4) : 0, dp(activity, 3));
                gridRow.addView(tile, tlp);
            }
            container.addView(gridRow);
        }
        if (filtered.isEmpty()) {
            container.addView(makeInfo(activity, "No matching items found.", COL_MUTED));
        }
    }

    private static void renderPayPanel(
            final Activity activity,
            final LinearLayout container,
            final String username,
            final State st,
            final ExecutorService exec,
            final Handler ui,
            final Host host) {
        container.addView(makeSection(activity, "SEND COINS DIRECTLY (ANTI-DUPE LOCKED)"));
        final EditText toBox = makeInput(activity, "Recipient username", InputType.TYPE_CLASS_TEXT, host);
        if (!st.payTarget.isEmpty()) toBox.setText(st.payTarget);
        container.addView(toBox, fullLp(activity, 4));

        final EditText amtBox = makeInput(activity, "Coin amount", InputType.TYPE_CLASS_NUMBER, host);
        container.addView(amtBox, fullLp(activity, 4));

        if (!st.onlinePlayers.isEmpty()) {
            HorizontalScrollView pScroll = new HorizontalScrollView(activity);
            pScroll.setHorizontalScrollBarEnabled(false);
            LinearLayout pRow = new LinearLayout(activity);
            pRow.setOrientation(LinearLayout.HORIZONTAL);
            for (final FreedomEconomyClient.OnlineEntry p : st.onlinePlayers) {
                if (p.username.equalsIgnoreCase(username)) continue;
                pRow.addView(makeSmallBtn(activity, p.username, COL_CARD, new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        st.payTarget = p.username;
                        toBox.setText(p.username);
                    }
                }));
            }
            pScroll.addView(pRow);
            container.addView(pScroll, fullLp(activity, 4));
        }

        container.addView(makePillBtn(activity, "Send Coins", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                final String to = toBox.getText().toString().trim();
                long amt = 0L;
                try { amt = Long.parseLong(amtBox.getText().toString().trim()); } catch (Throwable ignored) {}
                if (to.isEmpty() || amt <= 0L) {
                    Toast.makeText(activity, "Enter a player name and valid amount", Toast.LENGTH_SHORT).show();
                    return;
                }
                if (st.busy) return;
                st.busy = true;
                final long sendAmt = amt;
                exec.execute(new Runnable() {
                    @Override public void run() {
                        final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.payPlayer(activity, username, to, sendAmt);
                        if (res.balance >= 0L) st.economyBalance = res.balance;
                        ui.post(new Runnable() {
                            @Override public void run() {
                                st.busy = false;
                                if (activity.isFinishing() || activity.isDestroyed()) return;
                                Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                                if (res.ok) amtBox.setText("");
                                renderShopTab(activity, container, username, st, exec, ui, host);
                            }
                        });
                    }
                });
            }
        }), fullLp(activity, 6));
    }

    // ==================== FAIR P2P TRADE (LIVE 36-SLOT INVENTORY) ====================
    public static void renderTradeTab(
            final Activity activity,
            final LinearLayout container,
            final String username,
            final State st,
            final ExecutorService exec,
            final Handler ui,
            final Host host) {
        container.removeAllViews();

        LinearLayout subRow = makeRow(activity, 2);
        subRow.addView(makePillBtn(activity, "Send Offer",
                "send".equals(st.tradeSubTab) ? COL_GOLD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                st.tradeSubTab = "send";
                renderTradeTab(activity, container, username, st, exec, ui, host);
            }
        }), weightLp(activity, 1f));
        String inboxLbl = "Inbox (" + st.incomingTrades.size() + ")";
        subRow.addView(makePillBtn(activity, inboxLbl,
                "inbox".equals(st.tradeSubTab) ? COL_CYAN : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                st.tradeSubTab = "inbox";
                refreshEconomyDataAsync(activity, username, st, exec, ui, host, false);
                renderTradeTab(activity, container, username, st, exec, ui, host);
            }
        }), weightLp(activity, 1f));
        container.addView(subRow);

        if ("inbox".equals(st.tradeSubTab)) {
            renderTradeInbox(activity, container, username, st, exec, ui, host);
            return;
        }

        // Seller: Pick Buyer
        container.addView(makeSection(activity, "1. SELECT BUYER"));
        final EditText buyerBox = makeInput(activity, "Buyer username", InputType.TYPE_CLASS_TEXT, host);
        if (!st.tradeBuyer.isEmpty()) buyerBox.setText(st.tradeBuyer);
        container.addView(buyerBox, fullLp(activity, 2));

        if (!st.onlinePlayers.isEmpty()) {
            HorizontalScrollView bScroll = new HorizontalScrollView(activity);
            bScroll.setHorizontalScrollBarEnabled(false);
            LinearLayout bRow = new LinearLayout(activity);
            bRow.setOrientation(LinearLayout.HORIZONTAL);
            for (final FreedomEconomyClient.OnlineEntry p : st.onlinePlayers) {
                if (p.username.equalsIgnoreCase(username)) continue;
                boolean sel = p.username.equalsIgnoreCase(st.tradeBuyer);
                bRow.addView(makeSmallBtn(activity, p.username, sel ? COL_GOLD : COL_CARD, new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        st.tradeBuyer = p.username;
                        buyerBox.setText(p.username);
                    }
                }));
            }
            bScroll.addView(bRow);
            container.addView(bScroll, fullLp(activity, 3));
        }

        // Seller: Live 36-Slot In-Game Inventory Grid
        LinearLayout invHdr = makeRow(activity, 4);
        invHdr.addView(makeSection(activity, "2. PICK FROM LIVE INVENTORY"),
                new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        invHdr.addView(makeSmallBtn(activity, "↻ Refresh", COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                st.tradeInvRetryScheduled = false;
                renderTradeTab(activity, container, username, st, exec, ui, host);
            }
        }));
        container.addView(invHdr);
        List<InvSlot> inv = parseInventory(host.getInventoryJson());
        if (inv.isEmpty()) {
            boolean inWorld = false;
            try {
                inWorld = dev.horizon.android.HorizonActivity.readMapSnapshot(new long[4]);
            } catch (Throwable ignored) {}
            if (inWorld) {
                container.addView(makeInfo(activity,
                        "No items detected yet (inventory empty or syncing). Tap ↻ Refresh.", COL_MUTED));
                if (!st.tradeInvRetryScheduled) {
                    st.tradeInvRetryScheduled = true;
                    ui.postDelayed(new Runnable() {
                        @Override public void run() {
                            if (!activity.isFinishing() && !activity.isDestroyed()) {
                                List<InvSlot> retryInv = parseInventory(host.getInventoryJson());
                                if (!retryInv.isEmpty()) {
                                    renderTradeTab(activity, container, username, st, exec, ui, host);
                                }
                            }
                        }
                    }, 600L);
                }
            } else {
                container.addView(makeInfo(activity,
                        "Join the game with items in your inventory to trade live.", COL_MUTED));
            }
        } else {
            st.tradeInvRetryScheduled = false;
            for (int i = 0; i < inv.size(); i += 3) {
                LinearLayout grid = makeRow(activity, 3);
                for (int col = 0; col < 3; col++) {
                    if (i + col < inv.size()) {
                        final InvSlot sl = inv.get(i + col);
                        final String selKey = sl.key + ":" + sl.slot;
                        final boolean isSel = st.selectedTradeItems.containsKey(selKey);
                        LinearLayout cell = new LinearLayout(activity);
                        cell.setOrientation(LinearLayout.VERTICAL);
                        cell.setPadding(dp(activity, 6), dp(activity, 5), dp(activity, 6), dp(activity, 5));
                        GradientDrawable cb = new GradientDrawable();
                        cb.setColor(isSel ? COL_CARD_SEL : COL_CARD);
                        cb.setCornerRadius(dp(activity, 8));
                        cb.setStroke(dp(activity, isSel ? 2 : 1), isSel ? COL_GOLD : COL_BORDER);
                        cell.setBackground(cb);
                        TextView nTv = makeInfo(activity, sl.name, isSel ? COL_GOLD_BRIGHT : COL_TEXT);
                        nTv.setTextSize(9.5f);
                        nTv.setSingleLine(true);
                        nTv.setTypeface(Typeface.DEFAULT_BOLD);
                        TextView cTv = makeInfo(activity, "×" + sl.count + (isSel ? " ✓" : ""), isSel ? COL_EMERALD : COL_MUTED);
                        cTv.setTextSize(9f);
                        cell.addView(nTv);
                        cell.addView(cTv);
                        cell.setOnClickListener(new View.OnClickListener() {
                            @Override public void onClick(View v) {
                                if (st.selectedTradeItems.containsKey(selKey)) {
                                    st.selectedTradeItems.remove(selKey);
                                    st.selectedTradeQty.remove(selKey);
                                } else {
                                    st.selectedTradeItems.put(selKey, sl);
                                    st.selectedTradeQty.put(selKey, sl.count);
                                }
                                renderTradeTab(activity, container, username, st, exec, ui, host);
                            }
                        });
                        grid.addView(cell, weightLp(activity, 1f));
                    } else {
                        grid.addView(new View(activity), weightLp(activity, 1f));
                    }
                }
                container.addView(grid);
            }
        }

        // Seller: Asking Price + Send Button
        container.addView(makeSection(activity, "3. ASKING PRICE (COINS)"));
        final EditText priceBox = makeInput(activity, "e.g. 250", InputType.TYPE_CLASS_NUMBER, host);
        container.addView(priceBox, fullLp(activity, 2));

        container.addView(makePillBtn(activity, "Send Trade Request (" + st.selectedTradeItems.size() + " selected)",
                COL_EMERALD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                final String buyer = buyerBox.getText().toString().trim();
                long price = 0L;
                try { price = Long.parseLong(priceBox.getText().toString().trim()); } catch (Throwable ignored) {}
                if (buyer.isEmpty() || st.selectedTradeItems.isEmpty() || price <= 0L) {
                    Toast.makeText(activity, "Pick a buyer, item(s), and asking price", Toast.LENGTH_SHORT).show();
                    return;
                }
                final JSONArray items = new JSONArray();
                try {
                    for (Map.Entry<String, InvSlot> e : st.selectedTradeItems.entrySet()) {
                        InvSlot sl = e.getValue();
                        JSONObject o = new JSONObject();
                        o.put("item_key", sl.key);
                        o.put("name", sl.name);
                        o.put("qty", Math.max(1, Math.min(sl.count, st.selectedTradeQty.getOrDefault(e.getKey(), sl.count))));
                        items.put(o);
                    }
                } catch (Throwable ignored) {}
                final long askPrice = price;
                if (st.busy) return;
                st.busy = true;
                exec.execute(new Runnable() {
                    @Override public void run() {
                        final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.sendTradeOffer(activity, username, buyer, items, askPrice);
                        ui.post(new Runnable() {
                            @Override public void run() {
                                st.busy = false;
                                if (activity.isFinishing() || activity.isDestroyed()) return;
                                Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                                if (res.ok) {
                                    st.selectedTradeItems.clear();
                                    st.selectedTradeQty.clear();
                                    st.tradeSubTab = "inbox";
                                    refreshEconomyDataAsync(activity, username, st, exec, ui, host, false);
                                }
                                renderTradeTab(activity, container, username, st, exec, ui, host);
                            }
                        });
                    }
                });
            }
        }), fullLp(activity, 6));
    }

    private static void renderTradeInbox(
            final Activity activity,
            final LinearLayout container,
            final String username,
            final State st,
            final ExecutorService exec,
            final Handler ui,
            final Host host) {
        long nowSec = System.currentTimeMillis() / 1000L;
        container.addView(makeSection(activity, "INCOMING OFFERS (" + st.incomingTrades.size() + ")"));
        if (st.incomingTrades.isEmpty()) {
            container.addView(makeInfo(activity, "No pending trade requests right now.", COL_MUTED));
        }
        for (final FreedomEconomyClient.TradeOffer offer : st.incomingTrades) {
            LinearLayout card = makeCardRow(activity, 4);
            card.setOrientation(LinearLayout.VERTICAL);
            long rem = Math.max(0L, offer.expiresAt - nowSec);
            boolean myTurn = offer.turnUser.isEmpty() || offer.turnUser.equalsIgnoreCase(username);

            TextView hdr = makeInfo(activity, offer.seller + " → " + offer.buyer + "  •  " + offer.price + "c  (" + rem + "s)", COL_GOLD_BRIGHT);
            hdr.setTypeface(Typeface.DEFAULT_BOLD);
            card.addView(hdr);
            card.addView(makeInfo(activity, offer.summary() + "  •  Round " + offer.round + "/3", COL_TEXT));

            if (myTurn) {
                final EditText counterBox = makeInput(activity, "Counter price (coins)", InputType.TYPE_CLASS_NUMBER, host);
                card.addView(counterBox, fullLp(activity, 3));
                LinearLayout actRow = makeRow(activity, 3);
                actRow.addView(makePillBtn(activity, "Accept", COL_EMERALD, new View.OnClickListener() {
                    @Override public void onClick(View v) { sendTradeResponse(activity, container, username, st, exec, ui, host, offer.id, "accept", 0L); }
                }), weightLp(activity, 1f));
                actRow.addView(makePillBtn(activity, "Decline", COL_ROSE, new View.OnClickListener() {
                    @Override public void onClick(View v) { sendTradeResponse(activity, container, username, st, exec, ui, host, offer.id, "decline", 0L); }
                }), weightLp(activity, 1f));
                if (offer.round < 3) {
                    actRow.addView(makePillBtn(activity, "Counter", COL_CYAN, new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            long cp = 0L;
                            try { cp = Long.parseLong(counterBox.getText().toString().trim()); } catch (Throwable ignored) {}
                            if (cp <= 0L) {
                                Toast.makeText(activity, "Enter a counter price first", Toast.LENGTH_SHORT).show();
                                return;
                            }
                            sendTradeResponse(activity, container, username, st, exec, ui, host, offer.id, "counter", cp);
                        }
                    }), weightLp(activity, 1f));
                }
                card.addView(actRow);
            }
            container.addView(card);
        }

        if (!st.outgoingTrades.isEmpty()) {
            container.addView(makeSection(activity, "WAITING ON OTHER PLAYER (" + st.outgoingTrades.size() + ")"));
            for (final FreedomEconomyClient.TradeOffer offer : st.outgoingTrades) {
                long rem = Math.max(0L, offer.expiresAt - nowSec);
                LinearLayout card = makeCardRow(activity, 3);
                card.setOrientation(LinearLayout.VERTICAL);
                String waiting = offer.turnUser.isEmpty() ? offer.buyer : offer.turnUser;
                card.addView(makeInfo(activity,
                        "• " + offer.seller + " → " + offer.buyer + ": " + offer.summary()
                                + " for " + offer.price + "c (waiting on " + waiting + ", " + rem + "s)",
                        COL_MUTED));
                card.addView(makeSmallBtn(activity, "Cancel", COL_ROSE, new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        sendTradeResponse(activity, container, username, st, exec, ui, host, offer.id, "decline", 0L);
                    }
                }));
                container.addView(card);
            }
        }
    }

    private static void sendTradeResponse(
            final Activity activity,
            final LinearLayout container,
            final String username,
            final State st,
            final ExecutorService exec,
            final Handler ui,
            final Host host,
            final String tradeId,
            final String action,
            final long counterPrice) {
        if (st.busy) return;
        st.busy = true;
        exec.execute(new Runnable() {
            @Override public void run() {
                final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.respondTrade(activity, tradeId, username, action, counterPrice);
                if (res.balance >= 0L) st.economyBalance = res.balance;
                ui.post(new Runnable() {
                    @Override public void run() {
                        st.busy = false;
                        if (activity.isFinishing() || activity.isDestroyed()) return;
                        Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                        refreshEconomyDataAsync(activity, username, st, exec, ui, host, false);
                        renderTradeTab(activity, container, username, st, exec, ui, host);
                    }
                });
            }
        });
    }

    // ==================== REALTIME ONLINE PLAYERS + LIVE PING ====================
    public static void renderOnlinePlayersSection(
            final Activity activity,
            final LinearLayout container,
            final String selfName,
            final State st,
            final Host host) {
        container.addView(makeSection(activity, "ONLINE PLAYERS & LIVE PING (" + st.onlinePlayers.size() + ")"));
        if (st.onlinePlayers.isEmpty()) {
            container.addView(makeInfo(activity, "Syncing live players...", COL_MUTED));
            return;
        }
        for (final FreedomEconomyClient.OnlineEntry p : st.onlinePlayers) {
            LinearLayout row = makeCardRow(activity, 3);
            TextView avatar = new TextView(activity);
            avatar.setText(p.username.substring(0, 1).toUpperCase(Locale.ROOT));
            avatar.setTextColor(0xFF05080F);
            avatar.setTextSize(11f);
            avatar.setTypeface(Typeface.DEFAULT_BOLD);
            avatar.setGravity(Gravity.CENTER);
            GradientDrawable abg = new GradientDrawable();
            abg.setColor(p.username.equalsIgnoreCase(selfName) ? COL_GOLD : COL_CYAN);
            abg.setShape(GradientDrawable.OVAL);
            avatar.setBackground(abg);
            LinearLayout.LayoutParams alp = new LinearLayout.LayoutParams(dp(activity, 26), dp(activity, 26));
            alp.rightMargin = dp(activity, 7);
            row.addView(avatar, alp);

            LinearLayout info = new LinearLayout(activity);
            info.setOrientation(LinearLayout.VERTICAL);
            String title = p.username + (p.team != null && !p.team.isEmpty() ? (" [" + p.team + "]") : "");
            TextView nm = makeInfo(activity, title, COL_TEXT);
            nm.setTypeface(Typeface.DEFAULT_BOLD);
            nm.setTextSize(10.5f);
            int pingCol = p.pingMs < 0 ? COL_MUTED : (p.pingMs <= 80 ? COL_EMERALD : (p.pingMs <= 160 ? COL_GOLD_BRIGHT : COL_ROSE));
            String pingStr = p.pingMs < 0 ? "— ms" : (p.pingMs + " ms");
            TextView sub = makeInfo(activity, pingStr + "  •  " + p.dimension, pingCol);
            sub.setTextSize(9.5f);
            info.addView(nm);
            info.addView(sub);
            row.addView(info, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

            if (!p.username.equalsIgnoreCase(selfName)) {
                row.addView(makeSmallBtn(activity, "Pay", COL_CYAN, new View.OnClickListener() {
                    @Override public void onClick(View v) { host.onJumpToPay(p.username); }
                }));
                row.addView(makeSmallBtn(activity, "Trade", COL_GOLD, new View.OnClickListener() {
                    @Override public void onClick(View v) { host.onJumpToTrade(p.username); }
                }));
            }
            container.addView(row);
        }
    }

    // ==================== COMPACT UI HELPERS ====================
    private static TextView makeCategoryBadge(Activity a, String cat) {
        TextView tv = new TextView(a);
        String c = cat != null ? cat.trim() : "";
        String letter = "?";
        for (int i = 0; i < c.length(); i++) {
            char ch = c.charAt(i);
            if (Character.isLetterOrDigit(ch)) {
                letter = String.valueOf(ch).toUpperCase(Locale.ROOT);
                break;
            }
        }
        if (c.isEmpty()) letter = "F";
        tv.setText(letter);
        tv.setTextColor(COL_GOLD_BRIGHT);
        tv.setTextSize(11.5f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setGravity(Gravity.CENTER);
        GradientDrawable bg = new GradientDrawable(
                GradientDrawable.Orientation.TL_BR,
                new int[]{0xFF13293A, 0xFF0B1626});
        bg.setCornerRadius(dp(a, 8));
        bg.setStroke(dp(a, 1), 0x662DD4BF);
        tv.setBackground(bg);
        return tv;
    }

    private static EditText makeInput(Activity a, String hint, int inputType, final Host host) {
        EditText et = new EditText(a);
        et.setHint(hint);
        et.setHintTextColor(COL_MUTED);
        et.setTextColor(COL_TEXT);
        et.setTextSize(11f);
        et.setInputType(inputType);
        final GradientDrawable bg = new GradientDrawable();
        bg.setColor(COL_CARD);
        bg.setCornerRadius(dp(a, 9));
        bg.setStroke(dp(a, 1), COL_BORDER);
        et.setBackground(bg);
        et.setPadding(dp(a, 10), dp(a, 7), dp(a, 10), dp(a, 7));
        et.setOnFocusChangeListener(new View.OnFocusChangeListener() {
            @Override public void onFocusChange(View v, boolean hasFocus) {
                bg.setStroke(FreedomGlassKit.dp(a, hasFocus ? 1.4f : 1f), hasFocus ? COL_GOLD : COL_BORDER);
            }
        });
        et.setOnTouchListener(new View.OnTouchListener() {
            @Override public boolean onTouch(View v, MotionEvent ev) {
                if (ev.getActionMasked() == MotionEvent.ACTION_DOWN) host.onRequestFocusable(true);
                return false;
            }
        });
        return et;
    }

    private static LinearLayout makeRow(Activity a, int topDp) {
        LinearLayout r = new LinearLayout(a);
        r.setOrientation(LinearLayout.HORIZONTAL);
        r.setGravity(Gravity.CENTER_VERTICAL);
        r.setLayoutParams(fullLp(a, topDp));
        return r;
    }

    /** Tab 0 (Play & Zero-Typing TPA): Quick shortcuts, incoming Accept/Deny, 1-Tap TPA / TPAHere. */
    public static void renderPlayAndTpaTab(
            final Activity activity,
            final LinearLayout container,
            final String username,
            final State st,
            final ExecutorService exec,
            final Handler ui,
            final Host host,
            final QuickCmdSender cmdSender,
            final String serverStatusLine) {
        container.removeAllViews();

        // Compact Server Status + Balance Header
        LinearLayout hdr = makeCardRow(activity, 0);
        LinearLayout hdrText = new LinearLayout(activity);
        hdrText.setOrientation(LinearLayout.VERTICAL);
        TextView title = makeInfo(activity, "Freedom SMP  •  " + (username.isEmpty() ? "Player" : username), COL_GOLD_BRIGHT);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextSize(11.5f);
        TextView sub = makeInfo(activity,
                serverStatusLine + "  •  " + st.economyBalance + "c  •  " + st.onlinePlayers.size() + " online",
                COL_CYAN);
        sub.setTextSize(9.5f);
        hdrText.addView(title);
        hdrText.addView(sub);
        hdr.addView(hdrText, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        Button refreshBtn = makeSmallBtn(activity, "↻", COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                refreshEconomyDataAsync(activity, username, st, exec, ui, host, true);
                Toast.makeText(activity, "Refreshing players & TPA...", Toast.LENGTH_SHORT).show();
            }
        });
        hdr.addView(refreshBtn);
        container.addView(hdr);

        // Quick 1-Tap Warp Shortcuts (/home, /spawn, /sethome, /back) synced to server feature flags.
        LinearLayout warps = new LinearLayout(activity);
        warps.setOrientation(LinearLayout.HORIZONTAL);
        warps.setLayoutParams(fullLp(activity, 5));

        Button homeBtn = makePillBtn(activity, st.homeEnabled ? "🏠 Home" : "🏠 Home (Off)",
                st.homeEnabled ? COL_EMERALD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (!st.homeEnabled) {
                    Toast.makeText(activity, "/home is disabled on this server.", Toast.LENGTH_SHORT).show();
                    return;
                }
                if (cmdSender != null) cmdSender.send("home");
            }
        });
        homeBtn.setEnabled(st.homeEnabled);
        homeBtn.setAlpha(st.homeEnabled ? 1f : 0.42f);
        warps.addView(homeBtn, weightLp(activity, 1f));

        Button spawnBtn = makePillBtn(activity, st.spawnEnabled ? "⭐ Spawn" : "⭐ Spawn (Off)",
                st.spawnEnabled ? COL_CYAN : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (!st.spawnEnabled) {
                    Toast.makeText(activity, "/spawn is disabled on this server.", Toast.LENGTH_SHORT).show();
                    return;
                }
                if (cmdSender != null) cmdSender.send("spawn");
            }
        });
        spawnBtn.setEnabled(st.spawnEnabled);
        spawnBtn.setAlpha(st.spawnEnabled ? 1f : 0.42f);
        warps.addView(spawnBtn, weightLp(activity, 1f));

        Button setHomeBtn = makePillBtn(activity, st.sethomeEnabled ? "📌 Set Home" : "📌 Set Home (Off)",
                st.sethomeEnabled ? COL_CARD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (!st.sethomeEnabled) {
                    Toast.makeText(activity, "/sethome is disabled on this server.", Toast.LENGTH_SHORT).show();
                    return;
                }
                if (cmdSender != null) cmdSender.send("sethome");
            }
        });
        setHomeBtn.setEnabled(st.sethomeEnabled);
        setHomeBtn.setAlpha(st.sethomeEnabled ? 1f : 0.42f);
        warps.addView(setHomeBtn, weightLp(activity, 1f));

        Button backBtn = makePillBtn(activity, st.backEnabled ? "Back" : "Back (Off)",
                st.backEnabled ? StarkHudKit.COL_PANEL_ALT : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (!st.backEnabled) {
                    Toast.makeText(activity, "/back is disabled on this server.", Toast.LENGTH_SHORT).show();
                    return;
                }
                if (cmdSender != null) cmdSender.send("back");
            }
        });
        backBtn.setEnabled(st.backEnabled);
        backBtn.setAlpha(st.backEnabled ? 1f : 0.42f);
        warps.addView(backBtn, weightLp(activity, 0.85f));
        container.addView(warps);

        // Incoming TPA Requests (Zero-Typing Accept / Deny)
        if (!st.incomingTpa.isEmpty()) {
            container.addView(makeSection(activity, "INCOMING TPA (" + st.incomingTpa.size() + ")"));
            for (final FreedomEconomyClient.TpaRequest tr : st.incomingTpa) {
                LinearLayout row = makeCardRow(activity, 3);
                row.setBackground(StarkHudKit.panelBg(activity, StarkHudKit.COL_PANEL_SEL, StarkHudKit.COL_CYAN, 5f, true));
                LinearLayout info = new LinearLayout(activity);
                info.setOrientation(LinearLayout.VERTICAL);
                String kind = "tpahere".equalsIgnoreCase(tr.mode) ? "wants YOU to TP" : "wants to TP to YOU";
                TextView nm = makeInfo(activity, "⚡ " + tr.requester + " " + kind, COL_GOLD_BRIGHT);
                nm.setTypeface(Typeface.DEFAULT_BOLD);
                nm.setTextSize(10.5f);
                TextView tm = makeInfo(activity, "Expires in " + tr.expiresInSecs + "s", COL_MUTED);
                tm.setTextSize(9f);
                info.addView(nm);
                info.addView(tm);
                row.addView(info, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
                row.addView(makeSmallBtn(activity, "Accept", COL_EMERALD, new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        if (st.busy) return;
                        st.busy = true;
                        exec.execute(new Runnable() {
                            @Override public void run() {
                                final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.respondTpa(activity, tr.tpaId, username, "accept");
                                ui.post(new Runnable() {
                                    @Override public void run() {
                                        st.busy = false;
                                        if (activity.isFinishing() || activity.isDestroyed()) return;
                                        Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                                        refreshEconomyDataAsync(activity, username, st, exec, ui, host, true);
                                    }
                                });
                            }
                        });
                    }
                }));
                row.addView(makeSmallBtn(activity, "Deny", COL_ROSE, new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        if (st.busy) return;
                        st.busy = true;
                        exec.execute(new Runnable() {
                            @Override public void run() {
                                final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.respondTpa(activity, tr.tpaId, username, "deny");
                                ui.post(new Runnable() {
                                    @Override public void run() {
                                        st.busy = false;
                                        if (activity.isFinishing() || activity.isDestroyed()) return;
                                        Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                                        refreshEconomyDataAsync(activity, username, st, exec, ui, host, true);
                                    }
                                });
                            }
                        });
                    }
                }));
                container.addView(row);
            }
        }

        // Zero-Typing 1-Tap TPA Online Players
        container.addView(makeSection(activity, "1-TAP TPA & PLAYERS (" + st.onlinePlayers.size() + ")"));
        boolean anyOther = false;
        for (final FreedomEconomyClient.OnlineEntry p : st.onlinePlayers) {
            if (p.username.equalsIgnoreCase(username)) continue;
            anyOther = true;
            LinearLayout row = makeCardRow(activity, 3);
            LinearLayout info = new LinearLayout(activity);
            info.setOrientation(LinearLayout.VERTICAL);
            TextView nm = makeInfo(activity, p.username + (p.team.isEmpty() ? "" : " [" + p.team + "]"), COL_TEXT);
            nm.setTypeface(Typeface.DEFAULT_BOLD);
            nm.setTextSize(10.5f);
            int pCol = p.pingMs <= 0 ? COL_MUTED : (p.pingMs <= 80 ? COL_EMERALD : (p.pingMs <= 160 ? COL_GOLD_BRIGHT : COL_ROSE));
            TextView meta = makeInfo(activity, (p.pingMs > 0 ? (p.pingMs + "ms") : "online") + "  •  " + p.dimension, pCol);
            meta.setTextSize(9f);
            info.addView(nm);
            info.addView(meta);
            row.addView(info, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
            row.addView(makeSmallBtn(activity, "TPA", COL_EMERALD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    if (st.busy) return;
                    st.busy = true;
                    exec.execute(new Runnable() {
                        @Override public void run() {
                            final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.sendTpa(activity, username, p.username, "tpa");
                            ui.post(new Runnable() {
                                @Override public void run() {
                                    st.busy = false;
                                    if (activity.isFinishing() || activity.isDestroyed()) return;
                                    Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                                }
                            });
                        }
                    });
                }
            }));
            row.addView(makeSmallBtn(activity, "Here", COL_CYAN, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    if (st.busy) return;
                    st.busy = true;
                    exec.execute(new Runnable() {
                        @Override public void run() {
                            final FreedomEconomyClient.ApiResult res = FreedomEconomyClient.sendTpa(activity, username, p.username, "tpahere");
                            ui.post(new Runnable() {
                                @Override public void run() {
                                    st.busy = false;
                                    if (activity.isFinishing() || activity.isDestroyed()) return;
                                    Toast.makeText(activity, res.message, Toast.LENGTH_SHORT).show();
                                }
                            });
                        }
                    });
                }
            }));
            row.addView(makeSmallBtn(activity, "Pay", COL_GOLD, new View.OnClickListener() {
                @Override public void onClick(View v) { host.onJumpToPay(p.username); }
            }));
            container.addView(row);
        }
        if (!anyOther) {
            container.addView(makeInfo(activity, "No other players online right now — invite friends or tap ↻ to refresh.", COL_MUTED));
        }
    }

    public interface QuickCmdSender {
        void send(String cmd);
    }

    private static LinearLayout makeCardRow(Activity a, int topDp) {
        LinearLayout r = new LinearLayout(a);
        r.setOrientation(LinearLayout.HORIZONTAL);
        r.setGravity(Gravity.CENTER_VERTICAL);
        r.setPadding(dp(a, 7), dp(a, 5), dp(a, 7), dp(a, 5));
        r.setBackground(StarkHudKit.panelBg(a, StarkHudKit.COL_PANEL, StarkHudKit.COL_BORDER, 5f, false));
        r.setLayoutParams(fullLp(a, topDp));
        return r;
    }

    private static TextView makeSection(Activity a, String text) {
        return StarkHudKit.makeSectionHeader(a, text, StarkHudKit.COL_GOLD_BRIGHT);
    }

    private static TextView makeInfo(Activity a, String text, int col) {
        TextView tv = new TextView(a);
        tv.setText(text);
        tv.setTextColor(col);
        tv.setTextSize(10.5f);
        return tv;
    }

    private static Button makePillBtn(Activity a, String text, int bgColor, View.OnClickListener click) {
        return StarkHudKit.makeArmorBtn(a, text, bgColor, click);
    }

    private static Button makeSmallBtn(Activity a, String text, int bgColor, View.OnClickListener click) {
        Button b = StarkHudKit.makeArmorSmallBtn(a, text, bgColor, click);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.leftMargin = dp(a, 4);
        b.setLayoutParams(lp);
        return b;
    }

    private static LinearLayout.LayoutParams weightLp(Activity a, float w) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, w);
        lp.leftMargin = dp(a, 2);
        lp.rightMargin = dp(a, 2);
        return lp;
    }

    private static LinearLayout.LayoutParams fullLp(Activity a, int topDp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.topMargin = dp(a, topDp);
        return lp;
    }

    private static int dp(Activity a, int v) {
        return Math.round(v * a.getResources().getDisplayMetrics().density);
    }
}
