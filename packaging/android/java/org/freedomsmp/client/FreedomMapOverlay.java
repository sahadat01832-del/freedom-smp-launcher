package org.freedomsmp.client;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.DialogInterface;
import android.content.SharedPreferences;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.util.Log;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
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
import java.util.concurrent.Executors;
import java.util.concurrent.ThreadFactory;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * REAL Live 2D & 3D Terrain Satellite Map backed by Horizon's minimap.rs chunk renderer.
 * - Background thread copies 128x128 vanilla MapColor ARGB pixels + heightmap via zero-alloc JNI.
 * - 2D Mode: renders actual live Minecraft terrain bitmap, water depth, cave mode, chunk borders,
 *   remote players (only with has_pos=true), waypoints, and directional player arrow.
 * - 3D Mode: renders a TRUE tilted height-extruded isometric relief terrain rasterizer with
 *   directional slope shading, extruded cliff/side walls, and elevated 3D player/waypoint pins.
 * - Master HUD toggle supported cleanly via setMasterHidden(boolean).
 */
public final class FreedomMapOverlay {
    public static final int TEX_SIZE = 128;
    private static final int TEX_LEN = TEX_SIZE * TEX_SIZE;
    private static final short HEIGHT_EMPTY = Short.MIN_VALUE;

    public interface Host {
        String getPlayerPosJson();
        void onSetWaypoint(String name, double x, double z, boolean clear);
        void onSetMinimapActive(boolean active);
        int copyMinimapPixels(int[] outArgb, short[] outHeight);
    }

    private static final String PREFS = "freedom_map_prefs";
    private static final String KEY_WP_NAME = "wp_name";
    private static final String KEY_WP_X = "wp_x";
    private static final String KEY_WP_Z = "wp_z";
    private static final String KEY_WP_SET = "wp_set";
    private static final String KEY_CHUNK_BORDERS = "chunk_borders";

    private static final int COL_BG = 0xE6070B14;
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
    // Dedicated fast thread for zero-alloc minimap terrain pulls so HTTP timeouts
    // on `hubExec` never stall the live satellite map on "Waiting for live chunks...".
    private final ExecutorService terrainExec = Executors.newSingleThreadExecutor(new ThreadFactory() {
        @Override public Thread newThread(Runnable r) {
            Thread t = new Thread(r, "freedom-map-terrain");
            t.setDaemon(true);
            return t;
        }
    });
    private final Handler ui = new Handler(Looper.getMainLooper());

    private boolean visible = false;
    private boolean masterHidden = false;
    private boolean attached = false;
    private boolean compassAttached = false;
    private boolean mode3d = false;
    private boolean fullscreen = false;
    private boolean showChunkBorders = true;
    private volatile boolean isCaveLayer = false;
    private volatile boolean hasRealTerrain = false;
    private float zoom = 1.5f; // screen px per block
    private float opacity = 0.92f;
    private int mapWdp = 204;
    private int mapHdp = 160;
    private String selfName = "";
    private double selfX = 0, selfY = 64, selfZ = 0;
    private float selfYaw = 0f;
    private String selfDim = "Overworld";
    private String wpName = "";
    private double wpX = 0, wpZ = 0;
    private boolean wpActive = false;
    private volatile List<MapPlayer> remotePlayers = new ArrayList<>();

    // Preallocated zero-churn terrain buffers (touched ONLY on exec thread except swapped Bitmap upload)
    private final int[] rawArgb = new int[TEX_LEN];
    private final short[] rawHeight = new short[TEX_LEN];
    private final int[] isoArgb = new int[TEX_LEN];
    private final Bitmap terrain2dBmp = Bitmap.createBitmap(TEX_SIZE, TEX_SIZE, Bitmap.Config.ARGB_8888);
    private final Bitmap terrain3dBmp = Bitmap.createBitmap(TEX_SIZE, TEX_SIZE, Bitmap.Config.ARGB_8888);
    private final Object bmpLock = new Object();
    private static final float ISO_TILT_Y = 0.72f;
    private volatile int lastTerrainSeq = 0;
    private volatile int terrainBaseY = 64;
    private volatile float lastReliefScale = 0.55f;
    private volatile boolean terrainPullInFlight = false;
    private long lastTerrainPullMs = 0L;
    private long lastNetPushMs = 0L;
    private long lastAttachWarnMs = 0L;
    private final long[] snapshotBuf = new long[4];

    private FrameLayout root;
    private MapCanvasView canvas;
    private WindowManager.LayoutParams params;
    private TextView compassPill;
    private WindowManager.LayoutParams compassParams;
    private TextView modeBadge;
    private int savedW, savedH;

    private final Runnable tickTask = new Runnable() {
        @Override public void run() {
            if ((!visible && !wpActive) || masterHidden) return;
            if (visible && !attached) ensureAttached();
            if (wpActive && !compassAttached) ensureCompassAttached();
            readLocalPos();
            updateCompassPill();
            long now = System.currentTimeMillis();
            if (visible && !terrainPullInFlight && (now - lastTerrainPullMs) >= 180L) {
                lastTerrainPullMs = now;
                pullRealTerrainAsync();
            }
            if (visible && canvas != null) canvas.invalidate();
            if (now - lastNetPushMs >= 1500L) {
                lastNetPushMs = now;
                syncMapAndBadgesAsync();
            }
            ui.postDelayed(this, visible ? 100L : 200L);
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
        this.showChunkBorders = sp.getBoolean(KEY_CHUNK_BORDERS, true);
    }

    public void setUsername(String u) {
        if (u != null && !u.trim().isEmpty()) selfName = u.trim();
    }

    public boolean isVisible() { return visible; }

    public void setMasterHidden(boolean hidden) {
        if (this.masterHidden == hidden) return;
        this.masterHidden = hidden;
        if (hidden) {
            if (root != null) root.setVisibility(View.GONE);
            if (compassPill != null) compassPill.setVisibility(View.GONE);
            ui.removeCallbacks(tickTask);
        } else {
            if (visible) {
                if (root != null) root.setVisibility(View.VISIBLE);
                ensureAttached();
            }
            if (wpActive) {
                if (compassPill != null) compassPill.setVisibility(View.VISIBLE);
                ensureCompassAttached();
            }
            if (visible || wpActive) {
                ui.removeCallbacks(tickTask);
                ui.post(tickTask);
            }
        }
    }

    public void toggle() {
        if (visible) hide();
        else show();
    }

    public void show() {
        if (visible || activity.isFinishing() || activity.isDestroyed()) return;
        visible = true;
        try { host.onSetMinimapActive(true); } catch (Throwable ignored) {}
        if (!masterHidden) {
            ensureAttached();
            if (root != null) root.setVisibility(View.VISIBLE);
            if (wpActive) {
                ensureCompassAttached();
                if (compassPill != null) compassPill.setVisibility(View.VISIBLE);
            }
            ui.removeCallbacks(tickTask);
            ui.post(tickTask);
        }
    }

    public void hide() {
        visible = false;
        try { host.onSetMinimapActive(false); } catch (Throwable ignored) {}
        if (root != null && attached) root.setVisibility(View.GONE);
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
        if (masterHidden) return;
        if (visible) {
            try { host.onSetMinimapActive(true); } catch (Throwable ignored) {}
            ensureAttached();
            if (root != null) root.setVisibility(View.VISIBLE);
            if (wpActive) ensureCompassAttached();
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
        try { host.onSetMinimapActive(false); } catch (Throwable ignored) {}
        ui.removeCallbacks(tickTask);
        detachMap();
        detachCompass();
        try { terrainExec.shutdownNow(); } catch (Throwable ignored) {}
        synchronized (bmpLock) {
            if (!terrain2dBmp.isRecycled()) terrain2dBmp.recycle();
            if (!terrain3dBmp.isRecycled()) terrain3dBmp.recycle();
        }
    }

    private void readLocalPos() {
        try {
            if (dev.horizon.android.HorizonActivity.readMapSnapshot(snapshotBuf)) {
                selfX = snapshotBuf[0] / 1000.0;
                selfY = snapshotBuf[1] / 1000.0;
                selfZ = snapshotBuf[2] / 1000.0;
                selfYaw = ((int) (snapshotBuf[3] & 0xffffffffL)) / 10.0f;
                int dimCode = (int) (snapshotBuf[3] >> 32);
                selfDim = dimCode == 1 ? "Nether" : (dimCode == 2 ? "End" : "Overworld");
                return;
            }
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

    private void pullRealTerrainAsync() {
        terrainPullInFlight = true;
        terrainExec.execute(new Runnable() {
            @Override public void run() {
                try {
                    int tag = host.copyMinimapPixels(rawArgb, rawHeight);
                    if (tag == 0) {
                        return;
                    }
                    int seq = tag & 0x3fffffff;
                    boolean cave = (tag & 0x40000000) != 0;
                    if (seq == lastTerrainSeq && hasRealTerrain && !mode3d) {
                        return;
                    }
                    lastTerrainSeq = seq;
                    isCaveLayer = cave;
                    // Rasterize TRUE 3D height-extruded isometric relief terrain off the UI thread.
                    rasterizeIsometric3D();
                    synchronized (bmpLock) {
                        if (!terrain2dBmp.isRecycled()) {
                            terrain2dBmp.setPixels(rawArgb, 0, TEX_SIZE, 0, 0, TEX_SIZE, TEX_SIZE);
                        }
                        if (!terrain3dBmp.isRecycled()) {
                            terrain3dBmp.setPixels(isoArgb, 0, TEX_SIZE, 0, 0, TEX_SIZE, TEX_SIZE);
                        }
                    }
                    hasRealTerrain = true;
                    ui.post(new Runnable() {
                        @Override public void run() {
                            if (visible && canvas != null) canvas.invalidate();
                            if (modeBadge != null) {
                                modeBadge.setText(mode3d ? (isCaveLayer ? "3D CAVE" : "3D LIVE") : (isCaveLayer ? "2D CAVE" : "2D LIVE"));
                            }
                        }
                    });
                } catch (Throwable t) {
                    Log.w("FreedomMap", "pullRealTerrain failed: " + t.getMessage());
                } finally {
                    terrainPullInFlight = false;
                }
            }
        });
    }

    /**
     * Back-to-front height-extruded tilted isometric terrain rasterizer using REAL
     * Minecraft MapColor pixels + per-column heightmap (mountains, trees, buildings, cliffs).
     */
    private void rasterizeIsometric3D() {
        // Subtle atmospheric sky-to-horizon backdrop (no harsh black bars)
        for (int py = 0; py < TEX_SIZE; py++) {
            float t = py / (float) (TEX_SIZE - 1);
            int br = Math.round(14 + 6 * t);
            int bg = Math.round(24 + 12 * t);
            int bb = Math.round(44 + 18 * t);
            int rowCol = 0xFF000000 | (br << 16) | (bg << 8) | bb;
            int off = py * TEX_SIZE;
            for (int px = 0; px < TEX_SIZE; px++) {
                isoArgb[off + px] = rowCol;
            }
        }
        // Compute reference base elevation from valid columns so relief centers cleanly
        long sum = 0L;
        int cnt = 0;
        int minH = Integer.MAX_VALUE;
        int maxH = Integer.MIN_VALUE;
        for (int i = 0; i < TEX_LEN; i += 2) {
            short h = rawHeight[i];
            if (h != HEIGHT_EMPTY) {
                sum += h;
                cnt++;
                if (h < minH) minH = h;
                if (h > maxH) maxH = h;
            }
        }
        int baseH = cnt > 0 ? (int) (sum / cnt) : (int) Math.round(selfY);
        terrainBaseY = baseH;
        int span = Math.max(8, maxH - minH);
        // Stronger, crisper relief while keeping extreme peaks framed cleanly
        float reliefScale = Math.min(0.85f, 26.0f / span);
        lastReliefScale = reliefScale;

        // Back-to-front scan (z from north=0 to south=127) with tilted Y-foreshortening + cliff skirts
        final float cyOff = TEX_SIZE * 0.54f;
        for (int z = 0; z < TEX_SIZE; z++) {
            float syBase = cyOff + (z - 64) * ISO_TILT_Y;
            for (int x = 0; x < TEX_SIZE; x++) {
                int idx = z * TEX_SIZE + x;
                short h = rawHeight[idx];
                if (h == HEIGHT_EMPTY) continue;
                int col = rawArgb[idx];
                int a = (col >>> 24) & 0xFF;
                if (a < 20) continue;

                // Directional slope lighting from northwest sun + ambient ridge contrast
                short hW = (x > 0 && rawHeight[idx - 1] != HEIGHT_EMPTY) ? rawHeight[idx - 1] : h;
                short hE = (x + 1 < TEX_SIZE && rawHeight[idx + 1] != HEIGHT_EMPTY) ? rawHeight[idx + 1] : h;
                short hN = (z > 0 && rawHeight[idx - TEX_SIZE] != HEIGHT_EMPTY) ? rawHeight[idx - TEX_SIZE] : h;
                short hS = (z + 1 < TEX_SIZE && rawHeight[idx + TEX_SIZE] != HEIGHT_EMPTY)
                        ? rawHeight[idx + TEX_SIZE] : (short) (h - 2);
                float slope = (h - hW) * 0.65f + (h - hN) * 0.85f - (hE - h) * 0.25f;
                float elevBoost = Math.max(-0.10f, Math.min(0.18f, (h - baseH) * 0.008f));
                float shade = 1.0f + elevBoost + Math.max(-0.34f, Math.min(0.32f, slope * 0.09f));
                // Subtle aerial depth fade for distant northern ridges
                float depthFade = 0.86f + 0.14f * (z / (float) TEX_SIZE);
                float light = shade * depthFade;

                int r = Math.min(255, Math.max(0, Math.round(((col >>> 16) & 0xFF) * light)));
                int g = Math.min(255, Math.max(0, Math.round(((col >>> 8) & 0xFF) * light)));
                int b = Math.min(255, Math.max(0, Math.round((col & 0xFF) * light)));
                int topColor = 0xFF000000 | (r << 16) | (g << 8) | b;

                // Extruded darker cliff/side-wall color (east edge darkened slightly more)
                float wallMul = (hE < h) ? 0.50f : 0.62f;
                int wr = (int) (r * wallMul);
                int wg = (int) (g * (wallMul - 0.02f));
                int wb = (int) (b * (wallMul + 0.05f));
                int wallColor = 0xFF000000 | (wr << 16) | (wg << 8) | wb;

                int syTop = Math.round(syBase - (h - baseH) * reliefScale);
                int sySouth = Math.round(cyOff + (z + 1 - 64) * ISO_TILT_Y - (hS - baseH) * reliefScale);
                int syBottom = Math.max(syTop, Math.min(TEX_SIZE - 1, sySouth));

                // Draw column top + vertical cliff skirt down to south neighbor
                int clampedTop = Math.max(0, Math.min(TEX_SIZE - 1, syTop));
                isoArgb[clampedTop * TEX_SIZE + x] = topColor;
                for (int py = clampedTop + 1; py <= syBottom; py++) {
                    if (py >= 0 && py < TEX_SIZE) {
                        isoArgb[py * TEX_SIZE + x] = wallColor;
                    }
                }
            }
        }
    }

    public void triggerBadgeSyncAsync() {
        exec.execute(new Runnable() {
            @Override public void run() {
                syncBadgesOnly();
            }
        });
    }

    private void syncBadgesOnly() {
        String base = FreedomSecurityManager.getPublicHttpBaseUrl(activity);
        String profRaw = httpGet(base + "/api/features/profiles");
        if (profRaw != null && !profRaw.isEmpty() && activity instanceof dev.horizon.android.HorizonActivity) {
            try {
                ((dev.horizon.android.HorizonActivity) activity).syncPlayerBadgesFromJava(profRaw);
            } catch (Throwable ignored) {}
        }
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
                        p.put("device_hash", FreedomSecurityManager.computeDeviceHash(activity));
                        String tok = FreedomSecurityManager.getSessionToken(activity);
                        if (!tok.isEmpty()) p.put("session_token", tok);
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
                                // Skip players without real reported coords (fixes phantom 0,64,0 pins)
                                if (!mp.optBoolean("has_pos", mp.has("x") && mp.has("z"))) continue;
                                if (!mp.has("x") || !mp.has("z")) continue;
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
                syncBadgesOnly();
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
            } catch (Throwable t) {
                long now = System.currentTimeMillis();
                if (now - lastAttachWarnMs > 5000L) {
                    lastAttachWarnMs = now;
                    Log.w("FreedomMap", "addView(map) failed, will retry: " + t.getMessage());
                }
            }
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
            } catch (Throwable t) {
                long now = System.currentTimeMillis();
                if (now - lastAttachWarnMs > 5000L) {
                    lastAttachWarnMs = now;
                    Log.w("FreedomMap", "addView(compass) failed, will retry: " + t.getMessage());
                }
            }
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
                        if (!masterHidden) ensureCompassAttached();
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

        // Top compact drag bar: 2D/3D | Borders | + | - | Full | X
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
                if (modeBadge != null) {
                    modeBadge.setText(mode3d ? (isCaveLayer ? "3D CAVE" : "3D LIVE") : (isCaveLayer ? "2D CAVE" : "2D LIVE"));
                }
                lastTerrainPullMs = 0L;
                if (canvas != null) canvas.invalidate();
            }
        });
        bar.addView(modeBtn);

        final TextView gridBtn = makeChip(showChunkBorders ? "CHK" : "chk", showChunkBorders ? COL_EMERALD : 0xFF64748B);
        gridBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                showChunkBorders = !showChunkBorders;
                activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                        .putBoolean(KEY_CHUNK_BORDERS, showChunkBorders).apply();
                gridBtn.setText(showChunkBorders ? "CHK" : "chk");
                gridBtn.setTextColor(showChunkBorders ? COL_EMERALD : 0xFF64748B);
                if (canvas != null) canvas.invalidate();
            }
        });
        bar.addView(gridBtn);

        TextView zIn = makeChip("+", COL_CYAN);
        zIn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { zoom = Math.min(8.0f, zoom * 1.3f); if (canvas != null) canvas.invalidate(); }
        });
        bar.addView(zIn);
        TextView zOut = makeChip("−", COL_CYAN);
        zOut.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { zoom = Math.max(0.75f, zoom / 1.3f); if (canvas != null) canvas.invalidate(); }
        });
        bar.addView(zOut);

        modeBadge = makeChip("2D LIVE", 0xFF94A3B8);
        modeBadge.setTextSize(8f);
        bar.addView(modeBadge);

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

        // Live Real Terrain Satellite Canvas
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
                    params.width = Math.max(dp(150), Math.min(dp(500), Math.round(sw + (ev.getRawX() - rx0))));
                    params.height = Math.max(dp(120), Math.min(dp(360), Math.round(sh + (ev.getRawY() - ry0))));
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
        private final Paint bmpPaint = new Paint(Paint.FILTER_BITMAP_FLAG);
        private final Path arrow = new Path();
        private final Rect srcRect = new Rect();
        private final RectF dstRect = new RectF();
        MapCanvasView(Context ctx) { super(ctx); }

        private float effectiveZoom(int w, int h) {
            if (!fullscreen || w <= 0 || h <= 0) return zoom;
            float fit = Math.min(w / (float) TEX_SIZE, h / (float) TEX_SIZE);
            return Math.max(zoom, fit);
        }

        @Override public boolean onTouchEvent(MotionEvent ev) {
            if (ev.getActionMasked() == MotionEvent.ACTION_UP) {
                int w = getWidth(), h = getHeight();
                float z = effectiveZoom(w, h);
                float cx = w / 2f;
                float cy = h / 2f;
                float dy = ev.getY() - cy;
                if (mode3d) dy = (ev.getY() - cy - (TEX_SIZE * 0.54f - 64f) * z) / ISO_TILT_Y;
                double wx = selfX + (ev.getX() - cx) / z;
                double wz = selfZ + dy / z;
                promptNewWaypoint(wx, wz);
                return true;
            }
            return ev.getActionMasked() == MotionEvent.ACTION_DOWN;
        }

        @Override protected void onDraw(Canvas c) {
            int w = getWidth(), h = getHeight();
            if (w <= 0 || h <= 0) return;
            float z = effectiveZoom(w, h);
            float cx = w / 2f, cy = h / 2f;
            float yScale = mode3d ? ISO_TILT_Y : 1.0f;
            float isoOffsetY = mode3d ? (TEX_SIZE * 0.54f - 64f) * z : 0f;
            float relief = lastReliefScale;

            // Background void
            paint.setColor(0xFF0A1220);
            c.drawRect(0, 0, w, h, paint);

            boolean hasDst = false;
            if (hasRealTerrain) {
                // Draw zoomed crop with UNIFORM aspect ratio (`z` px per texel on both X and Y)
                // so chunk borders, remote players, waypoints, and tap-to-pin match terrain 1:1.
                float halfW = (w / 2f) / z;
                float halfH = (h / 2f) / z;
                int srcL = Math.max(0, (int) Math.floor(64f - halfW));
                int srcR = Math.min(TEX_SIZE, (int) Math.ceil(64f + halfW));
                int srcT = Math.max(0, (int) Math.floor(64f - halfH));
                int srcB = Math.min(TEX_SIZE, (int) Math.ceil(64f + halfH));
                srcRect.set(srcL, srcT, srcR, srcB);
                dstRect.set(
                        cx + (srcL - 64f) * z,
                        cy + (srcT - 64f) * z,
                        cx + (srcR - 64f) * z,
                        cy + (srcB - 64f) * z);
                hasDst = true;
                synchronized (bmpLock) {
                    Bitmap activeBmp = mode3d ? terrain3dBmp : terrain2dBmp;
                    if (!activeBmp.isRecycled()) {
                        bmpPaint.setFilterBitmap(mode3d);
                        c.drawBitmap(activeBmp, srcRect, dstRect, bmpPaint);
                    }
                }
            } else {
                paint.setColor(0xFF94A3B8);
                paint.setTextSize(dp(activity, 9));
                paint.setTextAlign(Paint.Align.CENTER);
                c.drawText("Waiting for live chunks...", cx, cy, paint);
                paint.setTextAlign(Paint.Align.LEFT);
            }

            // Optional subtle chunk border overlay clipped STRICTLY inside the real terrain rect
            if (showChunkBorders && hasDst) {
                float step = 16f * z;
                if (step >= 10f) {
                    c.save();
                    c.clipRect(dstRect);
                    paint.setColor(0x2EFFFFFF);
                    paint.setStrokeWidth(1f);
                    float offX = cx + (float) (((Math.floor(selfX / 16.0) * 16.0) - selfX) * z);
                    while (offX > dstRect.left) offX -= step;
                    for (float gx = offX; gx < dstRect.right; gx += step) c.drawLine(gx, dstRect.top, gx, dstRect.bottom, paint);
                    float stepZ = step * yScale;
                    float offZ = cy + isoOffsetY + (float) (((Math.floor(selfZ / 16.0) * 16.0) - selfZ) * z * yScale);
                    while (offZ > dstRect.top) offZ -= stepZ;
                    for (float gy = offZ; gy < dstRect.bottom; gy += stepZ) c.drawLine(dstRect.left, gy, dstRect.right, gy, paint);
                    c.restore();
                }
            }

            // Waypoint pin (elevated stalk in 3D mode)
            if (wpActive) {
                float wx = cx + (float) ((wpX - selfX) * z);
                float wy = cy + isoOffsetY + (float) ((wpZ - selfZ) * z * yScale);
                if (mode3d) {
                    paint.setColor(0xAAFBBF24);
                    paint.setStrokeWidth(dp(activity, 1));
                    c.drawLine(wx, wy, wx, wy - dp(activity, 12), paint);
                    wy -= dp(activity, 12);
                }
                paint.setColor(COL_GOLD);
                c.drawCircle(wx, wy, dp(activity, 5), paint);
                paint.setTextSize(dp(activity, 8));
                c.drawText(wpName, wx + dp(activity, 6), wy + dp(activity, 3), paint);
            }

            // Remote players (elevated 3D stalks using EXACT same reliefScale as rasterizeIsometric3D!)
            for (MapPlayer mp : remotePlayers) {
                if (mp.name.equalsIgnoreCase(selfName)) continue;
                float px = cx + (float) ((mp.x - selfX) * z);
                float py = cy + isoOffsetY + (float) ((mp.z - selfZ) * z * yScale);
                if (px < -12 || px > w + 12 || py < -12 || py > h + 12) continue;
                if (mode3d) {
                    float elev = (float) ((mp.y - terrainBaseY) * relief * z);
                    paint.setColor(0x9910B981);
                    paint.setStrokeWidth(1.5f);
                    c.drawLine(px, py, px, py - elev, paint);
                    py -= elev;
                }
                paint.setColor(COL_EMERALD);
                c.drawCircle(px, py, dp(activity, 4), paint);
                paint.setColor(COL_TEXT);
                paint.setTextSize(dp(activity, 7));
                c.drawText(mp.name, px + dp(activity, 5), py + dp(activity, 2), paint);
            }

            // Local player directional arrow (Minecraft yaw: 0=South/+Z, -90=East/+X, 180=North/-Z)
            // With arrow tip drawn at (0, +r) = South, Canvas.rotate(+selfYaw) points accurately!
            float selfPy = mode3d
                    ? cy + isoOffsetY - (float) ((selfY - terrainBaseY) * relief * z)
                    : cy;
            c.save();
            c.translate(cx, selfPy);
            c.rotate(selfYaw);
            arrow.reset();
            float r = dp(activity, 6);
            arrow.moveTo(0, r);
            arrow.lineTo(-r * 0.7f, -r * 0.7f);
            arrow.lineTo(0, -r * 0.35f);
            arrow.lineTo(r * 0.7f, -r * 0.7f);
            arrow.close();
            paint.setColor(0xFF070B14);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(2.5f);
            c.drawPath(arrow, paint);
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(COL_CYAN);
            c.drawPath(arrow, paint);
            c.restore();

            // Coords + north indicator footer
            paint.setColor(0xCC070B14);
            c.drawRect(0, h - dp(activity, 14), w, h, paint);
            paint.setColor(0xFFE2E8F0);
            paint.setTextSize(dp(activity, 8));
            c.drawText(
                    "N↑  " + Math.round(selfX) + ", " + Math.round(selfY) + ", " + Math.round(selfZ)
                            + "  •  " + selfDim + (isCaveLayer ? " (Cave)" : ""),
                    dp(activity, 6), h - dp(activity, 4), paint);
        }
    }

    private TextView makeChip(String lbl, int col) {
        TextView tv = new TextView(activity);
        tv.setText(lbl);
        tv.setTextColor(col);
        tv.setTextSize(9.5f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setPadding(dp(activity, 4), dp(activity, 2), dp(activity, 4), dp(activity, 2));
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
