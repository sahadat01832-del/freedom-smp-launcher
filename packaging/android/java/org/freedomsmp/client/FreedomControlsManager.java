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
        new PresetDef(11, "Anik PE", "Playz Anik PE", "Friend's PE Claw/PvP: W/A/S/D, Hotbar 1-9, Eat/Ely/Rocket/Spear/Mace", "CUSTOM"),
    };
    public static final int REQ_IMPORT_LAYOUT = 4402;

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

        Button importSm = FreedomGlassKit.makeSmallButton(activity, "Import", 0, v -> {
            launchLayoutImportPicker(activity);
        });
        LinearLayout.LayoutParams impLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        impLp.rightMargin = FreedomGlassKit.dp(activity, 5);
        hdr.addView(importSm, impLp);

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
        title.setText("Controls  •  12 Presets");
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

        // Bottom actions bar: Edit Active | Import | Reset Active
        LinearLayout foot = new LinearLayout(activity);
        foot.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams flp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        flp.topMargin = StarkHudKit.dp(activity, 6);
        Button editBtn = StarkHudKit.makeArmorBtn(activity, "Edit Active", StarkHudKit.COL_CYAN, v -> {
            int cur = getActivePresetId(activity);
            close.run();
            FreedomControlsEditorOverlay.show(activity, cur, cb, null);
        });
        Button importBtn = StarkHudKit.makeArmorBtn(activity, "Import JSON/ZIP", StarkHudKit.COL_GOLD, v -> {
            launchLayoutImportPicker(activity);
        });
        Button resetBtn = StarkHudKit.makeArmorBtn(activity, "Reset", StarkHudKit.COL_ROSE, v -> {
            int cur = getActivePresetId(activity);
            resetPresetConfig(activity, cur, cb);
            FreedomGlassKit.showToast(activity, "Reset: " + PRESETS[cur].name, FreedomGlassKit.GOLD);
            rebuild[0].run();
        });
        LinearLayout.LayoutParams lp1 = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.15f);
        lp1.rightMargin = StarkHudKit.dp(activity, 5);
        LinearLayout.LayoutParams lp2 = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.15f);
        lp2.rightMargin = StarkHudKit.dp(activity, 5);
        foot.addView(editBtn, lp1);
        foot.addView(importBtn, lp2);
        foot.addView(resetBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 0.8f));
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

    /** Launches Android document picker to import a Pojav/Zalith control .json or .zip layout. */
    public static void launchLayoutImportPicker(Activity activity) {
        if (activity == null || activity.isFinishing()) return;
        try {
            android.content.Intent intent = new android.content.Intent(android.content.Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(android.content.Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            intent.putExtra(android.content.Intent.EXTRA_MIME_TYPES,
                    new String[]{"application/json", "application/zip", "text/plain", "application/octet-stream"});
            activity.startActivityForResult(intent, REQ_IMPORT_LAYOUT);
        } catch (Throwable err) {
            FreedomGlassKit.showToast(activity, "File picker unavailable", FreedomGlassKit.CORAL);
        }
    }

    /** Reads an imported Pojav/Zalith .json or .zip layout off the UI thread and applies it to Preset #12. */
    public static void handleImportedLayoutUri(
            final Activity activity, final android.net.Uri uri, final Callbacks cb) {
        if (activity == null || uri == null) return;
        Thread t = new Thread(() -> {
            try {
                String jsonText = readLayoutJsonFromUri(activity, uri);
                if (jsonText == null || jsonText.trim().isEmpty()) {
                    activity.runOnUiThread(() ->
                            FreedomGlassKit.showToast(activity, "No layout.json found in file", FreedomGlassKit.CORAL));
                    return;
                }
                JSONObject root = new JSONObject(jsonText);
                JSONObject cfg;
                int importedCount = 0;
                if (root.has("mControlDataList") || root.has("controlDataList")) {
                    org.json.JSONArray list = root.optJSONArray("mControlDataList");
                    if (list == null) list = root.optJSONArray("controlDataList");
                    cfg = convertPojavLayoutToConfig(list);
                    importedCount = list != null ? list.length() : 0;
                } else {
                    cfg = root;
                    JSONObject pos = root.optJSONObject("positions");
                    importedCount = pos != null ? pos.length() : 1;
                }
                final int targetPreset = 11; // Preset #12 (Playz Anik PE / Imported Custom)
                savePresetConfig(activity, targetPreset, cfg);
                prefs(activity).edit().putString("imported_layout_raw_json", jsonText).apply();
                final int finalCount = importedCount;
                activity.runOnUiThread(() -> {
                    if (cb != null) {
                        cb.onApplyPreset(targetPreset);
                        cb.onApplyConfigJson(cfg.toString());
                    }
                    FreedomGlassKit.showToast(activity,
                            "Imported layout (" + finalCount + " controls) into #12!",
                            FreedomGlassKit.EMERALD);
                });
            } catch (Throwable err) {
                activity.runOnUiThread(() ->
                        FreedomGlassKit.showToast(activity, "Invalid layout file: " + err.getMessage(),
                                FreedomGlassKit.CORAL));
            }
        }, "freedom-layout-import");
        t.setDaemon(true);
        t.start();
    }

    private static String readLayoutJsonFromUri(Context ctx, android.net.Uri uri) throws Exception {
        byte[] data;
        try (java.io.InputStream is = ctx.getContentResolver().openInputStream(uri)) {
            if (is == null) return null;
            java.io.ByteArrayOutputStream bos = new java.io.ByteArrayOutputStream();
            byte[] buf = new byte[4096];
            int n;
            int maxBytes = 2 * 1024 * 1024;
            while ((n = is.read(buf)) > 0 && bos.size() < maxBytes) {
                bos.write(buf, 0, n);
            }
            data = bos.toByteArray();
        }
        // Detect ZIP magic header (PK\x03\x04)
        if (data.length >= 4 && data[0] == 0x50 && data[1] == 0x4B && data[2] == 0x03 && data[3] == 0x04) {
            try (java.util.zip.ZipInputStream zis = new java.util.zip.ZipInputStream(new java.io.ByteArrayInputStream(data))) {
                java.util.zip.ZipEntry entry;
                String firstJson = null;
                while ((entry = zis.getNextEntry()) != null) {
                    if (entry.isDirectory()) continue;
                    String nm = entry.getName().toLowerCase(java.util.Locale.ROOT);
                    if (nm.endsWith(".json")) {
                        java.io.ByteArrayOutputStream bos = new java.io.ByteArrayOutputStream();
                        byte[] buf = new byte[4096];
                        int n;
                        while ((n = zis.read(buf)) > 0 && bos.size() < 2 * 1024 * 1024) {
                            bos.write(buf, 0, n);
                        }
                        String content = bos.toString("UTF-8");
                        if (nm.endsWith("layout.json")) return content;
                        if (firstJson == null) firstJson = content;
                    }
                }
                return firstJson;
            }
        }
        return new String(data, "UTF-8");
    }

    private static double parsePojavCoord(JSONObject item, String key, String fallbackKey, double def) {
        Object raw = item.has(key) ? item.opt(key) : item.opt(fallbackKey);
        if (raw instanceof Number) return ((Number) raw).doubleValue();
        if (raw instanceof String) {
            String s = ((String) raw).trim();
            java.util.regex.Matcher m = java.util.regex.Pattern.compile("(-?\\d+(?:\\.\\d+)?)").matcher(s);
            if (m.find()) {
                try {
                    double v = Double.parseDouble(m.group(1));
                    // Handle percentages or 0..1 ratios cleanly
                    if (v > 1.0 && v <= 100.0 && s.contains("%")) return v / 100.0;
                    return v;
                } catch (Throwable ignored) {}
            }
        }
        return def;
    }

    private static JSONObject convertPojavLayoutToConfig(org.json.JSONArray list) throws Exception {
        JSONObject cfg = new JSONObject();
        JSONObject positions = new JSONObject();
        float opacitySum = 0f;
        int opacityCount = 0;
        boolean toggleSneak = false;
        if (list != null) {
            for (int i = 0; i < list.length(); i++) {
                JSONObject item = list.optJSONObject(i);
                if (item == null) continue;
                double nx = parsePojavCoord(item, "dynamicX", "nx", 0.5);
                double ny = parsePojavCoord(item, "dynamicY", "ny", 0.5);
                nx = Math.max(0.04, Math.min(0.96, nx));
                ny = Math.max(0.05, Math.min(0.95, ny));
                float op = (float) item.optDouble("opacity", -1.0);
                if (op >= 0.05f && op <= 1.0f) {
                    opacitySum += op;
                    opacityCount++;
                }
                org.json.JSONArray keys = item.optJSONArray("keycodes");
                if (keys != null && keys.length() > 0) {
                    int kc = keys.optInt(0, 0);
                    org.json.JSONArray pos = new org.json.JSONArray().put(nx).put(ny);
                    if (kc == 62) positions.put("c_1", pos);      // Space -> Jump
                    else if (kc == 59) {                          // Shift -> Sneak
                        positions.put("c_2", pos);
                        if (item.optBoolean("isToggle", false)) toggleSneak = true;
                    } else if (kc == 46) positions.put("c_3", pos); // R -> Sprint
                    else if (kc == -3) positions.put("c_4", pos); // LMB -> Attack
                    else if (kc == -4) positions.put("c_5", pos); // RMB -> Use
                    else if (kc == 34) positions.put("c_10", pos);// F -> Offhand
                    else if (kc == 33) positions.put("c_6", pos); // E -> Inventory
                    else if (kc == 48) positions.put("c_7", pos); // T -> Chat
                    else if (kc == 111) positions.put("c_8", pos);// Esc -> Pause
                }
            }
        }
        int avgOp = opacityCount > 0 ? Math.max(25, Math.min(100, Math.round((opacitySum / opacityCount) * 100f))) : 72;
        cfg.put("size_pct", 100);
        cfg.put("opacity_pct", avgOp);
        cfg.put("sensitivity_pct", 100);
        cfg.put("toggle_sneak", toggleSneak);
        cfg.put("split_touch", true);
        cfg.put("positions", positions);
        return cfg;
    }
}
