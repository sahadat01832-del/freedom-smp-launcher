package org.freedomsmp.client;

import android.app.Activity;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.DashPathEffect;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.os.IBinder;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Universal Easy-to-Use Drag-and-Drop Layout Studio (v2.3.3).
 * - Every visible button of ALL 13 presets (0..12) is 100% movable, resizable & opacity-tunable.
 * - Clean dashed drag boxes, bright gold selection highlight, optional faint alignment Snap Grid.
 * - Single slim bottom inspector bar: Selected Label, Hotbar Tap Action
 *   (Switch Only | Switch + Attack | Switch + Use), Size (50%-160%), Opacity (15%-100%),
 *   Apply to All toggle, Snap Grid, Reset, Cancel & emerald Save.
 */
public final class FreedomControlsEditorOverlay {
    private static final class DraggableNode {
        final String id;
        final String label;
        final int hotbarSlot; // 0..8 for hotbar/slot buttons, -1 otherwise
        float cx;
        float cy;
        float baseSize;
        int sizePct;    // 50..160 per-button size override
        int opacityPct; // 15..100 per-button opacity override

        DraggableNode(String id, String label, float cx, float cy, float baseSize, int sizePct, int opacityPct, int hotbarSlot) {
            this.id = id;
            this.label = shortLabel(label);
            this.cx = cx;
            this.cy = cy;
            this.baseSize = baseSize;
            this.sizePct = sizePct;
            this.opacityPct = opacityPct;
            this.hotbarSlot = hotbarSlot;
        }
    }

    private static String shortLabel(String raw) {
        if (raw == null || raw.trim().isEmpty()) return "BTN";
        String l = raw.toLowerCase();
        if (l.contains("move")) return "MOVE";
        if (l.contains("jump")) return "JUMP";
        if (l.contains("sneak")) return "SNK";
        if (l.contains("sprint")) return "SPR";
        if (l.contains("attack")) return "ATK";
        if (l.contains("use")) return "USE";
        if (l.contains("offhand") || l.contains("swap")) return "SWAP";
        if (l.contains("shield")) return "SHD";
        if (l.contains("inv")) return "INV";
        if (l.contains("pause")) return "||";
        if (l.contains("chat")) return "MSG";
        if (l.contains("set")) return "SET";
        if (l.contains("debug")) return "F3";
        if (l.contains("persp")) return "F5";
        return raw.length() > 5 ? raw.substring(0, 5).toUpperCase() : raw.toUpperCase();
    }

    private FreedomControlsEditorOverlay() {}

    public static void show(
            final Activity activity,
            final int presetId,
            final FreedomControlsManager.Callbacks cb,
            final Runnable onClosed) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) return;
        View decor = activity.getWindow() != null ? activity.getWindow().getDecorView() : null;
        IBinder token = decor != null ? decor.getWindowToken() : null;
        if (token == null) return;
        final WindowManager wm = (WindowManager) activity.getSystemService(Context.WINDOW_SERVICE);
        if (wm == null) return;

        final JSONObject cfg = FreedomControlsManager.loadPresetConfig(activity, presetId);
        final int[] globalSizePct = {Math.max(50, Math.min(160, cfg.optInt("size_pct", 100)))};
        final int[] globalOpacityPct = {Math.max(15, Math.min(100, cfg.optInt("opacity_pct", 72)))};
        final int[] sensPct = {Math.max(25, Math.min(250, cfg.optInt("sensitivity_pct", 100)))};
        final boolean[] toggleSneak = {cfg.optBoolean("toggle_sneak", presetId == 7)};
        final boolean[] splitTouch = {cfg.optBoolean("split_touch", presetId != 1 && presetId != 2 && presetId != 8 && presetId != 10)};
        final boolean[] snapGrid = {cfg.optBoolean("snap_to_grid", false)};
        final boolean[] applyAll = {false};

        final List<DraggableNode> nodes = loadInitialNodes(presetId, cb, cfg, globalSizePct[0], globalOpacityPct[0]);
        final DraggableNode[] selectedRef = {nodes.isEmpty() ? null : nodes.get(0)};

        final FrameLayout root = new FrameLayout(activity);
        root.setBackgroundColor(0x5506090F);

        final TextView selLabelTv = new TextView(activity);
        final LinearLayout tapActionRow = new LinearLayout(activity);
        final TextView sizeTv = new TextView(activity);
        final SeekBar sizeSb = new SeekBar(activity);
        final TextView opTv = new TextView(activity);
        final SeekBar opSb = new SeekBar(activity);
        final boolean[] updatingSliders = {false};

        final CanvasEditorView[] canvasRef = new CanvasEditorView[1];

        final Runnable refreshInspector = new Runnable() {
            @Override public void run() {
                final DraggableNode sel = selectedRef[0];
                if (sel == null) {
                    selLabelTv.setText("Tap any button to edit");
                    tapActionRow.setVisibility(View.GONE);
                    return;
                }
                String title = sel.hotbarSlot >= 0 ? ("Slot " + (sel.hotbarSlot + 1) + " (" + sel.label + ")") : sel.label;
                selLabelTv.setText(title + (applyAll[0] ? " • All" : ""));
                updatingSliders[0] = true;
                int sz = applyAll[0] ? globalSizePct[0] : sel.sizePct;
                int op = applyAll[0] ? globalOpacityPct[0] : sel.opacityPct;
                sizeTv.setText("Size " + sz + "%");
                sizeSb.setProgress(Math.max(0, Math.min(110, sz - 50)));
                opTv.setText("Opacity " + op + "%");
                opSb.setProgress(Math.max(0, Math.min(85, op - 15)));
                updatingSliders[0] = false;

                tapActionRow.removeAllViews();
                if (sel.hotbarSlot >= 0) {
                    tapActionRow.setVisibility(View.VISIBLE);
                    int curAct = FreedomControlsManager.getHotbarTapAction(cfg, sel.hotbarSlot);
                    LinearLayout seg = FreedomGlassKit.makeSegmentedBar(
                            activity,
                            new String[]{"Switch Only", "Switch + Attack", "Switch + Use"},
                            curAct,
                            idx -> {
                                if (applyAll[0]) {
                                    FreedomControlsManager.setAllHotbarTapActions(cfg, idx);
                                } else {
                                    FreedomControlsManager.setHotbarTapAction(cfg, sel.hotbarSlot, idx);
                                }
                                if (canvasRef[0] != null) canvasRef[0].invalidate();
                                this.run();
                            });
                    tapActionRow.addView(seg, new LinearLayout.LayoutParams(
                            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
                } else {
                    tapActionRow.setVisibility(View.GONE);
                }
            }
        };

        final CanvasEditorView canvas = new CanvasEditorView(
                activity, nodes, selectedRef, snapGrid, cfg, refreshInspector);
        canvasRef[0] = canvas;
        root.addView(canvas, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        // Slim top hint pill
        TextView hintPill = new TextView(activity);
        hintPill.setText("Drag any button  •  " + FreedomControlsManager.PRESETS[presetId].name);
        hintPill.setTextColor(FreedomGlassKit.TEXT);
        hintPill.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
        hintPill.setTypeface(Typeface.DEFAULT_BOLD);
        hintPill.setPadding(FreedomGlassKit.dp(activity, 12), FreedomGlassKit.dp(activity, 5),
                FreedomGlassKit.dp(activity, 12), FreedomGlassKit.dp(activity, 5));
        hintPill.setBackground(FreedomGlassKit.pillBg(activity, 0xCC12161E, FreedomGlassKit.RIM_SHEET));
        FrameLayout.LayoutParams hpLp = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP | Gravity.CENTER_HORIZONTAL);
        hpLp.topMargin = FreedomGlassKit.dp(activity, 8);
        root.addView(hintPill, hpLp);

        // Single clean bottom inspector bar
        final LinearLayout bar = new LinearLayout(activity);
        bar.setOrientation(LinearLayout.VERTICAL);
        bar.setPadding(FreedomGlassKit.dp(activity, 12), FreedomGlassKit.dp(activity, 8),
                FreedomGlassKit.dp(activity, 12), FreedomGlassKit.dp(activity, 8));
        bar.setBackground(FreedomGlassKit.sheetBg(activity));

        final Runnable close = () -> {
            try { wm.removeView(root); } catch (Throwable ignored) {}
            if (onClosed != null) onClosed.run();
        };

        // Top row of inspector: Selected label + Apply All toggle
        LinearLayout topRow = new LinearLayout(activity);
        topRow.setOrientation(LinearLayout.HORIZONTAL);
        topRow.setGravity(Gravity.CENTER_VERTICAL);
        selLabelTv.setTextColor(FreedomGlassKit.GOLD_BRIGHT);
        selLabelTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.4f);
        selLabelTv.setTypeface(Typeface.DEFAULT_BOLD);
        topRow.addView(selLabelTv, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        final Button applyAllBtn = FreedomGlassKit.makeSmallButton(activity, "Apply All: OFF", 0, null);
        applyAllBtn.setOnClickListener(v -> {
            applyAll[0] = !applyAll[0];
            applyAllBtn.setText(applyAll[0] ? "Apply All: ON" : "Apply All: OFF");
            applyAllBtn.setBackground(FreedomGlassKit.roundRect(
                    activity, applyAll[0] ? FreedomGlassKit.GOLD : 0xFF232A38,
                    FreedomGlassKit.RIM_SUBTLE, 0.8f, 9f));
            applyAllBtn.setTextColor(applyAll[0] ? FreedomGlassKit.DARK_INK : FreedomGlassKit.TEXT);
            refreshInspector.run();
        });
        topRow.addView(applyAllBtn);
        bar.addView(topRow);

        // Conditional hotbar tap-action selector (visible only when a hotbar slot is selected)
        tapActionRow.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams taLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        taLp.topMargin = FreedomGlassKit.dp(activity, 5);
        bar.addView(tapActionRow, taLp);

        // Sliders row: Size (50%-160%) | Opacity (15%-100%)
        LinearLayout sRow = new LinearLayout(activity);
        sRow.setOrientation(LinearLayout.HORIZONTAL);
        sRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams srLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        srLp.topMargin = FreedomGlassKit.dp(activity, 5);

        LinearLayout szBox = new LinearLayout(activity);
        szBox.setOrientation(LinearLayout.VERTICAL);
        szBox.setPadding(0, 0, FreedomGlassKit.dp(activity, 6), 0);
        sizeTv.setTextColor(FreedomGlassKit.GOLD);
        sizeTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.8f);
        sizeTv.setTypeface(Typeface.DEFAULT_BOLD);
        sizeSb.setMax(110); // 50..160
        FreedomGlassKit.styleSeekBar(sizeSb, FreedomGlassKit.GOLD);
        sizeSb.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar s, int p, boolean fromUser) {
                if (updatingSliders[0]) return;
                int v = 50 + p;
                sizeTv.setText("Size " + v + "%");
                if (applyAll[0]) {
                    globalSizePct[0] = v;
                    for (DraggableNode n : nodes) n.sizePct = v;
                } else if (selectedRef[0] != null) {
                    selectedRef[0].sizePct = v;
                }
                canvas.invalidate();
            }
            @Override public void onStartTrackingTouch(SeekBar s) {}
            @Override public void onStopTrackingTouch(SeekBar s) {}
        });
        szBox.addView(sizeTv);
        szBox.addView(sizeSb);
        sRow.addView(szBox, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        LinearLayout opBox = new LinearLayout(activity);
        opBox.setOrientation(LinearLayout.VERTICAL);
        opBox.setPadding(FreedomGlassKit.dp(activity, 6), 0, 0, 0);
        opTv.setTextColor(FreedomGlassKit.ICE);
        opTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.8f);
        opTv.setTypeface(Typeface.DEFAULT_BOLD);
        opSb.setMax(85); // 15..100
        FreedomGlassKit.styleSeekBar(opSb, FreedomGlassKit.ICE);
        opSb.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar s, int p, boolean fromUser) {
                if (updatingSliders[0]) return;
                int v = 15 + p;
                opTv.setText("Opacity " + v + "%");
                if (applyAll[0]) {
                    globalOpacityPct[0] = v;
                    for (DraggableNode n : nodes) n.opacityPct = v;
                } else if (selectedRef[0] != null) {
                    selectedRef[0].opacityPct = v;
                }
                canvas.invalidate();
            }
            @Override public void onStartTrackingTouch(SeekBar s) {}
            @Override public void onStopTrackingTouch(SeekBar s) {}
        });
        opBox.addView(opTv);
        opBox.addView(opSb);
        sRow.addView(opBox, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        bar.addView(sRow, srLp);

        // Action row: Snap Grid | Reset | Cancel | Save
        LinearLayout aRow = new LinearLayout(activity);
        aRow.setOrientation(LinearLayout.HORIZONTAL);
        aRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams al = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        al.topMargin = FreedomGlassKit.dp(activity, 6);

        final Button snapBtn = FreedomGlassKit.makeSmallButton(
                activity, snapGrid[0] ? "Snap: ON" : "Snap Grid",
                snapGrid[0] ? FreedomGlassKit.ICE : 0, null);
        snapBtn.setOnClickListener(v -> {
            snapGrid[0] = !snapGrid[0];
            snapBtn.setText(snapGrid[0] ? "Snap: ON" : "Snap Grid");
            snapBtn.setBackground(FreedomGlassKit.roundRect(
                    activity, snapGrid[0] ? FreedomGlassKit.ICE : 0xFF232A38,
                    FreedomGlassKit.RIM_SUBTLE, 0.8f, 9f));
            snapBtn.setTextColor(snapGrid[0] ? FreedomGlassKit.DARK_INK : FreedomGlassKit.TEXT);
            canvas.invalidate();
        });
        aRow.addView(snapBtn, chipLp(activity));

        aRow.addView(FreedomGlassKit.makeSmallButton(activity, "Reset", FreedomGlassKit.CORAL, v -> {
            FreedomControlsManager.resetPresetConfig(activity, presetId, cb);
            FreedomGlassKit.showToast(activity, "Preset reset to default", FreedomGlassKit.ICE);
            close.run();
        }), chipLp(activity));

        aRow.addView(FreedomGlassKit.makeSmallButton(activity, "Cancel", 0, v -> close.run()), chipLp(activity));

        aRow.addView(FreedomGlassKit.makeSmallButton(activity, "Save", FreedomGlassKit.EMERALD, v -> {
            try {
                JSONObject out = new JSONObject(cfg.toString());
                out.put("size_pct", globalSizePct[0]);
                out.put("opacity_pct", globalOpacityPct[0]);
                out.put("sensitivity_pct", sensPct[0]);
                out.put("toggle_sneak", toggleSneak[0]);
                out.put("split_touch", splitTouch[0]);
                out.put("snap_to_grid", snapGrid[0]);
                JSONObject pos = new JSONObject();
                JSONObject bSizes = new JSONObject();
                JSONObject bOps = new JSONObject();
                for (DraggableNode n : nodes) {
                    JSONArray arr = new JSONArray();
                    arr.put(Math.round(n.cx * 1000f) / 1000.0);
                    arr.put(Math.round(n.cy * 1000f) / 1000.0);
                    pos.put(n.id, arr);
                    float effSize = Math.max(0.045f, Math.min(0.45f, n.baseSize * (n.sizePct / 100f)));
                    bSizes.put(n.id, Math.round(effSize * 1000f) / 1000.0);
                    bOps.put(n.id, Math.round((n.opacityPct / 100f) * 100f) / 100.0);
                }
                out.put("positions", pos);
                out.put("button_sizes", bSizes);
                out.put("button_opacities", bOps);
                FreedomControlsManager.savePresetConfig(activity, presetId, out);
                if (cb != null) {
                    cb.onApplyPreset(presetId);
                    cb.onApplyConfigJson(out.toString());
                }
                FreedomGlassKit.showToast(activity,
                        "Saved: " + FreedomControlsManager.PRESETS[presetId].shortName,
                        FreedomGlassKit.EMERALD);
            } catch (Throwable t) {
                FreedomGlassKit.showToast(activity, "Could not save layout", FreedomGlassKit.CORAL);
            }
            close.run();
        }), chipLp(activity));
        bar.addView(aRow, al);

        FrameLayout.LayoutParams barLp = new FrameLayout.LayoutParams(
                Math.min(FreedomGlassKit.dp(activity, 560),
                        (int) (activity.getResources().getDisplayMetrics().widthPixels * 0.90f)),
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL);
        barLp.bottomMargin = FreedomGlassKit.dp(activity, 10);
        root.addView(bar, barLp);

        refreshInspector.run();

        WindowManager.LayoutParams wp = new WindowManager.LayoutParams(
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                        | WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
                PixelFormat.TRANSLUCENT);
        wp.token = token;
        try { wm.addView(root, wp); } catch (Throwable ignored) {}
    }

    private static LinearLayout.LayoutParams chipLp(Context ctx) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        lp.leftMargin = FreedomGlassKit.dp(ctx, 3);
        lp.rightMargin = FreedomGlassKit.dp(ctx, 3);
        return lp;
    }

    private static List<DraggableNode> loadInitialNodes(
            int presetId, FreedomControlsManager.Callbacks cb, JSONObject savedCfg,
            int globalSizePct, int globalOpacityPct) {
        List<DraggableNode> out = new ArrayList<>();
        try {
            if (cb != null) {
                String raw = cb.getLiveLayoutJson();
                if (raw != null && !raw.isEmpty()) {
                    JSONObject obj = new JSONObject(raw);
                    JSONArray arr = obj.optJSONArray("buttons");
                    if (arr != null && arr.length() > 0) {
                        for (int i = 0; i < arr.length(); i++) {
                            JSONObject b = arr.getJSONObject(i);
                            int opPct = Math.max(15, Math.min(100,
                                    (int) Math.round(b.optDouble("opacity", globalOpacityPct / 100.0) * 100.0)));
                            out.add(new DraggableNode(
                                    b.getString("id"),
                                    b.optString("label", b.getString("id")),
                                    (float) b.optDouble("x", 0.5),
                                    (float) b.optDouble("y", 0.5),
                                    (float) b.optDouble("size", 0.11),
                                    100,
                                    opPct,
                                    b.optInt("hotbar_slot", -1)));
                        }
                    }
                }
            }
        } catch (Throwable ignored) {}

        if (out.isEmpty()) {
            out.add(new DraggableNode("c_0", "Move", 0.12f, 0.76f, 0.30f, globalSizePct, globalOpacityPct, -1));
            out.add(new DraggableNode("c_1", "Sprint", 0.25f, 0.86f, 0.088f, globalSizePct, globalOpacityPct, -1));
            out.add(new DraggableNode("c_2", "Jump", 0.90f, 0.77f, 0.135f, globalSizePct, globalOpacityPct, -1));
            out.add(new DraggableNode("c_3", "Sneak", presetId == 2 ? 0.14f : 0.77f, 0.84f, 0.10f, globalSizePct, globalOpacityPct, -1));
            out.add(new DraggableNode("c_4", "Attack", 0.77f, 0.69f, 0.12f, globalSizePct, globalOpacityPct, -1));
            out.add(new DraggableNode("c_5", "Use", 0.87f, 0.59f, 0.135f, globalSizePct, globalOpacityPct, -1));
            out.add(new DraggableNode("c_12", "Offhand", 0.69f, 0.59f, 0.095f, globalSizePct, globalOpacityPct, -1));
        }

        JSONObject savedPos = savedCfg.optJSONObject("positions");
        if (savedPos != null) {
            Iterator<String> keys = savedPos.keys();
            while (keys.hasNext()) {
                String k = keys.next();
                JSONArray pair = savedPos.optJSONArray(k);
                if (pair == null || pair.length() != 2) continue;
                for (DraggableNode n : out) {
                    if (n.id.equals(k)) {
                        n.cx = (float) Math.max(0.04, Math.min(0.96, pair.optDouble(0, n.cx)));
                        n.cy = (float) Math.max(0.05, Math.min(0.92, pair.optDouble(1, n.cy)));
                    }
                }
            }
        }
        return out;
    }

    private static final class CanvasEditorView extends View {
        private final List<DraggableNode> nodes;
        private final DraggableNode[] selectedRef;
        private final boolean[] snapGrid;
        private final JSONObject cfg;
        private final Runnable onSelectionChanged;
        private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint stroke = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint dash = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint grid = new Paint();
        private final Paint text = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint badge = new Paint(Paint.ANTI_ALIAS_FLAG);
        private DraggableNode dragging = null;

        CanvasEditorView(
                Context ctx, List<DraggableNode> nodes, DraggableNode[] selectedRef,
                boolean[] snapGrid, JSONObject cfg, Runnable onSelectionChanged) {
            super(ctx);
            this.nodes = nodes;
            this.selectedRef = selectedRef;
            this.snapGrid = snapGrid;
            this.cfg = cfg;
            this.onSelectionChanged = onSelectionChanged;
            grid.setColor(0x22FFFFFF);
            grid.setStrokeWidth(1f);
            dash.setStyle(Paint.Style.STROKE);
            dash.setStrokeWidth(FreedomGlassKit.dp(ctx, 1.1f));
            dash.setPathEffect(new DashPathEffect(new float[]{8f, 6f}, 0f));
            text.setTypeface(Typeface.DEFAULT_BOLD);
            text.setTextAlign(Paint.Align.CENTER);
            badge.setTypeface(Typeface.DEFAULT_BOLD);
            badge.setTextAlign(Paint.Align.CENTER);
        }

        private float radiusFor(DraggableNode n, int h) {
            return Math.max(FreedomGlassKit.dp(getContext(), 17), n.baseSize * h * 0.46f * (n.sizePct / 100f));
        }

        @Override
        protected void onDraw(Canvas c) {
            int w = getWidth();
            int h = getHeight();
            if (w <= 0 || h <= 0) return;

            if (snapGrid[0]) {
                int cols = 20;
                int rows = 12;
                for (int i = 1; i < cols; i++) c.drawLine(w * i / (float) cols, 0, w * i / (float) cols, h, grid);
                for (int j = 1; j < rows; j++) c.drawLine(0, h * j / (float) rows, w, h * j / (float) rows, grid);
            }

            for (DraggableNode n : nodes) {
                float px = n.cx * w;
                float py = n.cy * h;
                float r = radiusFor(n, h);
                boolean isSel = (n == selectedRef[0]);
                boolean isDrag = (n == dragging);
                int alpha = Math.round((n.opacityPct / 100f) * 210);
                fill.setColor(isDrag ? 0xD8F59E0B : ((alpha << 24) | 0x12161E));
                c.drawCircle(px, py, r, fill);

                if (isSel || isDrag) {
                    stroke.setStyle(Paint.Style.STROKE);
                    stroke.setStrokeWidth(FreedomGlassKit.dp(getContext(), 2.2f));
                    stroke.setColor(FreedomGlassKit.GOLD_BRIGHT);
                    c.drawCircle(px, py, r + 2f, stroke);
                } else {
                    dash.setColor(0x99FFFFFF);
                    c.drawCircle(px, py, r, dash);
                }

                text.setColor(isDrag ? FreedomGlassKit.DARK_INK : 0xFFF3F4F6);
                text.setTextSize(Math.max(10f, Math.min(18f, r * 0.34f)));
                c.drawText(n.label, px, py + text.getTextSize() * 0.35f, text);

                if (n.hotbarSlot >= 0) {
                    int act = FreedomControlsManager.getHotbarTapAction(cfg, n.hotbarSlot);
                    if (act == 1 || act == 2) {
                        badge.setColor(act == 1 ? 0xFFF87171 : 0xFF38BDF8);
                        badge.setTextSize(Math.max(8f, Math.min(11f, r * 0.24f)));
                        c.drawText(act == 1 ? "ATK" : "USE", px, py - r * 0.45f, badge);
                    }
                }
            }
        }

        @Override
        public boolean onTouchEvent(MotionEvent e) {
            int w = Math.max(1, getWidth());
            int h = Math.max(1, getHeight());
            float x = e.getX();
            float y = e.getY();
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    dragging = null;
                    float best = Float.MAX_VALUE;
                    for (DraggableNode n : nodes) {
                        float d = (float) Math.hypot(x - n.cx * w, y - n.cy * h);
                        if (d <= radiusFor(n, h) * 1.28f && d < best) {
                            best = d;
                            dragging = n;
                        }
                    }
                    if (dragging != null) {
                        selectedRef[0] = dragging;
                        if (onSelectionChanged != null) onSelectionChanged.run();
                    }
                    invalidate();
                    return dragging != null;
                case MotionEvent.ACTION_MOVE:
                    if (dragging != null) {
                        float nx = x / w;
                        float ny = y / h;
                        if (snapGrid[0]) {
                            nx = Math.round(nx * 40f) / 40f;
                            ny = Math.round(ny * 40f) / 40f;
                        }
                        dragging.cx = Math.max(0.04f, Math.min(0.96f, nx));
                        dragging.cy = Math.max(0.05f, Math.min(0.84f, ny));
                        invalidate();
                        return true;
                    }
                    return false;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_CANCEL:
                    dragging = null;
                    invalidate();
                    return true;
                default:
                    return false;
            }
        }
    }
}
