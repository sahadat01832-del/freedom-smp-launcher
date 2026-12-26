package org.freedomsmp.client;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.os.IBinder;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.TextView;
import android.widget.Toast;
import org.json.JSONObject;

/**
 * 10-Preset Bedrock + Java Controller Manager for Freedom SMP Launcher (v2.1.0).
 * Keeps the exact existing Default controller untouched as Preset #1 (id = 0).
 * Persists per-preset settings (size %, opacity %, sensitivity %, toggle sneak,
 * split-touch/crosshair, and dragged button coordinates) in SharedPreferences JSON
 * and applies them live into Rust TouchControls via callbacks.
 */
public final class FreedomControlsManager {
    public static final String PREFS = "freedom_controls_prefs";
    private static final String KEY_ACTIVE_PRESET = "active_ctrl_preset";
    private static final String KEY_PRESET_JSON_PREFIX = "ctrl_preset_cfg_";

    public static final class PresetDef {
        public final int id;
        public final String shortName;
        public final String name;
        public final String desc;
        public final String badge;

        PresetDef(int id, String shortName, String name, String desc, String badge) {
            this.id = id;
            this.shortName = shortName;
            this.name = name;
            this.desc = desc;
            this.badge = badge;
        }
    }

    public static final PresetDef[] PRESETS = {
        new PresetDef(0, "Default", "Default (Original)", "Exact original layout kept untouched", "DEFAULT"),
        new PresetDef(1, "Bedrock", "Full Bedrock", "Smooth joystick + Action/Jump/Crouch, tap-to-interact", "BEDROCK"),
        new PresetDef(2, "Classic D-Pad", "Bedrock Classic", "Classic 4-way D-Pad + tap-to-break/place", "CLASSIC"),
        new PresetDef(3, "Hybrid", "Bedrock + Java Hybrid", "Joystick + Attack/Use/Offhand (F)/Drop (Q)/Camera (F5)", "HYBRID"),
        new PresetDef(4, "PvP Claw", "PvP Sweat (4-5 Claw)", "Upper Attack/Use/Sprint/Crouch + Hotbar 1/2 + crosshair", "PVP"),
        new PresetDef(5, "Crystal", "Crystal & Anchor PvP", "Fast Crystal/Obsidian/Anchor cluster + Totem Swap (F)", "CPVP"),
        new PresetDef(6, "Mace/Wind", "Mace & Wind-Charge", "Paired Wind Charge (Use) + Heavy Smash (Attack) + Swap", "META"),
        new PresetDef(7, "Builder", "Speed Builder / Bridger", "Fast Place + Toggle Safe-Crouch + Pick-Block + Jump", "BUILD"),
        new PresetDef(8, "2-Thumb", "Casual 2-Thumb", "Spacious 2-thumb joystick, Auto-Jump, clean HUD", "CHILL"),
        new PresetDef(9, "Elytra", "Elytra & Parkour", "Firework Boost (Use), free-look, snap Jump, sprint-lock", "TRAVEL"),
        new PresetDef(10, "Old Default", "Old Default (Classic)", "Exact original classic MCPE look & D-Pad layout", "CLASSIC"),
    };

    public interface Callbacks {
        void onApplyPreset(int presetId);
        void onApplyConfigJson(String json);
        String getLiveLayoutJson();
    }

    private FreedomControlsManager() {}

    private static SharedPreferences prefs(Context ctx) {
        return ctx.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    public static int getActivePresetId(Context ctx) {
        int id = prefs(ctx).getInt(KEY_ACTIVE_PRESET, 0);
        return Math.max(0, Math.min(PRESETS.length - 1, id));
    }

    public static String getActivePresetShortName(Context ctx) {
        return PRESETS[getActivePresetId(ctx)].shortName;
    }

    public static JSONObject loadPresetConfig(Context ctx, int presetId) {
        String raw = prefs(ctx).getString(KEY_PRESET_JSON_PREFIX + presetId, "");
        try {
            if (raw != null && !raw.isEmpty()) return new JSONObject(raw);
        } catch (Throwable ignored) {}
        JSONObject def = new JSONObject();
        try {
            def.put("size_pct", 100);
            def.put("opacity_pct", 72);
            def.put("sensitivity_pct", 100);
            def.put("toggle_sneak", presetId == 7); // Safe-crouch default ON for Speed Builder
            def.put("split_touch", presetId != 1 && presetId != 2 && presetId != 8 && presetId != 10);
            def.put("positions", new JSONObject());
        } catch (Throwable ignored) {}
        return def;
    }

    public static void savePresetConfig(Context ctx, int presetId, JSONObject cfg) {
        prefs(ctx).edit()
                .putInt(KEY_ACTIVE_PRESET, presetId)
                .putString(KEY_PRESET_JSON_PREFIX + presetId, cfg.toString())
                .apply();
    }

    public static void resetPresetConfig(Context ctx, int presetId, Callbacks cb) {
        prefs(ctx).edit().remove(KEY_PRESET_JSON_PREFIX + presetId).apply();
        applyPreset(ctx, presetId, cb);
    }

    public static void applyPreset(Context ctx, int presetId, Callbacks cb) {
        int id = Math.max(0, Math.min(PRESETS.length - 1, presetId));
        prefs(ctx).edit().putInt(KEY_ACTIVE_PRESET, id).apply();
        if (cb != null) {
            cb.onApplyPreset(id);
            JSONObject cfg = loadPresetConfig(ctx, id);
            cb.onApplyConfigJson(cfg.toString());
        }
    }

    public static void applySavedOnBoot(Context ctx, Callbacks cb) {
        int id = getActivePresetId(ctx);
        if (id != 0 || prefs(ctx).contains(KEY_PRESET_JSON_PREFIX + "0")) {
            applyPreset(ctx, id, cb);
        }
    }

    /** Cycles to the next controller preset (used by Mini-Dock quick-switch). */
    public static int cyclePreset(Context ctx, Callbacks cb) {
        int next = (getActivePresetId(ctx) + 1) % PRESETS.length;
        applyPreset(ctx, next, cb);
        Toast.makeText(ctx, "Controller: " + PRESETS[next].name, Toast.LENGTH_SHORT).show();
        return next;
    }

    /**
     * Renders the compact 10-preset selector card embedded inside Tab 1 (Play & TPA)
     * and the standalone Controller Manager modal.
     */
    public static void renderCompactCard(
            final Activity activity,
            final LinearLayout container,
            final Callbacks cb,
            final Runnable onChanged) {
        renderCompactCard(activity, container, cb, onChanged, null);
    }

    public static void renderCompactCard(
            final Activity activity,
            final LinearLayout container,
            final Callbacks cb,
            final Runnable onChanged,
            final Runnable onBeforeOpenEditor) {
        final int activeId = getActivePresetId(activity);
        LinearLayout card = FreedomGlassKit.makeCard(activity, false);
        LinearLayout hdr = new LinearLayout(activity);
        hdr.setOrientation(LinearLayout.HORIZONTAL);
        hdr.setGravity(Gravity.CENTER_VERTICAL);

        TextView title = new TextView(activity);
        title.setText("Controls  •  " + PRESETS[activeId].shortName);
        title.setTextColor(FreedomGlassKit.TEXT);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.8f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        hdr.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        hdr.addView(FreedomGlassKit.makeSmallButton(activity, "Customize Layout", FreedomGlassKit.ICE, v -> {
            if (onBeforeOpenEditor != null) onBeforeOpenEditor.run();
            FreedomControlsEditorOverlay.show(activity, activeId, cb, onChanged);
        }));
        card.addView(hdr);

        android.widget.HorizontalScrollView hsv = new android.widget.HorizontalScrollView(activity);
        hsv.setHorizontalScrollBarEnabled(false);
        LinearLayout strip = new LinearLayout(activity);
        strip.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams slp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        slp.topMargin = FreedomGlassKit.dp(activity, 6);
        for (final PresetDef pd : PRESETS) {
            boolean sel = pd.id == activeId;
            Button btn = FreedomGlassKit.makeSmallButton(
                    activity,
                    pd.shortName,
                    sel ? FreedomGlassKit.GOLD : 0,
                    v -> {
                        applyPreset(activity, pd.id, cb);
                        FreedomGlassKit.showToast(activity, "Controls: " + pd.name, FreedomGlassKit.GOLD);
                        if (onChanged != null) onChanged.run();
                    });
            LinearLayout.LayoutParams blp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            blp.rightMargin = FreedomGlassKit.dp(activity, 5);
            strip.addView(btn, blp);
        }
        hsv.addView(strip);
        card.addView(hsv, slp);
        LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        clp.topMargin = FreedomGlassKit.dp(activity, 6);
        container.addView(card, clp);
    }

    /** Opens the standalone 10-Preset Controller Manager modal (called from Main Menu "Controls"). */
    public static void showManagerModal(final Activity activity, final Callbacks cb) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) return;
        View decor = activity.getWindow() != null ? activity.getWindow().getDecorView() : null;
        IBinder token = decor != null ? decor.getWindowToken() : null;
        if (token == null) return;
        final WindowManager wm = (WindowManager) activity.getSystemService(Context.WINDOW_SERVICE);
        if (wm == null) return;

        final FrameLayout scrim = new FrameLayout(activity);
        scrim.setBackgroundColor(0x99000000);
        scrim.setClickable(true);

        final LinearLayout panel = new LinearLayout(activity);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setPadding(StarkHudKit.dp(activity, 12), StarkHudKit.dp(activity, 10),
                StarkHudKit.dp(activity, 12), StarkHudKit.dp(activity, 10));
        panel.setBackground(StarkHudKit.panelBg(activity, StarkHudKit.COL_BG, StarkHudKit.COL_GOLD, 10f, true));
        panel.setClickable(true);

        final Runnable close = () -> {
            try { wm.removeView(scrim); } catch (Throwable ignored) {}
        };
        scrim.setOnClickListener(v -> close.run());

        LinearLayout hdr = new LinearLayout(activity);
        hdr.setOrientation(LinearLayout.HORIZONTAL);
        hdr.setGravity(Gravity.CENTER_VERTICAL);
        TextView title = new TextView(activity);
        title.setText("Controls  •  11 Presets");
        title.setTextColor(StarkHudKit.COL_GOLD_BRIGHT);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        hdr.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        hdr.addView(StarkHudKit.makeArmorSmallBtn(activity, "Close ✕", StarkHudKit.COL_CRIMSON, v -> close.run()));
        panel.addView(hdr);

        final ScrollView scroll = new ScrollView(activity);
        final LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);
        scroll.addView(body);
        LinearLayout.LayoutParams slp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f);
        slp.topMargin = StarkHudKit.dp(activity, 6);
        panel.addView(scroll, slp);

        final Runnable[] rebuild = new Runnable[1];
        rebuild[0] = () -> {
            body.removeAllViews();
            final int activeId = getActivePresetId(activity);
            for (final PresetDef pd : PRESETS) {
                boolean sel = pd.id == activeId;
                LinearLayout row = new LinearLayout(activity);
                row.setOrientation(LinearLayout.HORIZONTAL);
                row.setGravity(Gravity.CENTER_VERTICAL);
                row.setPadding(StarkHudKit.dp(activity, 8), StarkHudKit.dp(activity, 6),
                        StarkHudKit.dp(activity, 8), StarkHudKit.dp(activity, 6));
                row.setBackground(StarkHudKit.pillBg(
                        activity,
                        sel ? StarkHudKit.COL_PANEL_SEL : StarkHudKit.COL_PANEL,
                        sel ? StarkHudKit.COL_GOLD : StarkHudKit.COL_BORDER,
                        6f));

                LinearLayout info = new LinearLayout(activity);
                info.setOrientation(LinearLayout.VERTICAL);
                TextView nm = new TextView(activity);
                nm.setText((pd.id + 1) + ". " + pd.name + (sel ? "  [ACTIVE]" : ""));
                nm.setTextColor(sel ? StarkHudKit.COL_GOLD_BRIGHT : StarkHudKit.COL_TEXT);
                nm.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f);
                nm.setTypeface(Typeface.DEFAULT_BOLD);
                TextView ds = new TextView(activity);
                ds.setText(pd.desc);
                ds.setTextColor(StarkHudKit.COL_MUTED);
                ds.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.5f);
                info.addView(nm);
                info.addView(ds);
                row.addView(info, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

                Button useBtn = StarkHudKit.makeArmorSmallBtn(
                        activity, sel ? "EDIT" : "USE",
                        sel ? StarkHudKit.COL_CYAN : StarkHudKit.COL_EMERALD,
                        v -> {
                            if (sel) {
                                close.run();
                                FreedomControlsEditorOverlay.show(activity, pd.id, cb, null);
                            } else {
                                applyPreset(activity, pd.id, cb);
                                Toast.makeText(activity, "Active: " + pd.name, Toast.LENGTH_SHORT).show();
                                rebuild[0].run();
                            }
                        });
                row.addView(useBtn);

                LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                rlp.topMargin = StarkHudKit.dp(activity, 4);
                body.addView(row, rlp);
            }
        };
        rebuild[0].run();

        // Bottom actions bar: Edit Active | Reset Active
        LinearLayout foot = new LinearLayout(activity);
        foot.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams flp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        flp.topMargin = StarkHudKit.dp(activity, 6);
        Button editBtn = StarkHudKit.makeArmorBtn(activity, "Edit Active Layout", StarkHudKit.COL_CYAN, v -> {
            int cur = getActivePresetId(activity);
            close.run();
            FreedomControlsEditorOverlay.show(activity, cur, cb, null);
        });
        Button resetBtn = StarkHudKit.makeArmorBtn(activity, "Reset Preset", StarkHudKit.COL_ROSE, v -> {
            int cur = getActivePresetId(activity);
            resetPresetConfig(activity, cur, cb);
            Toast.makeText(activity, "Reset: " + PRESETS[cur].name, Toast.LENGTH_SHORT).show();
            rebuild[0].run();
        });
        LinearLayout.LayoutParams lp1 = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.3f);
        lp1.rightMargin = StarkHudKit.dp(activity, 6);
        foot.addView(editBtn, lp1);
        foot.addView(resetBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        panel.addView(foot, flp);

        int sw = activity.getResources().getDisplayMetrics().widthPixels;
        int sh = activity.getResources().getDisplayMetrics().heightPixels;
        int pw = Math.min(StarkHudKit.dp(activity, 520), (int) (sw * 0.84f));
        int ph = Math.min(StarkHudKit.dp(activity, 320), (int) (sh * 0.84f));
        FrameLayout.LayoutParams clp = new FrameLayout.LayoutParams(pw, ph, Gravity.CENTER);
        scrim.addView(panel, clp);

        WindowManager.LayoutParams wp = new WindowManager.LayoutParams(
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                        | WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
                PixelFormat.TRANSLUCENT);
        wp.token = token;
        try { wm.addView(scrim, wp); } catch (Throwable ignored) {}
    }
}
