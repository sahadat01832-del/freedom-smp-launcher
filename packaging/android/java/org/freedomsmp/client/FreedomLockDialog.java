package org.freedomsmp.client;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

/**
 * Clean Obsidian Lock Modal shown whenever a player taps a server-dependent feature
 * (Shop, Trade, Pay, Live Map, Privacy, Teams, Quick Commands) on an external server
 * that does not have `FreedomBridge.jar` installed (or where the owner disabled it).
 */
public final class FreedomLockDialog {
    private FreedomLockDialog() {}

    public static void show(final Activity activity, String featureTitle, boolean ownerDisabled) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) return;
        float d = activity.getResources().getDisplayMetrics().density;
        LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding((int) (18 * d), (int) (16 * d), (int) (18 * d), (int) (14 * d));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xFF0E131D);
        bg.setCornerRadius(14 * d);
        bg.setStroke((int) (1.2f * d), 0xFF334155);
        card.setBackground(bg);

        TextView title = new TextView(activity);
        title.setText("🔒 " + featureTitle);
        title.setTextColor(0xFFF8FAFC);
        title.setTextSize(15f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        card.addView(title);

        TextView body = new TextView(activity);
        body.setTextSize(12f);
        body.setTextColor(0xFFCBD5E1);
        LinearLayout.LayoutParams bodyLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        bodyLp.topMargin = (int) (8 * d);
        body.setLayoutParams(bodyLp);
        body.setText(ownerDisabled
                ? "The server owner turned off \"" + featureTitle + "\" in FreedomBridge config.yml."
                : "This feature needs the official FreedomBridge plugin installed on this server.\n\n"
                  + "Ask the server owner to drop FreedomBridge-v1.0.0.jar into plugins/ (Paper / Spigot / Purpur — zero extra ports needed!).\n\n"
                  + "Still active here: Shaders, 13 Controller Presets, XYZ HUD, Personal 2D/3D Minimap, Skins & Isolated 3D/Team Voice.");
        card.addView(body);

        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.END);
        LinearLayout.LayoutParams rowLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        rowLp.topMargin = (int) (14 * d);
        row.setLayoutParams(rowLp);

        final AlertDialog dlg = new AlertDialog.Builder(activity)
                .setView(card)
                .setCancelable(true)
                .create();

        TextView closeBtn = makeBtn(activity, d, "Close", 0xFF1E293B, 0xFFE2E8F0);
        closeBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { dlg.dismiss(); }
        });
        row.addView(closeBtn);

        if (!ownerDisabled) {
            TextView copyBtn = makeBtn(activity, d, "Copy Plugin Link", 0xFF34D399, 0xFF03110F);
            LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            clp.leftMargin = (int) (8 * d);
            copyBtn.setLayoutParams(clp);
            copyBtn.setOnClickListener(new View.OnClickListener() {
                @Override public void onClick(View v) {
                    try {
                        ClipboardManager cm = (ClipboardManager) activity.getSystemService(Context.CLIPBOARD_SERVICE);
                        if (cm != null) {
                            cm.setPrimaryClip(ClipData.newPlainText(
                                    "FreedomBridge Plugin URL", FreedomServerSession.FREEDOM_BRIDGE_URL));
                        }
                        Toast.makeText(activity, "FreedomBridge download link copied!", Toast.LENGTH_SHORT).show();
                    } catch (Throwable ignored) {}
                    dlg.dismiss();
                }
            });
            row.addView(copyBtn);
        }

        card.addView(row);
        if (dlg.getWindow() != null) {
            dlg.getWindow().setBackgroundDrawableResource(android.R.color.transparent);
        }
        dlg.show();
    }

    private static TextView makeBtn(Activity a, float d, String text, int bgColor, int fgColor) {
        TextView tv = new TextView(a);
        tv.setText(text);
        tv.setTextColor(fgColor);
        tv.setTextSize(12f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setGravity(Gravity.CENTER);
        tv.setPadding((int) (14 * d), (int) (9 * d), (int) (14 * d), (int) (9 * d));
        GradientDrawable g = new GradientDrawable();
        g.setColor(bgColor);
        g.setCornerRadius(9 * d);
        tv.setBackground(g);
        return tv;
    }
}
