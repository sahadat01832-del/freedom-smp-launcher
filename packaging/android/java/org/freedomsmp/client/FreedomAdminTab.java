package org.freedomsmp.client;

import android.app.Activity;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

/**
 * Phone-friendly In-Game Admin Panel unlocked ONLY for OP / `freedombridge.admin`
 * players connected to a server running `FreedomBridge.jar`.
 */
public final class FreedomAdminTab {
    private FreedomAdminTab() {}

    public static void render(
            final Activity activity,
            final LinearLayout container,
            final FreedomServerSession session,
            final Runnable onRefresh) {
        container.removeAllViews();
        float d = activity.getResources().getDisplayMetrics().density;

        if (!session.isAdmin()) {
            TextView tv = new TextView(activity);
            tv.setText("Admin access requires OP or freedombridge.admin permission.");
            tv.setTextColor(0xFF94A3B8);
            tv.setTextSize(12f);
            container.addView(tv);
            return;
        }

        // Header + Reload
        LinearLayout hdr = new LinearLayout(activity);
        hdr.setOrientation(LinearLayout.HORIZONTAL);
        hdr.setGravity(Gravity.CENTER_VERTICAL);
        TextView title = new TextView(activity);
        title.setText("FREEDOMBRIDGE ADMIN • v" + session.getBridgeVersion());
        title.setTextColor(0xFF60A5FA);
        title.setTextSize(12f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        hdr.addView(title, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        TextView reloadBtn = pillBtn(activity, d, "↻ Reload", 0xFF34D399, 0xFF03110F);
        reloadBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                FreedomBridgeClient.sendAdminReload();
                Toast.makeText(activity, "Reloading config.yml & shop.yml...", Toast.LENGTH_SHORT).show();
            }
        });
        hdr.addView(reloadBtn);
        container.addView(hdr);

        TextView info = new TextView(activity);
        info.setText("ID: " + session.getServerId() + "  •  Eco: " + session.getEconomyProvider()
                + "  •  Shop: " + session.getShopItems().size() + " items");
        info.setTextColor(0xFF94A3B8);
        info.setTextSize(10.5f);
        container.addView(info);

        // Add Held Item to Shop
        container.addView(sectionLabel(activity, d, "ADD HELD ITEM TO SHOP.YML"));
        LinearLayout addCard = card(activity, d);
        final EditText nameEt = input(activity, d, "Display name (blank = auto)");
        final EditText catEt = input(activity, d, "Category (e.g. Blocks, Ores)");
        catEt.setText("Blocks");
        final EditText buyEt = input(activity, d, "Buy price (1x)");
        buyEt.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL);
        buyEt.setText("10");
        final EditText sellEt = input(activity, d, "Sell price (1x)");
        sellEt.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL);
        sellEt.setText("4");

        addCard.addView(nameEt);
        LinearLayout row1 = new LinearLayout(activity);
        row1.setOrientation(LinearLayout.HORIZONTAL);
        row1.addView(catEt, weightLp(1.4f, d, 0));
        row1.addView(buyEt, weightLp(0.8f, d, 6));
        row1.addView(sellEt, weightLp(0.8f, d, 6));
        addCard.addView(row1);

        TextView addBtn = pillBtn(activity, d, "+ Add Item In Hand", 0xFF60A5FA, 0xFF04111D);
        addBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                double buy = parseDouble(buyEt.getText().toString(), 10.0);
                double sell = parseDouble(sellEt.getText().toString(), 4.0);
                FreedomBridgeClient.sendAdminShopAddHand(
                        nameEt.getText().toString().trim(),
                        catEt.getText().toString().trim(),
                        buy, sell);
                Toast.makeText(activity, "Sending held item to shop.yml...", Toast.LENGTH_SHORT).show();
            }
        });
        LinearLayout.LayoutParams alp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        alp.topMargin = (int) (8 * d);
        addBtn.setLayoutParams(alp);
        addCard.addView(addBtn);
        container.addView(addCard);

        // Feature Toggles
        container.addView(sectionLabel(activity, d, "FEATURE TOGGLES (SAVES TO CONFIG.YML)"));
        for (int i = 0; i < FreedomServerSession.ALL_FEATURES.length; i += 2) {
            LinearLayout row = new LinearLayout(activity);
            row.setOrientation(LinearLayout.HORIZONTAL);
            row.addView(makeToggleChip(activity, d, "feature", FreedomServerSession.ALL_FEATURES[i],
                    session.isFeatureUnlocked(FreedomServerSession.ALL_FEATURES[i])), weightLp(1f, d, 0));
            if (i + 1 < FreedomServerSession.ALL_FEATURES.length) {
                row.addView(makeToggleChip(activity, d, "feature", FreedomServerSession.ALL_FEATURES[i + 1],
                        session.isFeatureUnlocked(FreedomServerSession.ALL_FEATURES[i + 1])), weightLp(1f, d, 6));
            }
            LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            rlp.topMargin = (int) (5 * d);
            row.setLayoutParams(rlp);
            container.addView(row);
        }

        // Command Toggles
        container.addView(sectionLabel(activity, d, "QUICK COMMANDS"));
        LinearLayout cmdRow = new LinearLayout(activity);
        cmdRow.setOrientation(LinearLayout.HORIZONTAL);
        for (int i = 0; i < FreedomServerSession.ALL_COMMANDS.length; i++) {
            String cmd = FreedomServerSession.ALL_COMMANDS[i];
            cmdRow.addView(makeToggleChip(activity, d, "command", cmd, session.isCommandUnlocked(cmd)),
                    weightLp(1f, d, i == 0 ? 0 : 4));
        }
        container.addView(cmdRow);

        // Shop Remove Quick List (first 24 items for fast phone cleanup)
        container.addView(sectionLabel(activity, d, "MANAGE SHOP ITEMS"));
        int maxShown = Math.min(24, session.getShopItems().size());
        for (int i = 0; i < maxShown; i++) {
            final FreedomServerSession.BridgeShopItem it = session.getShopItems().get(i);
            LinearLayout itemRow = card(activity, d);
            itemRow.setOrientation(LinearLayout.HORIZONTAL);
            itemRow.setGravity(Gravity.CENTER_VERTICAL);
            TextView tv = new TextView(activity);
            tv.setText(it.name + " (" + it.category + ") • B " + trimMoney(it.buy) + " | S " + trimMoney(it.sell));
            tv.setTextColor(0xFFE2E8F0);
            tv.setTextSize(11f);
            itemRow.addView(tv, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
            TextView del = pillBtn(activity, d, "Remove", 0xFFF87171, Color.WHITE);
            del.setOnClickListener(new View.OnClickListener() {
                @Override public void onClick(View v) {
                    FreedomBridgeClient.sendAdminShopRemove(it.id);
                    Toast.makeText(activity, "Removing " + it.name + "...", Toast.LENGTH_SHORT).show();
                }
            });
            itemRow.addView(del);
            container.addView(itemRow);
        }
    }

    private static TextView makeToggleChip(
            final Activity a, float d, final String kind, final String key, final boolean enabled) {
        TextView tv = pillBtn(a, d,
                key.replace('_', ' ') + ": " + (enabled ? "ON" : "OFF"),
                enabled ? 0xFF064E3B : 0xFF1E293B,
                enabled ? 0xFF6EE7B7 : 0xFF94A3B8);
        tv.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                FreedomBridgeClient.sendAdminToggle(kind, key, !enabled);
                Toast.makeText(a, key + " → " + (!enabled ? "ON" : "OFF"), Toast.LENGTH_SHORT).show();
            }
        });
        return tv;
    }

    private static LinearLayout card(Activity a, float d) {
        LinearLayout ll = new LinearLayout(a);
        ll.setOrientation(LinearLayout.VERTICAL);
        ll.setPadding((int) (10 * d), (int) (8 * d), (int) (10 * d), (int) (8 * d));
        GradientDrawable g = new GradientDrawable();
        g.setColor(0xFF03110F);
        g.setCornerRadius(10 * d);
        g.setStroke((int) (1 * d), 0xFF1F2937);
        ll.setBackground(g);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.topMargin = (int) (5 * d);
        ll.setLayoutParams(lp);
        return ll;
    }

    private static TextView sectionLabel(Activity a, float d, String text) {
        TextView tv = new TextView(a);
        tv.setText(text);
        tv.setTextColor(0xFF94A3B8);
        tv.setTextSize(10f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.topMargin = (int) (10 * d);
        lp.bottomMargin = (int) (2 * d);
        tv.setLayoutParams(lp);
        return tv;
    }

    private static EditText input(Activity a, float d, String hint) {
        EditText et = new EditText(a);
        et.setHint(hint);
        et.setHintTextColor(0xFF7D8DA3);
        et.setTextColor(0xFFF8FAFC);
        et.setTextSize(11.5f);
        et.setSingleLine(true);
        et.setPadding((int) (8 * d), (int) (6 * d), (int) (8 * d), (int) (6 * d));
        GradientDrawable g = new GradientDrawable();
        g.setColor(0xFF0B1120);
        g.setCornerRadius(7 * d);
        g.setStroke((int) (1 * d), 0xFF334155);
        et.setBackground(g);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.topMargin = (int) (4 * d);
        et.setLayoutParams(lp);
        return et;
    }

    private static TextView pillBtn(Activity a, float d, String text, int bg, int fg) {
        TextView tv = new TextView(a);
        tv.setText(text);
        tv.setTextColor(fg);
        tv.setTextSize(10.5f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setGravity(Gravity.CENTER);
        tv.setPadding((int) (10 * d), (int) (7 * d), (int) (10 * d), (int) (7 * d));
        GradientDrawable g = new GradientDrawable();
        g.setColor(bg);
        g.setCornerRadius(8 * d);
        tv.setBackground(g);
        return tv;
    }

    private static LinearLayout.LayoutParams weightLp(float w, float d, int leftDp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, w);
        lp.leftMargin = (int) (leftDp * d);
        lp.topMargin = (int) (4 * d);
        return lp;
    }

    private static double parseDouble(String s, double fallback) {
        try { return Math.max(0.0, Double.parseDouble(s.trim())); } catch (Throwable ignored) { return fallback; }
    }

    private static String trimMoney(double v) {
        if (Math.abs(v - Math.rint(v)) < 0.005) return String.valueOf(Math.round(v));
        return String.format(java.util.Locale.US, "%.2f", v);
    }
}
