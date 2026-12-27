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
        new PresetDef(12, "Dual Hotbar", "Dual-Side Hotbar Pro", "Left joystick + 3 hotbar up, Right 3 hotbar + Mid Place, 1-click Switch+Attack", "PRO"),
    };
    public static final int REQ_IMPORT_LAYOUT = 4402;
    private static int activeCtrlSubTab = 0; // 0=Presets, 1=Hotbar Actions, 2=Gamepad & Input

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
            def.put("dual_hotbar_mode", 0); // 0=Switcher (default), 1=Real Hotbar
            def.put("dual_show_badges", true);
            def.put("dual_show_full_bottom", false);
            def.put("auto_jump", presetId == 8);
            def.put("dynamic_joystick", presetId != 2 && presetId != 10 && presetId != 11);
            def.put("snap_to_grid", false);
            org.json.JSONArray acts = new org.json.JSONArray();
            for (int i = 0; i < 9; i++) {
                acts.put(presetId == 12 ? 1 : 0); // Preset #13 defaults to 1-click Switch + Attack
            }
            def.put("hotbar_tap_actions", acts);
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

    public static String getUiStateSignature(Context ctx) {
        int id = getActivePresetId(ctx);
        JSONObject cfg = loadPresetConfig(ctx, id);
        return id + ":" + activeCtrlSubTab + ":" + cfg.optInt("dual_hotbar_mode", 0)
                + ":" + cfg.optBoolean("dual_show_badges", true)
                + ":" + cfg.optBoolean("dual_show_full_bottom", false)
                + ":" + cfg.optString("hotbar_tap_actions", "");
    }

    public static int getHotbarTapAction(JSONObject cfg, int slotIdx) {
        if (slotIdx < 0 || slotIdx > 8) return 0;
        org.json.JSONArray arr = cfg.optJSONArray("hotbar_tap_actions");
        if (arr != null && slotIdx < arr.length()) {
            return Math.max(0, Math.min(2, arr.optInt(slotIdx, 0)));
        }
        return 0;
    }

    public static void setHotbarTapAction(JSONObject cfg, int slotIdx, int action) {
        if (slotIdx < 0 || slotIdx > 8) return;
        try {
            org.json.JSONArray arr = cfg.optJSONArray("hotbar_tap_actions");
            if (arr == null) {
                arr = new org.json.JSONArray();
                for (int i = 0; i < 9; i++) arr.put(0);
            }
            while (arr.length() < 9) arr.put(0);
            arr.put(slotIdx, Math.max(0, Math.min(2, action)));
            cfg.put("hotbar_tap_actions", arr);
        } catch (Throwable ignored) {}
    }

    public static void setAllHotbarTapActions(JSONObject cfg, int action) {
        try {
            org.json.JSONArray arr = new org.json.JSONArray();
            int clamped = Math.max(0, Math.min(2, action));
            for (int i = 0; i < 9; i++) arr.put(clamped);
            cfg.put("hotbar_tap_actions", arr);
        } catch (Throwable ignored) {}
    }

    private static void saveAndPush(Context ctx, int presetId, JSONObject cfg, Callbacks cb) {
        savePresetConfig(ctx, presetId, cfg);
        if (cb != null) cb.onApplyConfigJson(cfg.toString());
    }

    /**
     * Brand-new unified Controller section inside the Floating Command Hub (v2.3.3).
     * 3 clean sub-tabs: Touch Presets (13) | Hotbar Actions | Gamepad / BT & Input.
     */
    public static void renderUnifiedControllerTab(
            final Activity activity,
            final LinearLayout container,
            final Callbacks cb,
            final Runnable onChanged,
            final Runnable onBeforeOpenEditor) {
        container.removeAllViews();
        final int activeId = getActivePresetId(activity);
        final JSONObject cfg = loadPresetConfig(activity, activeId);

        LinearLayout subSeg = FreedomGlassKit.makeSegmentedBar(
                activity,
                new String[]{"Touch Presets (13)", "Hotbar Actions", "Gamepad & Input"},
                activeCtrlSubTab,
                new FreedomGlassKit.SegmentCallback() {
                    @Override public void onSelect(int index) {
                        activeCtrlSubTab = index;
                        renderUnifiedControllerTab(activity, container, cb, onChanged, onBeforeOpenEditor);
                    }
                });
        container.addView(subSeg);

        final Runnable refreshSelf = () ->
                renderUnifiedControllerTab(activity, container, cb, onChanged, onBeforeOpenEditor);

        if (activeCtrlSubTab == 0) {
            // Inline toggles for Active Preset #13 (Dual-Side Hotbar Pro)
            if (activeId == 12) {
                LinearLayout proCard = FreedomGlassKit.makeCard(activity, true);
                TextView pLbl = new TextView(activity);
                pLbl.setText("Dual-Side Hotbar Pro — Quick Controls");
                pLbl.setTextColor(FreedomGlassKit.GOLD_BRIGHT);
                pLbl.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.2f);
                pLbl.setTypeface(Typeface.DEFAULT_BOLD);
                proCard.addView(pLbl);

                int dMode = cfg.optInt("dual_hotbar_mode", 0);
                LinearLayout modeRow = FreedomGlassKit.makeSegmentedBar(
                        activity,
                        new String[]{"Switcher Mode", "Real Hotbar (Icons)"},
                        dMode == 1 ? 1 : 0,
                        idx -> {
                            try { cfg.put("dual_hotbar_mode", idx); } catch (Throwable ignored) {}
                            saveAndPush(activity, activeId, cfg, cb);
                            FreedomGlassKit.showToast(activity,
                                    idx == 1 ? "Real Hotbar: Live Items" : "Switcher Mode",
                                    FreedomGlassKit.ICE);
                            refreshSelf.run();
                        });
                LinearLayout.LayoutParams mLp = new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                mLp.topMargin = FreedomGlassKit.dp(activity, 6);
                proCard.addView(modeRow, mLp);

                int firstAct = getHotbarTapAction(cfg, 0);
                LinearLayout actRow = FreedomGlassKit.makeSegmentedBar(
                        activity,
                        new String[]{"Switch Only", "Switch + Attack", "Switch + Use"},
                        firstAct,
                        idx -> {
                            setAllHotbarTapActions(cfg, idx);
                            saveAndPush(activity, activeId, cfg, cb);
                            String[] names = {"Switch Only", "1-Click Switch + Attack", "1-Click Switch + Use"};
                            FreedomGlassKit.showToast(activity, names[idx], FreedomGlassKit.EMERALD);
                            refreshSelf.run();
                        });
                LinearLayout.LayoutParams aLp = new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                aLp.topMargin = FreedomGlassKit.dp(activity, 5);
                proCard.addView(actRow, aLp);

                LinearLayout.LayoutParams pcLp = new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                pcLp.topMargin = FreedomGlassKit.dp(activity, 7);
                container.addView(proCard, pcLp);
            }

            // Compact 2-column preset grid for ALL 13 presets (0..12)
            for (int i = 0; i < PRESETS.length; i += 2) {
                LinearLayout row = new LinearLayout(activity);
                row.setOrientation(LinearLayout.HORIZONTAL);
                LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                rlp.topMargin = FreedomGlassKit.dp(activity, 6);
                for (int col = 0; col < 2; col++) {
                    int idx = i + col;
                    LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(
                            0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
                    if (col == 0) clp.rightMargin = FreedomGlassKit.dp(activity, 6);
                    if (idx < PRESETS.length) {
                        final PresetDef pd = PRESETS[idx];
                        final boolean sel = pd.id == activeId;
                        LinearLayout card = FreedomGlassKit.makeCard(activity, sel);
                        TextView nm = new TextView(activity);
                        nm.setText((pd.id + 1) + ". " + pd.name + (sel ? "  ✓" : ""));
                        nm.setTextColor(sel ? FreedomGlassKit.GOLD_BRIGHT : FreedomGlassKit.TEXT);
                        nm.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.2f);
                        nm.setTypeface(Typeface.DEFAULT_BOLD);
                        nm.setSingleLine(true);
                        TextView ds = new TextView(activity);
                        ds.setText(pd.desc);
                        ds.setTextColor(FreedomGlassKit.TEXT_SEC);
                        ds.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.8f);
                        ds.setMaxLines(2);
                        card.addView(nm);
                        card.addView(ds);
                        card.setOnClickListener(v -> {
                            applyPreset(activity, pd.id, cb);
                            FreedomGlassKit.showToast(activity, "Active: " + pd.name, FreedomGlassKit.GOLD);
                            refreshSelf.run();
                        });
                        row.addView(card, clp);
                    } else {
                        row.addView(new android.view.View(activity), clp);
                    }
                }
                container.addView(row, rlp);
            }

            // Bottom action bar: Edit All Buttons (Drag) | Import .JSON/.ZIP | Reset Preset
            LinearLayout foot = new LinearLayout(activity);
            foot.setOrientation(LinearLayout.HORIZONTAL);
            LinearLayout.LayoutParams flp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            flp.topMargin = FreedomGlassKit.dp(activity, 9);
            Button editBtn = FreedomGlassKit.makeButton(activity, "Edit All Buttons (Drag)", FreedomGlassKit.ICE, v -> {
                if (onBeforeOpenEditor != null) onBeforeOpenEditor.run();
                FreedomControlsEditorOverlay.show(activity, getActivePresetId(activity), cb, onChanged);
            });
            Button impBtn = FreedomGlassKit.makeButton(activity, "Import .JSON/.ZIP", FreedomGlassKit.GOLD, v ->
                    launchLayoutImportPicker(activity));
            Button rstBtn = FreedomGlassKit.makeButton(activity, "Reset", FreedomGlassKit.CORAL, v -> {
                int cur = getActivePresetId(activity);
                resetPresetConfig(activity, cur, cb);
                FreedomGlassKit.showToast(activity, "Reset: " + PRESETS[cur].name, FreedomGlassKit.GOLD);
                refreshSelf.run();
            });
            LinearLayout.LayoutParams lp1 = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.35f);
            lp1.rightMargin = FreedomGlassKit.dp(activity, 5);
            LinearLayout.LayoutParams lp2 = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.15f);
            lp2.rightMargin = FreedomGlassKit.dp(activity, 5);
            foot.addView(editBtn, lp1);
            foot.addView(impBtn, lp2);
            foot.addView(rstBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 0.7f));
            container.addView(foot, flp);

        } else if (activeCtrlSubTab == 1) {
            // Sub-Tab 2: Hotbar Actions (Global + Per-Slot Overrides + Dual Mode Options)
            container.addView(FreedomGlassKit.makeSectionLabel(activity, "GLOBAL HOTBAR TAP DEFAULT (ALL 9 SLOTS)"));
            int gAct = getHotbarTapAction(cfg, 0);
            container.addView(FreedomGlassKit.makeSegmentedBar(
                    activity,
                    new String[]{"Switch Only", "Switch + Attack", "Switch + Use"},
                    gAct,
                    idx -> {
                        setAllHotbarTapActions(cfg, idx);
                        saveAndPush(activity, activeId, cfg, cb);
                        refreshSelf.run();
                    }));

            container.addView(FreedomGlassKit.makeSectionLabel(activity, "DUAL-SIDE HOTBAR DISPLAY"));
            LinearLayout optRow = new LinearLayout(activity);
            optRow.setOrientation(LinearLayout.HORIZONTAL);
            int dMode = cfg.optInt("dual_hotbar_mode", 0);
            boolean showBadges = cfg.optBoolean("dual_show_badges", true);
            boolean showFullBottom = cfg.optBoolean("dual_show_full_bottom", false);
            Button modeBtn = FreedomGlassKit.makeSmallButton(
                    activity, dMode == 1 ? "Mode: Real Hotbar" : "Mode: Switcher",
                    dMode == 1 ? FreedomGlassKit.ICE : 0,
                    v -> {
                        try { cfg.put("dual_hotbar_mode", dMode == 1 ? 0 : 1); } catch (Throwable ignored) {}
                        saveAndPush(activity, activeId, cfg, cb);
                        refreshSelf.run();
                    });
            Button badgeBtn = FreedomGlassKit.makeSmallButton(
                    activity, showBadges ? "Badges: ON" : "Badges: OFF",
                    showBadges ? FreedomGlassKit.EMERALD : 0,
                    v -> {
                        try { cfg.put("dual_show_badges", !showBadges); } catch (Throwable ignored) {}
                        saveAndPush(activity, activeId, cfg, cb);
                        refreshSelf.run();
                    });
            Button fullBtn = FreedomGlassKit.makeSmallButton(
                    activity, showFullBottom ? "Bottom 1-9: ON" : "Bottom: 7-9",
                    showFullBottom ? FreedomGlassKit.GOLD : 0,
                    v -> {
                        try { cfg.put("dual_show_full_bottom", !showFullBottom); } catch (Throwable ignored) {}
                        saveAndPush(activity, activeId, cfg, cb);
                        refreshSelf.run();
                    });
            LinearLayout.LayoutParams oLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            oLp.rightMargin = FreedomGlassKit.dp(activity, 5);
            optRow.addView(modeBtn, oLp);
            optRow.addView(badgeBtn, oLp);
            optRow.addView(fullBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
            container.addView(optRow);

            container.addView(FreedomGlassKit.makeSectionLabel(activity, "PER-SLOT OVERRIDES (SLOTS 1–9)"));
            for (int s = 0; s < 9; s++) {
                final int slot = s;
                final int curAct = getHotbarTapAction(cfg, slot);
                LinearLayout sRow = new LinearLayout(activity);
                sRow.setOrientation(LinearLayout.HORIZONTAL);
                sRow.setGravity(Gravity.CENTER_VERTICAL);
                sRow.setPadding(FreedomGlassKit.dp(activity, 10), FreedomGlassKit.dp(activity, 5),
                        FreedomGlassKit.dp(activity, 8), FreedomGlassKit.dp(activity, 5));
                sRow.setBackground(FreedomGlassKit.cardBg(activity, false));
                TextView sl = new TextView(activity);
                sl.setText("Slot " + (slot + 1) + (slot < 3 ? "  (Left)" : (slot < 6 ? "  (Right)" : "  (Bottom)")));
                sl.setTextColor(FreedomGlassKit.TEXT);
                sl.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.2f);
                sl.setTypeface(Typeface.DEFAULT_BOLD);
                sRow.addView(sl, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

                String[] labels = {"Switch", "ATK", "USE"};
                int[] cols = {FreedomGlassKit.GOLD, FreedomGlassKit.CORAL, FreedomGlassKit.ICE};
                for (int a = 0; a < 3; a++) {
                    final int actIdx = a;
                    boolean sel = curAct == a;
                    Button ab = FreedomGlassKit.makeSmallButton(activity, labels[a], sel ? cols[a] : 0, v -> {
                        setHotbarTapAction(cfg, slot, actIdx);
                        saveAndPush(activity, activeId, cfg, cb);
                        refreshSelf.run();
                    });
                    LinearLayout.LayoutParams abLp = new LinearLayout.LayoutParams(
                            ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                    if (a < 2) abLp.rightMargin = FreedomGlassKit.dp(activity, 4);
                    sRow.addView(ab, abLp);
                }
                LinearLayout.LayoutParams srLp = new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                srLp.topMargin = FreedomGlassKit.dp(activity, 4);
                container.addView(sRow, srLp);
            }

        } else {
            // Sub-Tab 3: Gamepad / BT & All Input Settings
            container.addView(FreedomGlassKit.makeSectionLabel(activity, "TOUCH & CAMERA TUNING"));
            addSliderCard(activity, container, "Global Button Size", "%", 50, 150,
                    cfg.optInt("size_pct", 100), FreedomGlassKit.GOLD, val -> {
                        try { cfg.put("size_pct", val); } catch (Throwable ignored) {}
                        saveAndPush(activity, activeId, cfg, cb);
                    });
            addSliderCard(activity, container, "Global Button Opacity", "%", 20, 100,
                    cfg.optInt("opacity_pct", 72), FreedomGlassKit.ICE, val -> {
                        try { cfg.put("opacity_pct", val); } catch (Throwable ignored) {}
                        saveAndPush(activity, activeId, cfg, cb);
                    });
            addSliderCard(activity, container, "Camera Sensitivity", "%", 25, 250,
                    cfg.optInt("sensitivity_pct", 100), FreedomGlassKit.EMERALD, val -> {
                        try { cfg.put("sensitivity_pct", val); } catch (Throwable ignored) {}
                        saveAndPush(activity, activeId, cfg, cb);
                    });

            container.addView(FreedomGlassKit.makeSectionLabel(activity, "MOVEMENT & AIM TOGGLES"));
            LinearLayout tRow1 = new LinearLayout(activity);
            tRow1.setOrientation(LinearLayout.HORIZONTAL);
            boolean togSneak = cfg.optBoolean("toggle_sneak", false);
            boolean autoJump = cfg.optBoolean("auto_jump", false);
            boolean splitTouch = cfg.optBoolean("split_touch", true);
            boolean dynJoy = cfg.optBoolean("dynamic_joystick", true);

            tRow1.addView(makeToggleChip(activity, "Toggle Sneak", togSneak, v -> {
                try { cfg.put("toggle_sneak", !togSneak); } catch (Throwable ignored) {}
                saveAndPush(activity, activeId, cfg, cb);
                refreshSelf.run();
            }), chipLp(activity, true));
            tRow1.addView(makeToggleChip(activity, "Auto-Jump", autoJump, v -> {
                try { cfg.put("auto_jump", !autoJump); } catch (Throwable ignored) {}
                saveAndPush(activity, activeId, cfg, cb);
                refreshSelf.run();
            }), chipLp(activity, false));
            container.addView(tRow1);

            LinearLayout tRow2 = new LinearLayout(activity);
            tRow2.setOrientation(LinearLayout.HORIZONTAL);
            LinearLayout.LayoutParams t2Lp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            t2Lp.topMargin = FreedomGlassKit.dp(activity, 5);
            tRow2.addView(makeToggleChip(activity, splitTouch ? "Aim: Crosshair" : "Aim: Tap", splitTouch, v -> {
                try { cfg.put("split_touch", !splitTouch); } catch (Throwable ignored) {}
                saveAndPush(activity, activeId, cfg, cb);
                refreshSelf.run();
            }), chipLp(activity, true));
            tRow2.addView(makeToggleChip(activity, dynJoy ? "Joystick: Follow" : "Joystick: Fixed", dynJoy, v -> {
                try { cfg.put("dynamic_joystick", !dynJoy); } catch (Throwable ignored) {}
                saveAndPush(activity, activeId, cfg, cb);
                refreshSelf.run();
            }), chipLp(activity, false));
            container.addView(tRow2, t2Lp);

            container.addView(FreedomGlassKit.makeSectionLabel(activity, "PHYSICAL BLUETOOTH / USB GAMEPAD"));
            SharedPreferences sp = prefs(activity);
            addSliderCard(activity, container, "Gamepad Stick Deadzone", "%", 5, 35,
                    sp.getInt("gamepad_deadzone_pct", 15), FreedomGlassKit.GOLD, val ->
                            sp.edit().putInt("gamepad_deadzone_pct", val).apply());
            addSliderCard(activity, container, "Gamepad Look Sensitivity", "%", 25, 250,
                    sp.getInt("gamepad_sens_pct", 100), FreedomGlassKit.ICE, val ->
                            sp.edit().putInt("gamepad_sens_pct", val).apply());

            container.addView(FreedomGlassKit.makeSectionLabel(activity, "CUSTOM LAYOUT IMPORT (POJAV / ZALITH)"));
            LinearLayout impCard = FreedomGlassKit.makeCard(activity, false);
            TextView impInfo = new TextView(activity);
            impInfo.setText("Import any Pojav / Zalith .json or .zip control layout directly into Preset #12 without rebuilding.");
            impInfo.setTextColor(FreedomGlassKit.TEXT_SEC);
            impInfo.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.6f);
            impCard.addView(impInfo);
            Button impBtn2 = FreedomGlassKit.makeButton(activity, "Import Layout (.json / .zip)", FreedomGlassKit.GOLD, v ->
                    launchLayoutImportPicker(activity));
            LinearLayout.LayoutParams ibLp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            ibLp.topMargin = FreedomGlassKit.dp(activity, 6);
            impCard.addView(impBtn2, ibLp);
            container.addView(impCard);
        }
    }

    private interface IntCb { void onVal(int val); }

    private static void addSliderCard(
            Activity activity, LinearLayout parent, String title, String unit,
            int min, int max, int cur, int accent, final IntCb cb) {
        LinearLayout card = FreedomGlassKit.makeCard(activity, false);
        LinearLayout hdr = new LinearLayout(activity);
        hdr.setOrientation(LinearLayout.HORIZONTAL);
        TextView tTv = new TextView(activity);
        tTv.setText(title);
        tTv.setTextColor(FreedomGlassKit.TEXT);
        tTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.2f);
        tTv.setTypeface(Typeface.DEFAULT_BOLD);
        final TextView vTv = new TextView(activity);
        vTv.setText(cur + unit);
        vTv.setTextColor(accent);
        vTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.2f);
        vTv.setTypeface(Typeface.DEFAULT_BOLD);
        hdr.addView(tTv, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        hdr.addView(vTv);
        card.addView(hdr);

        android.widget.SeekBar sb = new android.widget.SeekBar(activity);
        FreedomGlassKit.styleSeekBar(sb, accent);
        sb.setMax(max - min);
        sb.setProgress(Math.max(0, Math.min(max - min, cur - min)));
        sb.setOnSeekBarChangeListener(new android.widget.SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(android.widget.SeekBar s, int p, boolean fromUser) {
                vTv.setText((min + p) + unit);
            }
            @Override public void onStartTrackingTouch(android.widget.SeekBar s) {}
            @Override public void onStopTrackingTouch(android.widget.SeekBar s) {
                if (cb != null) cb.onVal(min + s.getProgress());
            }
        });
        card.addView(sb);
        LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        cLp.topMargin = FreedomGlassKit.dp(activity, 5);
        parent.addView(card, cLp);
    }

    private static Button makeToggleChip(Activity activity, String label, boolean on, android.view.View.OnClickListener click) {
        return FreedomGlassKit.makeSmallButton(
                activity, label + (on ? " • ON" : " • OFF"),
                on ? FreedomGlassKit.EMERALD : 0, click);
    }

    private static LinearLayout.LayoutParams chipLp(Activity activity, boolean addRight) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        if (addRight) lp.rightMargin = FreedomGlassKit.dp(activity, 6);
        return lp;
    }

    /**
     * Renders the compact preset selector card (kept for compatibility).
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
        title.setText("Controls  •  13 Presets");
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
