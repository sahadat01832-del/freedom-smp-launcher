package org.freedomsmp.client;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.DialogInterface;
import android.content.SharedPreferences;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;
import android.widget.Toast;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Floating Top-Down Live Satellite Map (2D Satellite & 3D Isometric/Tilted View)
 * with drag-to-resize corner, fullscreen expand, zoom, opacity slider,
 * tap-to-mark named Waypoints, live player coordinate sync (~1s),
 * and floating directional Waypoint Compass Pill ("▲ Base • 142m").
 */
public final class FreedomMapOverlay {
    public interface Host {
        String getPlayerPosJson();
        void onSetWaypoint(String name, double x, double z, boolean clear);
    }

    private static final String PREFS = "freedom_map_prefs";
    private static final String KEY_WP_NAME = "wp_name";
    private static final String KEY_WP_X = "wp_x";
    private static final String KEY_WP_Z = "wp_z";
    private static final String KEY_WP_SET = "wp_set";
    private static final int COL_BG = 0xDD070B14;
    private static final int COL_GOLD = 0xFFF59E0B;
    private static final int COL_CYAN = 0xFF38BDF8;
    private static final int COL_EMERALD = 0xFF10B981;
    private static final int COL_ROSE = 0xFFF43F5E;
    private static final int COL_TEXT = 0xFFF1F5F9;

    private static final class MapPlayer {
        final String name;
        final double x, y, z;
        final float yaw;
        final String dim;
        MapPlayer(String name, double x, double y, double z, float yaw, String dim) {
            this.name = name; this.x = x; this.y = y; this.z = z; this.yaw = yaw; this.dim = dim;
        }
    }

    private final Activity activity;
    private final WindowManager wm;
    private final Host host;
    private final ExecutorService exec;
    private final Handler ui = new Handler(Looper.getMainLooper());

    private boolean visible = false;
    private boolean attached = false;
    private boolean compassAttached = false;
    private boolean mode3d = false;
    private boolean fullscreen = false;
    private float zoom = 1.5f; // pixels per block
    private float opacity = 0.90f;
    private int mapWdp = 190;
    private int mapHdp = 148;
    private String selfName = "";
    private double selfX = 0, selfY = 64, selfZ = 0;
    private float selfYaw = 0f;
    private String selfDim = "Overworld";
    private String wpName = "";
    private double wpX = 0, wpZ = 0;
    private boolean wpActive = false;
    private volatile List<MapPlayer> remotePlayers = new ArrayList<>();

    private FrameLayout root;
    private MapCanvasView canvas;
    private WindowManager.LayoutParams params;
    private TextView compassPill;
    private WindowManager.LayoutParams compassParams;
    private int savedW, savedH;
    private long lastNetPushMs = 0L;
    private final long[] snapshotBuf = new long[4];

    private final Runnable tickTask = new Runnable() {
        @Override public void run() {
            if (!visible && !wpActive) return;
            readLocalPos();
            updateCompassPill();
            if (visible && canvas != null) canvas.invalidate();
            long now = System.currentTimeMillis();
            if (now - lastNetPushMs >= 1500L) {
                lastNetPushMs = now;
                syncMapAndBadgesAsync();
            }
            boolean zeroBlock = dev.horizon.android.HorizonActivity.phase4Flag(
                    "FREEDOM_UI_ZERO_BLOCK", true);
            ui.postDelayed(this, zeroBlock ? 200L : 300L);
        }
    };

    public FreedomMapOverlay(Activity activity, Host host, ExecutorService exec) {
        this.activity = activity;
        this.wm = activity.getWindowManager();
        this.host = host;
        this.exec = exec;
        SharedPreferences sp = activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        this.wpActive = sp.getBoolean(KEY_WP_SET, false);
        this.wpName = sp.getString(KEY_WP_NAME, "Home");
        this.wpX = Double.longBitsToDouble(sp.getLong(KEY_WP_X, 0L));
        this.wpZ = Double.longBitsToDouble(sp.getLong(KEY_WP_Z, 0L));
    }

    public void setUsername(String u) {
        if (u != null && !u.trim().isEmpty()) selfName = u.trim();
    }

    public boolean isVisible() { return visible; }

    public void toggle() {
        if (visible) hide();
        else show();
    }

    public void show() {
        if (visible || activity.isFinishing() || activity.isDestroyed()) return;
        visible = true;
        ensureAttached();
        if (wpActive) ensureCompassAttached();
        ui.removeCallbacks(tickTask);
        ui.post(tickTask);
    }

    public void hide() {
        visible = false;
        detachMap();
        if (!wpActive) {
            ui.removeCallbacks(tickTask);
            detachCompass();
        }
    }

    public void onPause() {
        detachMap();
        detachCompass();
        ui.removeCallbacks(tickTask);
    }

    public void onResume() {
        if (visible) {
            ensureAttached();
            ui.removeCallbacks(tickTask);
            ui.post(tickTask);
        } else if (wpActive) {
            ensureCompassAttached();
            ui.removeCallbacks(tickTask);
            ui.post(tickTask);
        }
    }

    public void onDestroy() {
        visible = false;
        ui.removeCallbacks(tickTask);
        detachMap();
        detachCompass();
    }

    private void readLocalPos() {
        // Phase 4: lock-free native snapshot instead of a JSON JNI round trip.
        if (dev.horizon.android.HorizonActivity.phase4Flag("FREEDOM_UI_ZERO_BLOCK", true)) {
            if (!dev.horizon.android.HorizonActivity.readMapSnapshot(snapshotBuf)) return;
            selfX = snapshotBuf[0] / 1000.0;
            selfY = snapshotBuf[1] / 1000.0;
            selfZ = snapshotBuf[2] / 1000.0;
            int yawTenths = (int) (snapshotBuf[3] & 0xffffffffL);
            selfYaw = yawTenths / 10f;
            int dimCode = (int) (snapshotBuf[3] >> 32);
            selfDim = dimCode == 1 ? "The Nether" : (dimCode == 2 ? "The End" : "Overworld");
            return;
        }
        try {
            String raw = host.getPlayerPosJson();
            if (raw == null || raw.length() < 5) return;
            JSONObject o = new JSONObject(raw);
            if (o.has("x")) {
                selfX = o.optDouble("x", selfX);
                selfY = o.optDouble("y", selfY);
                selfZ = o.optDouble("z", selfZ);
                selfYaw = (float) o.optDouble("yaw", selfYaw);
                selfDim = o.optString("dimension", selfDim);
            }
        } catch (Throwable ignored) {}
    }

    private void syncMapAndBadgesAsync() {
        final String u = selfName;
        final double x = selfX, y = selfY, z = selfZ;
        final float yaw = selfYaw;
        final String dim = selfDim;
        exec.execute(new Runnable() {
            @Override public void run() {
                String base = FreedomSecurityManager.getPublicHttpBaseUrl(activity);
                if (!u.isEmpty()) {
                    try {
                        JSONObject p = new JSONObject();
                        p.put("username", u);
                        p.put("x", x); p.put("y", y); p.put("z", z);
                        p.put("yaw", yaw); p.put("dimension", dim);
                        httpPost(base + "/api/features/map/pos", p);
                    } catch (Throwable ignored) {}
                }
                String mRaw = httpGet(base + "/api/features/map/state");
                if (mRaw != null && !mRaw.isEmpty()) {
                    try {
                        JSONObject obj = new JSONObject(mRaw);
                        JSONArray arr = obj.optJSONArray("players");
                        if (arr != null) {
                            List<MapPlayer> next = new ArrayList<>();
                            for (int i = 0; i < arr.length(); i++) {
                                JSONObject mp = arr.optJSONObject(i);
                                if (mp == null) continue;
                                next.add(new MapPlayer(
                                        mp.optString("username", "?"),
                                        mp.optDouble("x", 0),
                                        mp.optDouble("y", 64),
                                        mp.optDouble("z", 0),
                                        (float) mp.optDouble("yaw", 0),
                                        mp.optString("dimension", "Overworld")));
                            }
                            remotePlayers = next;
                        }
                    } catch (Throwable ignored) {}
                }
                String profRaw = httpGet(base + "/api/features/profiles");
                if (profRaw != null && !profRaw.isEmpty() && activity instanceof dev.horizon.android.HorizonActivity) {
                    try {
                        ((dev.horizon.android.HorizonActivity) activity).syncPlayerBadgesFromJava(profRaw);
                    } catch (Throwable ignored) {}
                }
            }
        });
    }

    private void ensureAttached() {
        IBinder token = activity.getWindow() != null ? activity.getWindow().getDecorView().getWindowToken() : null;
        if (token == null || wm == null) return;
        if (root == null) buildMapView();
        if (params == null) {
            params = new WindowManager.LayoutParams(
                    dp(mapWdp), dp(mapHdp),
                    WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                            | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
                    PixelFormat.TRANSLUCENT);
            params.gravity = Gravity.TOP | Gravity.START;
            params.x = dp(10);
            params.y = dp(44);
        }
        params.token = token;
        if (!attached) {
            try {
                wm.addView(root, params);
                attached = true;
            } catch (Throwable ignored) {}
        }
    }

    private void detachMap() {
        if (attached && root != null && wm != null) {
            try { wm.removeViewImmediate(root); } catch (Throwable ignored) {}
        }
        attached = false;
    }

    private void ensureCompassAttached() {
        IBinder token = activity.getWindow() != null ? activity.getWindow().getDecorView().getWindowToken() : null;
        if (token == null || wm == null) return;
        if (compassPill == null) {
            compassPill = new TextView(activity);
            compassPill.setTextColor(0xFFFBBF24);
            compassPill.setTextSize(10.5f);
            compassPill.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
            compassPill.setPadding(dp(10), dp(4), dp(10), dp(4));
            GradientDrawable bg = new GradientDrawable();
            bg.setColor(0xCC070B14);
            bg.setCornerRadius(dp(12));
            bg.setStroke(dp(1), COL_CYAN);
            compassPill.setBackground(bg);
            compassPill.setOnClickListener(new View.OnClickListener() {
                @Override public void onClick(View v) { clearWaypoint(); }
            });
        }
        if (compassParams == null) {
            compassParams = new WindowManager.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT,
                    WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                    PixelFormat.TRANSLUCENT);
            compassParams.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
            compassParams.y = dp(10);
        }
        compassParams.token = token;
        if (!compassAttached) {
            try {
                wm.addView(compassPill, compassParams);
                compassAttached = true;
            } catch (Throwable ignored) {}
        }
    }

    private void detachCompass() {
        if (compassAttached && compassPill != null && wm != null) {
            try { wm.removeViewImmediate(compassPill); } catch (Throwable ignored) {}
        }
        compassAttached = false;
    }

    private void updateCompassPill() {
        if (!wpActive || compassPill == null) return;
        double dx = wpX - selfX;
        double dz = wpZ - selfZ;
        int dist = (int) Math.round(Math.hypot(dx, dz));
        double targetAngle = Math.toDegrees(Math.atan2(-dx, dz));
        double rel = ((targetAngle - selfYaw) % 360.0 + 540.0) % 360.0 - 180.0;
        String arrow = Math.abs(rel) < 22 ? "▲"
                : rel >= 22 && rel < 68 ? "↗"
                : rel >= 68 && rel < 112 ? "▶"
                : rel >= 112 && rel < 158 ? "↘"
                : rel <= -22 && rel > -68 ? "↖"
                : rel <= -68 && rel > -112 ? "◀"
                : rel <= -112 && rel > -158 ? "↙" : "▼";
        compassPill.setText(arrow + " " + wpName + " • " + dist + "m");
    }

    private void clearWaypoint() {
        wpActive = false;
        activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean(KEY_WP_SET, false).apply();
        host.onSetWaypoint("", 0, 0, true);
        detachCompass();
        Toast.makeText(activity, "Waypoint cleared", Toast.LENGTH_SHORT).show();
    }

    private void promptNewWaypoint(final double wx, final double wz) {
        final EditText input = new EditText(activity);
        input.setHint("Home / Base / Target");
        input.setText(wpName.isEmpty() ? "Base" : wpName);
        new AlertDialog.Builder(activity)
                .setTitle("Pin Waypoint (" + Math.round(wx) + ", " + Math.round(wz) + ")")
                .setView(input)
                .setPositiveButton("Save Pin", new DialogInterface.OnClickListener() {
                    @Override public void onClick(DialogInterface d, int w) {
                        String nm = input.getText().toString().trim();
                        if (nm.isEmpty()) nm = "Pin";
                        wpName = nm; wpX = wx; wpZ = wz; wpActive = true;
                        activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                                .putBoolean(KEY_WP_SET, true)
                                .putString(KEY_WP_NAME, wpName)
                                .putLong(KEY_WP_X, Double.doubleToRawLongBits(wx))
                                .putLong(KEY_WP_Z, Double.doubleToRawLongBits(wz))
                                .apply();
                        host.onSetWaypoint(wpName, wx, wz, false);
                        ensureCompassAttached();
                        updateCompassPill();
                        if (canvas != null) canvas.invalidate();
                    }
                })
                .setNeutralButton("Clear", new DialogInterface.OnClickListener() {
                    @Override public void onClick(DialogInterface d, int w) { clearWaypoint(); }
                })
                .setNegativeButton("Cancel", null)
                .show();
    }

    private void buildMapView() {
        root = new FrameLayout(activity);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(COL_BG);
        bg.setCornerRadius(dp(12));
        bg.setStroke(dp(1), 0xAA38BDF8);
        root.setBackground(bg);
        root.setAlpha(opacity);

        LinearLayout col = new LinearLayout(activity);
        col.setOrientation(LinearLayout.VERTICAL);

        // Top compact drag bar: 2D/3D | + | - | Full | X
        LinearLayout bar = new LinearLayout(activity);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setPadding(dp(6), dp(3), dp(4), dp(2));
        bar.setOnTouchListener(new View.OnTouchListener() {
            float dx0, dy0; int sx, sy;
            @Override public boolean onTouch(View v, MotionEvent ev) {
                if (fullscreen || params == null || !attached) return false;
                if (ev.getActionMasked() == MotionEvent.ACTION_DOWN) {
                    dx0 = ev.getRawX(); dy0 = ev.getRawY(); sx = params.x; sy = params.y; return true;
                } else if (ev.getActionMasked() == MotionEvent.ACTION_MOVE) {
                    params.x = Math.round(sx + (ev.getRawX() - dx0));
                    params.y = Math.round(sy + (ev.getRawY() - dy0));
                    try { wm.updateViewLayout(root, params); } catch (Throwable ignored) {}
                    return true;
                }
                return false;
            }
        });
        final TextView modeBtn = makeChip(mode3d ? "3D" : "2D", COL_GOLD);
        modeBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                mode3d = !mode3d;
                modeBtn.setText(mode3d ? "3D" : "2D");
                if (canvas != null) canvas.invalidate();
            }
        });
        bar.addView(modeBtn);
        TextView zIn = makeChip("+", COL_CYAN);
        zIn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { zoom = Math.min(4.0f, zoom * 1.3f); if (canvas != null) canvas.invalidate(); }
        });
        bar.addView(zIn);
        TextView zOut = makeChip("−", COL_CYAN);
        zOut.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { zoom = Math.max(0.5f, zoom / 1.3f); if (canvas != null) canvas.invalidate(); }
        });
        bar.addView(zOut);
        bar.addView(new View(activity), new LinearLayout.LayoutParams(0, 1, 1f));
        TextView fsBtn = makeChip("⛶", COL_TEXT);
        fsBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { toggleFullscreen(); }
        });
        bar.addView(fsBtn);
        TextView clBtn = makeChip("✕", COL_ROSE);
        clBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { hide(); }
        });
        bar.addView(clBtn);
        col.addView(bar);

        // Live Satellite Canvas
        canvas = new MapCanvasView(activity);
        col.addView(canvas, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));

        // Opacity Slider
        SeekBar opBar = new SeekBar(activity);
        opBar.setMax(70);
        opBar.setProgress(Math.round((opacity - 0.30f) * 100f));
        opBar.setPadding(dp(8), dp(2), dp(8), dp(4));
        opBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar sb, int p, boolean fromUser) {
                opacity = 0.30f + p / 100f;
                if (root != null) root.setAlpha(opacity);
            }
            @Override public void onStartTrackingTouch(SeekBar sb) {}
            @Override public void onStopTrackingTouch(SeekBar sb) {}
        });
        col.addView(opBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(18)));

        root.addView(col, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        // Drag-to-resize corner handle (bottom-right)
        View handle = new View(activity);
        GradientDrawable hBg = new GradientDrawable();
        hBg.setColor(0xAA38BDF8);
        hBg.setCornerRadius(dp(4));
        handle.setBackground(hBg);
        FrameLayout.LayoutParams hLp = new FrameLayout.LayoutParams(dp(14), dp(14));
        hLp.gravity = Gravity.BOTTOM | Gravity.END;
        hLp.rightMargin = dp(2);
        hLp.bottomMargin = dp(2);
        handle.setOnTouchListener(new View.OnTouchListener() {
            float rx0, ry0; int sw, sh;
            @Override public boolean onTouch(View v, MotionEvent ev) {
                if (fullscreen || params == null || !attached) return false;
                if (ev.getActionMasked() == MotionEvent.ACTION_DOWN) {
                    rx0 = ev.getRawX(); ry0 = ev.getRawY(); sw = params.width; sh = params.height; return true;
                } else if (ev.getActionMasked() == MotionEvent.ACTION_MOVE) {
                    params.width = Math.max(dp(130), Math.min(dp(480), Math.round(sw + (ev.getRawX() - rx0))));
                    params.height = Math.max(dp(110), Math.min(dp(340), Math.round(sh + (ev.getRawY() - ry0))));
                    try { wm.updateViewLayout(root, params); } catch (Throwable ignored) {}
                    return true;
                }
                return false;
            }
        });
        root.addView(handle, hLp);
    }

    private void toggleFullscreen() {
        if (params == null || !attached) return;
        DisplayMetrics dm = activity.getResources().getDisplayMetrics();
        if (!fullscreen) {
            savedW = params.width; savedH = params.height;
            params.width = Math.round(dm.widthPixels * 0.88f);
            params.height = Math.round(dm.heightPixels * 0.84f);
            params.x = Math.round(dm.widthPixels * 0.06f);
            params.y = Math.round(dm.heightPixels * 0.08f);
            fullscreen = true;
        } else {
            params.width = savedW > 0 ? savedW : dp(mapWdp);
            params.height = savedH > 0 ? savedH : dp(mapHdp);
            params.x = dp(10); params.y = dp(44);
            fullscreen = false;
        }
        try { wm.updateViewLayout(root, params); } catch (Throwable ignored) {}
    }

    private final class MapCanvasView extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path arrow = new Path();
        MapCanvasView(Context ctx) { super(ctx); }

        @Override public boolean onTouchEvent(MotionEvent ev) {
            if (ev.getActionMasked() == MotionEvent.ACTION_UP) {
                float cx = getWidth() / 2f;
                float cy = getHeight() / 2f;
                float dy = ev.getY() - cy;
                if (mode3d) dy /= 0.62f;
                double wx = selfX + (ev.getX() - cx) / zoom;
                double wz = selfZ + dy / zoom;
                promptNewWaypoint(wx, wz);
                return true;
            }
            return ev.getActionMasked() == MotionEvent.ACTION_DOWN;
        }

        @Override protected void onDraw(Canvas c) {
            int w = getWidth(), h = getHeight();
            float cx = w / 2f, cy = h / 2f;
            float yScale = mode3d ? 0.62f : 1.0f;

            // Terrain grid background (satellite style)
            paint.setColor(mode3d ? 0xFF0A1424 : 0xFF09131F);
            c.drawRect(0, 0, w, h, paint);
            paint.setColor(mode3d ? 0x331E3A5F : 0x3338BDF8);
            paint.setStrokeWidth(1f);
            float step = 16f * zoom;
            if (step >= 8f) {
                float offX = (float) ((-selfX * zoom) % step);
                float offZ = (float) ((-selfZ * zoom * yScale) % (step * yScale));
                for (float gx = offX; gx < w; gx += step) c.drawLine(gx, 0, gx, h, paint);
                for (float gy = offZ; gy < h; gy += step * yScale) c.drawLine(0, gy, w, gy, paint);
            }

            // Waypoint marker
            if (wpActive) {
                float wx = cx + (float) ((wpX - selfX) * zoom);
                float wy = cy + (float) ((wpZ - selfZ) * zoom * yScale);
                paint.setColor(COL_GOLD);
                c.drawCircle(wx, wy, dp(activity, 5), paint);
                paint.setTextSize(dp(activity, 8));
                c.drawText(wpName, wx + dp(activity, 6), wy + dp(activity, 3), paint);
            }

            // Remote players
            for (MapPlayer mp : remotePlayers) {
                if (mp.name.equalsIgnoreCase(selfName)) continue;
                float px = cx + (float) ((mp.x - selfX) * zoom);
                float py = cy + (float) ((mp.z - selfZ) * zoom * yScale);
                if (px < -10 || px > w + 10 || py < -10 || py > h + 10) continue;
                paint.setColor(COL_EMERALD);
                c.drawCircle(px, py, dp(activity, 4), paint);
                paint.setColor(COL_TEXT);
                paint.setTextSize(dp(activity, 7));
                c.drawText(mp.name, px + dp(activity, 5), py + dp(activity, 2), paint);
            }

            // Local player directional arrow
            c.save();
            c.translate(cx, cy);
            c.rotate(-selfYaw);
            arrow.reset();
            float r = dp(activity, 6);
            arrow.moveTo(0, r);
            arrow.lineTo(-r * 0.7f, -r * 0.7f);
            arrow.lineTo(0, -r * 0.35f);
            arrow.lineTo(r * 0.7f, -r * 0.7f);
            arrow.close();
            paint.setColor(COL_CYAN);
            c.drawPath(arrow, paint);
            c.restore();

            // Coords footer
            paint.setColor(0xCCB8D4EA);
            paint.setTextSize(dp(activity, 8));
            c.drawText(Math.round(selfX) + ", " + Math.round(selfY) + ", " + Math.round(selfZ) + "  [" + (mode3d ? "3D" : "2D") + "]",
                    dp(activity, 6), h - dp(activity, 5), paint);
        }
    }

    private TextView makeChip(String lbl, int col) {
        TextView tv = new TextView(activity);
        tv.setText(lbl);
        tv.setTextColor(col);
        tv.setTextSize(10f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setPadding(dp(activity, 5), dp(activity, 2), dp(activity, 5), dp(activity, 2));
        return tv;
    }

    private static String httpGet(String urlStr) {
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) new URL(urlStr).openConnection();
            c.setConnectTimeout(2500);
            c.setReadTimeout(2500);
            if (c.getResponseCode() >= 200 && c.getResponseCode() < 300) {
                try (BufferedReader br = new BufferedReader(new InputStreamReader(c.getInputStream(), StandardCharsets.UTF_8))) {
                    StringBuilder sb = new StringBuilder();
                    String l;
                    while ((l = br.readLine()) != null && sb.length() < 65536) sb.append(l);
                    return sb.toString();
                }
            }
        } catch (Throwable ignored) {
        } finally {
            if (c != null) c.disconnect();
        }
        return null;
    }

    private static void httpPost(String urlStr, JSONObject body) {
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) new URL(urlStr).openConnection();
            c.setRequestMethod("POST");
            c.setConnectTimeout(2500);
            c.setReadTimeout(2500);
            c.setDoOutput(true);
            c.setRequestProperty("Content-Type", "application/json; charset=utf-8");
            byte[] b = body.toString().getBytes(StandardCharsets.UTF_8);
            try (OutputStream os = c.getOutputStream()) { os.write(b); os.flush(); }
            c.getResponseCode();
        } catch (Throwable ignored) {
        } finally {
            if (c != null) c.disconnect();
        }
    }

    private static int dp(Activity a, int v) {
        return Math.round(v * a.getResources().getDisplayMetrics().density);
    }
    private int dp(int v) { return dp(activity, v); }
}
