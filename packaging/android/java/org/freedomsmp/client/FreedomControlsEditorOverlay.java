package org.freedomsmp.client;

import android.app.Activity;
import android.content.Context;
import android.graphics.Canvas;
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
 * Clean Full-Screen Drag-and-Drop Controller Layout Studio (Obsidian Glass v2.2.0).
 * - Shows a clear live game view behind a subtle grid (Command Hub auto-closes before opening).
 * - Sleek bottom floating glass toolbar so NOTHING collides with top Pause/Chat icons.
 * - Minimal circular frosted-glass draggable nodes with crisp short labels (zero overlapping text).
 */
public final class FreedomControlsEditorOverlay {
    private static final class DraggableNode {
        final String id;
        final String label;
        float cx;
        float cy;
        float baseSize;

        DraggableNode(String id, String label, float cx, float cy, float baseSize) {
            this.id = id;
            this.label = shortLabel(label);
            this.cx = cx;
            this.cy = cy;
            this.baseSize = baseSize;
        }
    }

    private static String shortLabel(String raw) {
        if (raw == null) return "BTN";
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
        final int[] sizePct = {Math.max(50, Math.min(150, cfg.optInt("size_pct", 100)))};
        final int[] opacityPct = {Math.max(20, Math.min(100, cfg.optInt("opacity_pct", 72)))};
        final int[] sensPct = {Math.max(25, Math.min(250, cfg.optInt("sensitivity_pct", 100)))};
        final boolean[] toggleSneak = {cfg.optBoolean("toggle_sneak", presetId == 7)};
        final boolean[] splitTouch = {cfg.optBoolean("split_touch", presetId != 1 && presetId != 2 && presetId != 8 && presetId != 10)};

        final List<DraggableNode> nodes = loadInitialNodes(presetId, cb, cfg);

        final FrameLayout root = new FrameLayout(activity);
        root.setBackgroundColor(0x66050810);

        final CanvasEditorView canvas = new CanvasEditorView(activity, nodes, sizePct, opacityPct);
        root.addView(canvas, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        // Tiny top pill title (leaves entire top bar clear!)
        TextView hintPill = new TextView(activity);
        hintPill.setText("Drag controls  •  " + FreedomControlsManager.PRESETS[presetId].shortName);
        hintPill.setTextColor(FreedomGlassKit.TEXT);
        hintPill.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
        hintPill.setTypeface(Typeface.DEFAULT_BOLD);
        hintPill.setPadding(FreedomGlassKit.dp(activity, 14), FreedomGlassKit.dp(activity, 6),
                FreedomGlassKit.dp(activity, 14), FreedomGlassKit.dp(activity, 6));
        hintPill.setBackground(FreedomGlassKit.pillBg(activity, 0xCC0B101B, FreedomGlassKit.RIM_SHEET));
        FrameLayout.LayoutParams hpLp = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP | Gravity.CENTER_HORIZONTAL);
        hpLp.topMargin = FreedomGlassKit.dp(activity, 10);
        root.addView(hintPill, hpLp);

        // Sleek floating BOTTOM glass toolbar (compact, thumb-reachable, zero overlap!)
        final LinearLayout bar = new LinearLayout(activity);
        bar.setOrientation(LinearLayout.VERTICAL);
        bar.setPadding(FreedomGlassKit.dp(activity, 12), FreedomGlassKit.dp(activity, 8),
                FreedomGlassKit.dp(activity, 12), FreedomGlassKit.dp(activity, 8));
        bar.setBackground(FreedomGlassKit.sheetBg(activity));

        final Runnable close = new Runnable() {
            @Override public void run() {
                try { wm.removeView(root); } catch (Throwable ignored) {}
                if (onClosed != null) onClosed.run();
            }
        };

        // Sliders row
        LinearLayout sRow = new LinearLayout(activity);
        sRow.setOrientation(LinearLayout.HORIZONTAL);
        sRow.setGravity(Gravity.CENTER_VERTICAL);
        sRow.addView(makeSliderBox(activity, "Size", 50, 150, sizePct[0], "%", FreedomGlassKit.GOLD, new IntCb() {
            @Override public void onVal(int v) { sizePct[0] = v; canvas.invalidate(); }
        }), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        sRow.addView(makeSliderBox(activity, "Opacity", 20, 100, opacityPct[0], "%", FreedomGlassKit.ICE, new IntCb() {
            @Override public void onVal(int v) { opacityPct[0] = v; canvas.invalidate(); }
        }), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        sRow.addView(makeSliderBox(activity, "Sens", 25, 250, sensPct[0], "%", FreedomGlassKit.EMERALD, new IntCb() {
            @Override public void onVal(int v) { sensPct[0] = v; }
        }), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        bar.addView(sRow);

        // Action pills row
        LinearLayout aRow = new LinearLayout(activity);
        aRow.setOrientation(LinearLayout.HORIZONTAL);
        aRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams al = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        al.topMargin = FreedomGlassKit.dp(activity, 6);

        final Button sneakBtn = FreedomGlassKit.makeSmallButton(
                activity,
                toggleSneak[0] ? "Sneak: Toggle" : "Sneak: Hold",
                toggleSneak[0] ? FreedomGlassKit.EMERALD : 0,
                null);
        sneakBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                toggleSneak[0] = !toggleSneak[0];
                sneakBtn.setText(toggleSneak[0] ? "Sneak: Toggle" : "Sneak: Hold");
                sneakBtn.setBackground(FreedomGlassKit.roundRect(
                        activity,
                        toggleSneak[0] ? FreedomGlassKit.EMERALD : 0xCC1A2233,
                        FreedomGlassKit.RIM_SUBTLE, 0.8f, 10f));
                sneakBtn.setTextColor(toggleSneak[0] ? FreedomGlassKit.DARK_INK : FreedomGlassKit.TEXT);
            }
        });
        aRow.addView(sneakBtn, chipLp(activity));

        final Button splitBtn = FreedomGlassKit.makeSmallButton(
                activity,
                splitTouch[0] ? "Aim: Crosshair" : "Aim: Tap",
                splitTouch[0] ? FreedomGlassKit.ICE : 0,
                null);
        splitBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                splitTouch[0] = !splitTouch[0];
                splitBtn.setText(splitTouch[0] ? "Aim: Crosshair" : "Aim: Tap");
                splitBtn.setBackground(FreedomGlassKit.roundRect(
                        activity,
                        splitTouch[0] ? FreedomGlassKit.ICE : 0xCC1A2233,
                        FreedomGlassKit.RIM_SUBTLE, 0.8f, 10f));
                splitBtn.setTextColor(splitTouch[0] ? FreedomGlassKit.DARK_INK : FreedomGlassKit.TEXT);
            }
        });
        aRow.addView(splitBtn, chipLp(activity));

        aRow.addView(FreedomGlassKit.makeSmallButton(activity, "Reset", FreedomGlassKit.CORAL, new View.OnClickListener() {
            @Override public void onClick(View v) {
                FreedomControlsManager.resetPresetConfig(activity, presetId, cb);
                FreedomGlassKit.showToast(activity, "Preset reset to default", FreedomGlassKit.ICE);
                close.run();
            }
        }), chipLp(activity));

        aRow.addView(FreedomGlassKit.makeSmallButton(activity, "Cancel", 0, new View.OnClickListener() {
            @Override public void onClick(View v) { close.run(); }
        }), chipLp(activity));

        aRow.addView(FreedomGlassKit.makeSmallButton(activity, "Save & Apply", FreedomGlassKit.GOLD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                try {
                    JSONObject out = new JSONObject();
                    out.put("size_pct", sizePct[0]);
                    out.put("opacity_pct", opacityPct[0]);
                    out.put("sensitivity_pct", sensPct[0]);
                    out.put("toggle_sneak", toggleSneak[0]);
                    out.put("split_touch", splitTouch[0]);
                    JSONObject pos = new JSONObject();
                    for (DraggableNode n : nodes) {
                        JSONArray arr = new JSONArray();
                        arr.put(Math.round(n.cx * 1000f) / 1000.0);
                        arr.put(Math.round(n.cy * 1000f) / 1000.0);
                        pos.put(n.id, arr);
                    }
                    out.put("positions", pos);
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
            }
        }), chipLp(activity));

        bar.addView(aRow, al);

        FrameLayout.LayoutParams barLp = new FrameLayout.LayoutParams(
                Math.min(FreedomGlassKit.dp(activity, 540),
                        (int) (activity.getResources().getDisplayMetrics().widthPixels * 0.88f)),
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL);
        barLp.bottomMargin = FreedomGlassKit.dp(activity, 12);
        root.addView(bar, barLp);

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

    private interface IntCb { void onVal(int v); }

    private static View makeSliderBox(
            Context ctx, String label, int min, int max, int init, String unit, int color, final IntCb cb) {
        LinearLayout box = new LinearLayout(ctx);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(FreedomGlassKit.dp(ctx, 4), 0, FreedomGlassKit.dp(ctx, 4), 0);
        final TextView tv = new TextView(ctx);
        tv.setText(label + "  " + init + unit);
        tv.setTextColor(color);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.6f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        SeekBar sb = new SeekBar(ctx);
        sb.setMax(max - min);
        sb.setProgress(Math.max(0, Math.min(max - min, init - min)));
        FreedomGlassKit.styleSeekBar(sb, color);
        sb.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar s, int p, boolean fromUser) {
                int v = min + p;
                tv.setText(label + "  " + v + unit);
                cb.onVal(v);
            }
            @Override public void onStartTrackingTouch(SeekBar s) {}
            @Override public void onStopTrackingTouch(SeekBar s) {}
        });
        box.addView(tv);
        box.addView(sb);
        return box;
    }

    private static List<DraggableNode> loadInitialNodes(
            int presetId, FreedomControlsManager.Callbacks cb, JSONObject savedCfg) {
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
                            out.add(new DraggableNode(
                                    b.getString("id"),
                                    b.optString("label", b.getString("id")),
                                    (float) b.optDouble("x", 0.5),
                                    (float) b.optDouble("y", 0.5),
                                    (float) b.optDouble("size", 0.11)));
                        }
                    }
                }
            }
        } catch (Throwable ignored) {}

        if (out.isEmpty()) {
            out.add(new DraggableNode("c_0", "Move", 0.14f, 0.72f, 0.30f));
            out.add(new DraggableNode("c_1", "Sprint", 0.14f, 0.42f, 0.10f));
            out.add(new DraggableNode("c_2", "Jump", 0.90f, 0.72f, 0.14f));
            out.add(new DraggableNode("c_3", "Sneak", presetId == 2 ? 0.14f : 0.78f, 0.74f, 0.11f));
            out.add(new DraggableNode("c_4", "Attack", presetId == 4 ? 0.84f : 0.80f, presetId == 4 ? 0.28f : 0.54f, 0.13f));
            out.add(new DraggableNode("c_5", "Use", presetId == 4 ? 0.93f : 0.91f, presetId == 4 ? 0.42f : 0.44f, 0.12f));
            out.add(new DraggableNode("c_12", "Offhand", 0.70f, 0.42f, 0.095f));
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
                        n.cy = (float) Math.max(0.08, Math.min(0.84, pair.optDouble(1, n.cy)));
                    }
                }
            }
        }
        return out;
    }

    private static final class CanvasEditorView extends View {
        private final List<DraggableNode> nodes;
        private final int[] sizePct;
        private final int[] opacityPct;
        private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint stroke = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint grid = new Paint();
        private final Paint text = new Paint(Paint.ANTI_ALIAS_FLAG);
        private DraggableNode dragging = null;

        CanvasEditorView(Context ctx, List<DraggableNode> nodes, int[] sizePct, int[] opacityPct) {
            super(ctx);
            this.nodes = nodes;
            this.sizePct = sizePct;
            this.opacityPct = opacityPct;
            grid.setColor(0x18FFFFFF);
            grid.setStrokeWidth(1f);
            text.setColor(0xFFF8FAFC);
            text.setTypeface(Typeface.DEFAULT_BOLD);
            text.setTextAlign(Paint.Align.CENTER);
        }

        private float radiusFor(DraggableNode n, int h) {
            return Math.max(FreedomGlassKit.dp(getContext(), 18), n.baseSize * h * 0.46f * (sizePct[0] / 100f));
        }

        @Override
        protected void onDraw(Canvas c) {
            int w = getWidth();
            int h = getHeight();
            if (w <= 0 || h <= 0) return;
            int step = Math.max(48, w / 16);
            for (int x = step; x < w; x += step) c.drawLine(x, 0, x, h, grid);
            for (int y = step; y < h; y += step) c.drawLine(0, y, w, y, grid);

            int alpha = Math.round((opacityPct[0] / 100f) * 215);
            for (DraggableNode n : nodes) {
                float px = n.cx * w;
                float py = n.cy * h;
                float r = radiusFor(n, h);
                boolean active = (n == dragging);
                fill.setColor(active ? 0xD8F5A623 : ((alpha << 24) | 0x0B101B));
                stroke.setStyle(Paint.Style.STROKE);
                stroke.setStrokeWidth(FreedomGlassKit.dp(getContext(), active ? 2.0f : 1.2f));
                stroke.setColor(active ? 0xFFFFE08A : 0xAAFFFFFF);
                c.drawCircle(px, py, r, fill);
                c.drawCircle(px, py, r, stroke);
                text.setColor(active ? FreedomGlassKit.DARK_INK : 0xFFF8FAFC);
                text.setTextSize(Math.max(10f, Math.min(18f, r * 0.34f)));
                c.drawText(n.label, px, py + text.getTextSize() * 0.35f, text);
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
                    invalidate();
                    return dragging != null;
                case MotionEvent.ACTION_MOVE:
                    if (dragging != null) {
                        dragging.cx = Math.max(0.04f, Math.min(0.96f, x / w));
                        dragging.cy = Math.max(0.08f, Math.min(0.84f, y / h));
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
