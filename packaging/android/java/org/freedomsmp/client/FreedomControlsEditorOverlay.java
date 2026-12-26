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
import android.widget.Toast;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Live Drag-and-Drop Controller Layout Editor (StarkHudKit vector overlay).
 * Allows dragging ANY button anywhere on screen, adjusting Button Size (50%-150%),
 * Opacity (20%-100%), Sensitivity (25%-250%), Toggle Sneak, and Split-Touch/Crosshair,
 * saving per preset into SharedPreferences JSON and syncing live to Rust.
 */
public final class FreedomControlsEditorOverlay {
    private static final class DraggableNode {
        final String id;
        final String label;
        float cx; // normalized 0..1
        float cy; // normalized 0..1
        float baseSize; // fraction of screen height

        DraggableNode(String id, String label, float cx, float cy, float baseSize) {
            this.id = id;
            this.label = label;
            this.cx = cx;
            this.cy = cy;
            this.baseSize = baseSize;
        }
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
        final boolean[] splitTouch = {cfg.optBoolean("split_touch", presetId != 1 && presetId != 2 && presetId != 8)};

        final List<DraggableNode> nodes = loadInitialNodes(presetId, cb, cfg);

        final FrameLayout root = new FrameLayout(activity);
        root.setBackgroundColor(0x90050810);

        final CanvasEditorView canvas = new CanvasEditorView(activity, nodes, sizePct, opacityPct);
        root.addView(canvas, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        // Top compact Stark control strip
        final LinearLayout bar = new LinearLayout(activity);
        bar.setOrientation(LinearLayout.VERTICAL);
        bar.setPadding(StarkHudKit.dp(activity, 10), StarkHudKit.dp(activity, 6),
                StarkHudKit.dp(activity, 10), StarkHudKit.dp(activity, 6));
        bar.setBackground(StarkHudKit.panelBg(activity, 0xE80A0F1A, StarkHudKit.COL_CYAN, 8f, true));

        LinearLayout topRow = new LinearLayout(activity);
        topRow.setOrientation(LinearLayout.HORIZONTAL);
        topRow.setGravity(Gravity.CENTER_VERTICAL);

        TextView title = new TextView(activity);
        title.setText("DRAG BUTTONS  •  " + FreedomControlsManager.PRESETS[presetId].name.toUpperCase());
        title.setTextColor(StarkHudKit.COL_GOLD_BRIGHT);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.8f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        topRow.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        final Runnable close = () -> {
            try { wm.removeView(root); } catch (Throwable ignored) {}
            if (onClosed != null) onClosed.run();
        };

        final Button sneakBtn = StarkHudKit.makeArmorSmallBtn(
                activity,
                toggleSneak[0] ? "Sneak: Toggle" : "Sneak: Hold",
                toggleSneak[0] ? StarkHudKit.COL_EMERALD : StarkHudKit.COL_PANEL_ALT,
                null);
        sneakBtn.setOnClickListener(v -> {
            toggleSneak[0] = !toggleSneak[0];
            sneakBtn.setText(toggleSneak[0] ? "Sneak: Toggle" : "Sneak: Hold");
            sneakBtn.setBackground(StarkHudKit.pillBg(
                    activity,
                    toggleSneak[0] ? StarkHudKit.COL_EMERALD : StarkHudKit.COL_PANEL_ALT,
                    StarkHudKit.COL_BORDER, 5f));
            sneakBtn.setTextColor(toggleSneak[0] ? StarkHudKit.COL_DARK_TEXT : StarkHudKit.COL_TEXT);
        });
        topRow.addView(sneakBtn);

        View sp1 = new View(activity);
        topRow.addView(sp1, new LinearLayout.LayoutParams(StarkHudKit.dp(activity, 4), 1));

        final Button splitBtn = StarkHudKit.makeArmorSmallBtn(
                activity,
                splitTouch[0] ? "Aim: Crosshair" : "Aim: Tap",
                splitTouch[0] ? StarkHudKit.COL_CYAN : StarkHudKit.COL_PANEL_ALT,
                null);
        splitBtn.setOnClickListener(v -> {
            splitTouch[0] = !splitTouch[0];
            splitBtn.setText(splitTouch[0] ? "Aim: Crosshair" : "Aim: Tap");
            splitBtn.setBackground(StarkHudKit.pillBg(
                    activity,
                    splitTouch[0] ? StarkHudKit.COL_CYAN : StarkHudKit.COL_PANEL_ALT,
                    StarkHudKit.COL_BORDER, 5f));
            splitBtn.setTextColor(splitTouch[0] ? StarkHudKit.COL_DARK_TEXT : StarkHudKit.COL_TEXT);
        });
        topRow.addView(splitBtn);

        View sp2 = new View(activity);
        topRow.addView(sp2, new LinearLayout.LayoutParams(StarkHudKit.dp(activity, 4), 1));

        topRow.addView(StarkHudKit.makeArmorSmallBtn(activity, "Reset", StarkHudKit.COL_ROSE, v -> {
            FreedomControlsManager.resetPresetConfig(activity, presetId, cb);
            Toast.makeText(activity, "Preset reset to default", Toast.LENGTH_SHORT).show();
            close.run();
        }));

        View sp3 = new View(activity);
        topRow.addView(sp3, new LinearLayout.LayoutParams(StarkHudKit.dp(activity, 4), 1));

        topRow.addView(StarkHudKit.makeArmorSmallBtn(activity, "Save & Apply", StarkHudKit.COL_GOLD, v -> {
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
                Toast.makeText(activity, "Saved: " + FreedomControlsManager.PRESETS[presetId].name, Toast.LENGTH_SHORT).show();
            } catch (Throwable t) {
                Toast.makeText(activity, "Save failed", Toast.LENGTH_SHORT).show();
            }
            close.run();
        }));

        bar.addView(topRow);

        // Compact slider row: Size | Opacity | Sensitivity
        LinearLayout sRow = new LinearLayout(activity);
        sRow.setOrientation(LinearLayout.HORIZONTAL);
        sRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams srlp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        srlp.topMargin = StarkHudKit.dp(activity, 4);

        sRow.addView(makeSliderBox(activity, "Size", 50, 150, sizePct[0], "%", StarkHudKit.COL_GOLD, val -> {
            sizePct[0] = val;
            canvas.invalidate();
        }), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        sRow.addView(makeSliderBox(activity, "Opacity", 20, 100, opacityPct[0], "%", StarkHudKit.COL_CYAN, val -> {
            opacityPct[0] = val;
            canvas.invalidate();
        }), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        sRow.addView(makeSliderBox(activity, "Sens", 25, 250, sensPct[0], "%", StarkHudKit.COL_EMERALD, val -> {
            sensPct[0] = val;
        }), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        bar.addView(sRow, srlp);

        FrameLayout.LayoutParams barLp = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.TOP | Gravity.CENTER_HORIZONTAL);
        barLp.setMargins(StarkHudKit.dp(activity, 18), StarkHudKit.dp(activity, 6), StarkHudKit.dp(activity, 18), 0);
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

    private interface IntCb { void onVal(int v); }

    private static View makeSliderBox(
            Context ctx, String label, int min, int max, int init, String unit, int color, IntCb cb) {
        LinearLayout box = new LinearLayout(ctx);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(StarkHudKit.dp(ctx, 4), 0, StarkHudKit.dp(ctx, 4), 0);
        TextView tv = new TextView(ctx);
        tv.setText(label + ": " + init + unit);
        tv.setTextColor(color);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.5f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        SeekBar sb = new SeekBar(ctx);
        sb.setMax(max - min);
        sb.setProgress(Math.max(0, Math.min(max - min, init - min)));
        StarkHudKit.styleSeekBar(sb, color);
        sb.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar s, int p, boolean fromUser) {
                int v = min + p;
                tv.setText(label + ": " + v + unit);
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
            // Clean default coordinates mirroring Rust TouchControls when live JSON isn't populated yet
            out.add(new DraggableNode("c_0", "Move", 0.14f, 0.74f, 0.30f));
            out.add(new DraggableNode("c_1", "Sprint", 0.14f, 0.44f, 0.10f));
            out.add(new DraggableNode("c_2", "Jump", 0.90f, 0.76f, 0.14f));
            out.add(new DraggableNode("c_3", "Sneak", presetId == 2 ? 0.14f : 0.78f, 0.78f, 0.11f));
            out.add(new DraggableNode("c_4", "Attack", presetId == 4 ? 0.84f : 0.80f, presetId == 4 ? 0.28f : 0.58f, 0.13f));
            out.add(new DraggableNode("c_5", "Use", presetId == 4 ? 0.93f : 0.91f, presetId == 4 ? 0.42f : 0.48f, 0.12f));
            out.add(new DraggableNode("c_12", "Offhand", 0.70f, 0.46f, 0.095f));
        }
        // Apply any saved drag overrides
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
                        n.cy = (float) Math.max(0.08, Math.min(0.95, pair.optDouble(1, n.cy)));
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
            grid.setColor(0x2838BDF8);
            grid.setStrokeWidth(1f);
            text.setColor(0xFFF8FAFC);
            text.setTypeface(Typeface.DEFAULT_BOLD);
            text.setTextAlign(Paint.Align.CENTER);
        }

        private float radiusFor(DraggableNode n, int h) {
            return Math.max(StarkHudKit.dp(getContext(), 20), n.baseSize * h * 0.5f * (sizePct[0] / 100f));
        }

        @Override
        protected void onDraw(Canvas c) {
            int w = getWidth();
            int h = getHeight();
            if (w <= 0 || h <= 0) return;
            // Subtle tactical grid
            int step = Math.max(40, w / 16);
            for (int x = step; x < w; x += step) c.drawLine(x, 0, x, h, grid);
            for (int y = step; y < h; y += step) c.drawLine(0, y, w, y, grid);

            int alpha = Math.round((opacityPct[0] / 100f) * 230);
            for (DraggableNode n : nodes) {
                float px = n.cx * w;
                float py = n.cy * h;
                float r = radiusFor(n, h);
                boolean active = (n == dragging);
                fill.setColor(StarkHudKit.withAlpha(active ? 0xFF1E3A5F : 0xFF0E1422, alpha));
                stroke.setStyle(Paint.Style.STROKE);
                stroke.setStrokeWidth(StarkHudKit.dp(getContext(), active ? 2.2f : 1.5f));
                stroke.setColor(active ? StarkHudKit.COL_GOLD_BRIGHT : StarkHudKit.COL_CYAN);
                c.drawCircle(px, py, r, fill);
                c.drawCircle(px, py, r, stroke);
                text.setTextSize(Math.max(11f, r * 0.34f));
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
                        float dx = x - n.cx * w;
                        float dy = y - n.cy * h;
                        float d = (float) Math.hypot(dx, dy);
                        float hitR = radiusFor(n, h) * 1.25f;
                        if (d <= hitR && d < best) {
                            best = d;
                            dragging = n;
                        }
                    }
                    invalidate();
                    return dragging != null;
                case MotionEvent.ACTION_MOVE:
                    if (dragging != null) {
                        dragging.cx = Math.max(0.04f, Math.min(0.96f, x / w));
                        dragging.cy = Math.max(0.10f, Math.min(0.95f, y / h));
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
