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
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.text.InputType;
import android.util.DisplayMetrics;
import android.util.Log;
import android.view.GestureDetector;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.ScaleGestureDetector;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ThreadFactory;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Xaero-Style Persistent World Map + Crisp Corner Minimap backed by Horizon's real `minimap.rs`
 * terrain renderer + `FreedomWorldMapStore` (512x512 persistent region cache, 0% extra server CPU).
 *
 * - Mode A (Corner Minimap): top-right draggable S/M/L square/circle HUD, North-Lock or
 *   Rotate-With-Player, live coords + Y + N/E/S/W rim labels, nearby online players,
 *   directional waypoint edge arrows, 1-tap expands to Fullscreen World Map.
 * - Mode B (Fullscreen World Map): Google-Maps-style 1-finger pan + 2-finger pinch-zoom
 *   (0.15x..8x), Surface/Cave toggle, Chunk Grid, multi-waypoint create/edit/delete/toggle/TP,
 *   and live online players fetched via OP_API_PROXY (0x07) off the UI thread.
 */
public final class FreedomMapOverlay {
    public static final int TEX_SIZE = FreedomWorldMapStore.TEX_SIZE;
    private static final int TEX_LEN = TEX_SIZE * TEX_SIZE;
    private static final String PREFS = "freedom_map_prefs";
    private static final String KEY_CHUNK_BORDERS = "chunk_borders";
    private static final String KEY_MM_ROTATE = "mm_rotate";
    private static final String KEY_MM_ROUND = "mm_round";
    private static final String KEY_MM_SIZE = "mm_size"; // 0=S(110dp), 1=M(145dp), 2=L(185dp)
    private static final String KEY_MODE_3D = "mode_3d";
    private static final String KEY_SHOW_MY_LOCATION = "show_my_location";
    private static final String KEY_VISIBLE = "visible";
    private static final int[] MM_SIZES_DP = {110, 145, 185};
    private static final String[] MM_SIZE_LABELS = {"S", "M", "L"};
    private static final int ISO_GRID = 96;
    private static final int ISO_BMP_W = 320;
    private static final int ISO_BMP_H = 240;

    private static final int COL_BG = 0xEA05080F;
    private static final int COL_GOLD = 0xFF2DD4BF;
    private static final int COL_CYAN = 0xFF60A5FA;
    private static final int COL_EMERALD = 0xFF34D399;
    private static final int COL_ROSE = 0xFFFB7185;
    private static final int COL_TEXT = 0xFFF8FAFC;
    private static final int COL_MUTED = 0xFF94A3B8;

    public interface Host {
        String getPlayerPosJson();
        void onSetWaypoint(String name, double x, double z, boolean clear);
        void onSetMinimapActive(boolean active);
        int copyMinimapPixels(int[] outArgb, short[] outHeight);
        int copyMinimapSnapshot(int[] outArgb, short[] outHeight, long[] outMeta);
        void onSendQuickCommand(String cmd);
    }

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
    private final FreedomWorldMapStore store;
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
    private boolean overlaySuppressed = false;
    private volatile boolean inWorld = false;
    private boolean attached = false;
    private boolean compassAttached = false;
    private boolean fullscreen = false;
    private boolean showChunkBorders = true;
    private boolean mmRotate = false;
    private boolean mmRound = false;
    private boolean mode3d = false;
    private volatile boolean showMyLocation = true;
    private String selfTeam = "";
    private int mmSizeIdx = 1; // M (145dp)
    private boolean viewCave = false;
    private volatile boolean autoCaveDetected = false;
    private boolean manualLayerOverride = false;
    private volatile boolean hasRealTerrain = false;

    // Fullscreen camera state (world coords + screen px/block)
    private double camX = 0.0, camZ = 0.0;
    private float fsZoom = 1.5f;
    private float mmZoom = 1.0f;
    private String selfName = "";
    private double selfX = 0, selfY = 64, selfZ = 0;
    private float selfYaw = 0f;
    private int selfDimCode = 0;
    private String selfDim = "Overworld";
    private List<FreedomWorldMapStore.Waypoint> waypoints;
    private volatile List<MapPlayer> remotePlayers = new ArrayList<>();

    private final int[] rawArgb = new int[TEX_LEN];
    private final short[] rawHeight = new short[TEX_LEN];
    private final long[] metaBuf = new long[4];
    private final long[] snapshotBuf = new long[4];
    private volatile int lastTerrainSeq = 0;
    private volatile boolean terrainPullInFlight = false;
    private volatile boolean isoRenderInFlight = false;
    private volatile Bitmap terrain3dBmp = null;
    private volatile double isoCamX = Double.NaN, isoCamZ = Double.NaN;
    private volatile String isoLayerKey = "";
    private volatile int isoStep = 1;
    private volatile float isoBaseH = 64f;
    private final int[] isoSampleArgb = new int[ISO_GRID * ISO_GRID];
    private final short[] isoSampleHeight = new short[ISO_GRID * ISO_GRID];
    private long lastTerrainPullMs = 0L;
    private long lastIsoPullMs = 0L;
    private long lastNetPushMs = 0L;
    private long lastBadgePushMs = 0L;
    private long lastAttachWarnMs = 0L;

    private FrameLayout root;
    private LinearLayout fsToolbar;
    private FrameLayout fsControls;
    private TextView mmFooter;
    private TextView layerBtn, modeBtn, locBtn, gridBtn, rotBtn, shapeBtn, sizeBtn, wpBtn, playersBtn;
    private MapCanvasView canvas;
    private WindowManager.LayoutParams params;
    private int cornerX = -1, cornerY = -1;
    private TextView compassPill;
    private WindowManager.LayoutParams compassParams;
    private ScaleGestureDetector scaleDetector;
    private GestureDetector gestureDetector;

    // Dirty-only state: UI redraws happen only on real changes.
    private double drawnX = Double.NaN, drawnZ = Double.NaN;
    private float drawnYaw = Float.NaN;
    private volatile boolean needsRedraw = true;
    private int seenTerrainRev = -1;
    private int seenPlayerChunkX = Integer.MIN_VALUE, seenPlayerChunkZ = Integer.MIN_VALUE;
    private long lastServerSyncMs = 0L;

    private long lastInvalidatePostMs = 0L;
    private volatile boolean invalidateScheduled = false;
    private final Runnable doInvalidateUi = new Runnable() {
        @Override public void run() {
            invalidateScheduled = false;
            lastInvalidatePostMs = System.currentTimeMillis();
            needsRedraw = true;
            if (visible && !overlaySuppressed && canvas != null) canvas.invalidate();
        }
    };
    private final Runnable invalidateUi = new Runnable() {
        @Override public void run() {
            // Coalesce burst thumbnail/region loads to ~16 Hz max to prevent map flicker.
            if (invalidateScheduled) return;
            invalidateScheduled = true;
            long delay = Math.max(0L, 60L - (System.currentTimeMillis() - lastInvalidatePostMs));
            ui.postDelayed(doInvalidateUi, delay);
        }
    };

    private final Runnable tickTask = new Runnable() {
        @Override public void run() {
            if (masterHidden) return;
            readLocalPos();
            boolean hasTarget = inWorld && activeTargetWaypoint() != null;
            if (visible && inWorld && !attached) ensureAttached();
            if (root != null) {
                int wantVis = (visible && inWorld && !masterHidden && !overlaySuppressed) ? View.VISIBLE : View.GONE;
                if (root.getVisibility() != wantVis) root.setVisibility(wantVis);
            }
            if (hasTarget && !compassAttached && !fullscreen && !overlaySuppressed) ensureCompassAttached();
            if (compassPill != null) {
                compassPill.setVisibility((hasTarget && !fullscreen && !overlaySuppressed) ? View.VISIBLE : View.GONE);
            }
            updateCompassPill();
            long now = System.currentTimeMillis();
            // Terrain refresh is event-driven: pull only when Rust recorded new
            // surface data (new chunk / block edit) or the player crossed a
            // chunk border. Do NOT advance seenTerrainRev until pullRealTerrainAsync
            // receives a real non-zero snapshot (tag != 0).
            int rev = dev.horizon.android.HorizonActivity.readMinimapRevision();
            int pcx = ((int) Math.floor(selfX)) >> 4;
            int pcz = ((int) Math.floor(selfZ)) >> 4;
            boolean newTerrain = rev != seenTerrainRev
                    || pcx != seenPlayerChunkX || pcz != seenPlayerChunkZ;
            if (inWorld && newTerrain && !terrainPullInFlight && (now - lastTerrainPullMs) >= 300L) {
                lastTerrainPullMs = now;
                pullRealTerrainAsync(rev, pcx, pcz);
            }
            // Redraw only when the player marker moved > 0.25 blocks or turned
            // > 2 degrees, a tile changed, or the user panned / zoomed / tapped.
            boolean moved = Double.isNaN(drawnX)
                    || Math.hypot(selfX - drawnX, selfZ - drawnZ) > 0.25;
            float yawDiff = Math.abs(((selfYaw - drawnYaw) % 360f + 540f) % 360f - 180f);
            if (!moved && yawDiff > 2f) moved = true;
            if (visible && inWorld && (needsRedraw || moved)) {
                drawnX = selfX;
                drawnZ = selfZ;
                drawnYaw = selfYaw;
                needsRedraw = false;
                if (canvas != null) canvas.invalidate();
            }
            long syncIntervalMs = fullscreen ? 5000L : 15000L;
            if (visible && inWorld && now - lastServerSyncMs >= syncIntervalMs) {
                lastServerSyncMs = now;
                store.syncServerWorldAsync(activity, currentLayerKey(), selfDimCode, invalidateUi);
            }
            if (visible && fullscreen && !mode3d && fsZoom >= 1.25f) {
                store.syncDetailQuadrantAsync(activity, currentLayerKey(), selfDimCode, camX, camZ, invalidateUi);
            }
            if (now - lastNetPushMs >= 2500L) {
                lastNetPushMs = now;
                syncMapAsync(now - lastBadgePushMs >= 10_000L);
            }
            // Idle cadence: 500 ms while the map is open (cheap; redraws only on
            // change), 1 s for waypoint-only compass, 4 s for the background
            // explored-chunk recorder when the map is hidden.
            ui.postDelayed(this, visible ? 500L : (hasTarget ? 1000L : 4000L));
        }
    };

    public FreedomMapOverlay(Activity activity, Host host, ExecutorService exec) {
        this.activity = activity;
        this.wm = activity.getWindowManager();
        this.host = host;
        this.exec = exec;
        this.store = new FreedomWorldMapStore(activity);
        SharedPreferences sp = activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        this.showChunkBorders = sp.getBoolean(KEY_CHUNK_BORDERS, true);
        this.mmRotate = sp.getBoolean(KEY_MM_ROTATE, false);
        this.mmRound = sp.getBoolean(KEY_MM_ROUND, false);
        this.mode3d = sp.getBoolean(KEY_MODE_3D, false);
        this.showMyLocation = sp.getBoolean(KEY_SHOW_MY_LOCATION, true);
        this.visible = sp.getBoolean(KEY_VISIBLE, true);
        this.mmSizeIdx = Math.max(0, Math.min(2, sp.getInt(KEY_MM_SIZE, 1)));
        this.waypoints = store.loadWaypoints();
        pushTargetWaypointToRust();
        setupGestures();
    }

    public void setUsername(String u) {
        if (u != null && !u.trim().isEmpty()) selfName = u.trim();
    }

    public void setServerKey(String key) {
        store.setServerKey(key);
        waypoints = store.loadWaypoints();
        pushTargetWaypointToRust();
    }

    public boolean isVisible() { return visible; }

    public boolean isFullscreen() { return fullscreen; }

    public void openFullscreen() {
        if (!visible) show();
        if (!fullscreen) toggleFullscreen();
    }

    /**
     * Hides the minimap HUD view while the Freedom SMP overlay is open so it never
     * covers the Gfx / Controls tabs, without modifying the user's minimap preference.
     */
    public void setOverlaySuppressed(boolean suppressed) {
        if (this.overlaySuppressed == suppressed) return;
        this.overlaySuppressed = suppressed;
        if (suppressed) {
            if (root != null) root.setVisibility(View.GONE);
            if (compassPill != null) compassPill.setVisibility(View.GONE);
        } else if (!masterHidden && visible && inWorld) {
            ensureAttached();
            if (root != null) root.setVisibility(View.VISIBLE);
            if (activeTargetWaypoint() != null && !fullscreen) {
                ensureCompassAttached();
                if (compassPill != null) compassPill.setVisibility(View.VISIBLE);
            }
            needsRedraw = true;
            if (canvas != null) canvas.invalidate();
        }
    }

    /** Releases non-visible map bitmaps when Android signals memory pressure. */
    public void trimMemory(boolean aggressive) {
        if (aggressive) {
            Bitmap old3d = terrain3dBmp;
            terrain3dBmp = null;
            if (old3d != null && !old3d.isRecycled()) old3d.recycle();
        }
        store.trimMemory(aggressive);
        if (visible && !overlaySuppressed && !masterHidden) {
            needsRedraw = true;
            if (canvas != null) ui.post(invalidateUi);
        }
    }

    public void setMasterHidden(boolean hidden) {
        if (this.masterHidden == hidden) return;
        this.masterHidden = hidden;
        if (hidden) {
            if (root != null) root.setVisibility(View.GONE);
            if (compassPill != null) compassPill.setVisibility(View.GONE);
            ui.removeCallbacks(tickTask);
        } else {
            readLocalPos();
            if (visible && inWorld) {
                ensureAttached();
                if (root != null) root.setVisibility(View.VISIBLE);
            }
            if (activeTargetWaypoint() != null && inWorld && !fullscreen) {
                if (compassPill != null) compassPill.setVisibility(View.VISIBLE);
                ensureCompassAttached();
            }
            if (visible || activeTargetWaypoint() != null) {
                ui.removeCallbacks(tickTask);
                ui.post(tickTask);
            } else {
                ui.removeCallbacks(tickTask);
                ui.postDelayed(tickTask, 4000L);
            }
        }
    }

    public void toggle() {
        if (visible) hide();
        else show();
    }

    public void show() {
        if (activity.isFinishing() || activity.isDestroyed()) return;
        boolean wasVisible = visible;
        visible = true;
        activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                .putBoolean(KEY_VISIBLE, true).apply();
        // Force fresh real-terrain pull and immediate server .pump/.mca sync when in world.
        seenTerrainRev = -1;
        seenPlayerChunkX = Integer.MIN_VALUE;
        seenPlayerChunkZ = Integer.MIN_VALUE;
        hasRealTerrain = false;
        needsRedraw = true;
        if (!wasVisible) {
            try { host.onSetMinimapActive(true); } catch (Throwable ignored) {}
        }
        if (!masterHidden) {
            readLocalPos();
            if (inWorld) {
                lastServerSyncMs = System.currentTimeMillis();
                store.syncServerWorldAsync(activity, currentLayerKey(), selfDimCode, invalidateUi);
                ensureAttached();
                if (root != null) root.setVisibility(overlaySuppressed ? View.GONE : View.VISIBLE);
                if (activeTargetWaypoint() != null && !fullscreen && !overlaySuppressed) {
                    ensureCompassAttached();
                    if (compassPill != null) compassPill.setVisibility(View.VISIBLE);
                }
            }
            ui.removeCallbacks(tickTask);
            ui.post(tickTask);
        }
    }

    public void hide() {
        visible = false;
        fullscreen = false;
        activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                .putBoolean(KEY_VISIBLE, false).apply();
        try { host.onSetMinimapActive(false); } catch (Throwable ignored) {}
        store.flushDirtyAsync();
        if (root != null && attached) root.setVisibility(View.GONE);
        detachMap();
        if (activeTargetWaypoint() == null) {
            detachCompass();
        }
        // Keep the low-rate background explored-chunk recorder ticking so new
        // chunks are still saved to the world map while the HUD is closed.
        ui.removeCallbacks(tickTask);
        ui.postDelayed(tickTask, 4000L);
    }

    public void onPause() {
        store.flushDirtyAsync();
        // Hide instead of synchronous removeViewImmediate to avoid Android 11 bg ANR stalls.
        if (root != null) root.setVisibility(View.GONE);
        if (compassPill != null) compassPill.setVisibility(View.GONE);
        ui.removeCallbacks(tickTask);
    }

    public void onResume() {
        if (masterHidden) return;
        if (visible) {
            readLocalPos();
            try { host.onSetMinimapActive(true); } catch (Throwable ignored) {}
            if (inWorld) {
                ensureAttached();
                if (root != null) root.setVisibility(overlaySuppressed ? View.GONE : View.VISIBLE);
                if (activeTargetWaypoint() != null && !fullscreen && !overlaySuppressed) ensureCompassAttached();
            }
            ui.removeCallbacks(tickTask);
            ui.post(tickTask);
        } else if (activeTargetWaypoint() != null) {
            ensureCompassAttached();
            ui.removeCallbacks(tickTask);
            ui.post(tickTask);
        } else {
            ui.removeCallbacks(tickTask);
            ui.postDelayed(tickTask, 4000L);
        }
    }

    public void onDestroy() {
        visible = false;
        try { host.onSetMinimapActive(false); } catch (Throwable ignored) {}
        ui.removeCallbacks(tickTask);
        detachMap();
        detachCompass();
        try { terrainExec.shutdownNow(); } catch (Throwable ignored) {}
        Bitmap old3d = terrain3dBmp;
        terrain3dBmp = null;
        if (old3d != null && !old3d.isRecycled()) old3d.recycle();
        store.destroy();
    }

    private void readLocalPos() {
        try {
            if (dev.horizon.android.HorizonActivity.readMapSnapshot(snapshotBuf)) {
                selfX = snapshotBuf[0] / 1000.0;
                selfY = snapshotBuf[1] / 1000.0;
                selfZ = snapshotBuf[2] / 1000.0;
                selfYaw = ((int) (snapshotBuf[3] & 0xffffffffL)) / 10.0f;
                selfDimCode = (int) (snapshotBuf[3] >> 32);
                selfDim = selfDimCode == 1 ? "Nether" : (selfDimCode == 2 ? "End" : "Overworld");
                inWorld = true;
                return;
            }
            String raw = host.getPlayerPosJson();
            if (raw == null || raw.length() < 5) {
                inWorld = false;
                return;
            }
            JSONObject o = new JSONObject(raw);
            if (o.has("x")) {
                selfX = o.optDouble("x", selfX);
                selfY = o.optDouble("y", selfY);
                selfZ = o.optDouble("z", selfZ);
                selfYaw = (float) o.optDouble("yaw", selfYaw);
                selfDim = o.optString("dimension", selfDim);
                String low = selfDim.toLowerCase(Locale.ROOT);
                selfDimCode = low.contains("nether") ? 1 : (low.contains("end") ? 2 : 0);
                inWorld = true;
            } else {
                inWorld = false;
            }
        } catch (Throwable ignored) {
            inWorld = false;
        }
    }

    private void pullRealTerrainAsync(final int reqRev, final int reqPcx, final int reqPcz) {
        terrainPullInFlight = true;
        terrainExec.execute(new Runnable() {
            @Override public void run() {
                try {
                    int tag = host.copyMinimapSnapshot(rawArgb, rawHeight, metaBuf);
                    int originX;
                    int originZ;
                    int dimCode;
                    if (tag != 0) {
                        originX = (int) metaBuf[0];
                        originZ = (int) metaBuf[1];
                        dimCode = (int) metaBuf[2];
                    } else {
                        tag = host.copyMinimapPixels(rawArgb, rawHeight);
                        if (tag == 0) {
                            // No real terrain ready yet — keep seenTerrainRev unset so next tick retries.
                            seenTerrainRev = -1;
                            seenPlayerChunkX = Integer.MIN_VALUE;
                            seenPlayerChunkZ = Integer.MIN_VALUE;
                            return;
                        }
                        originX = (int) Math.floor(selfX + 0.5 - TEX_SIZE / 2.0);
                        originZ = (int) Math.floor(selfZ + 0.5 - TEX_SIZE / 2.0);
                        dimCode = selfDimCode;
                    }
                    seenTerrainRev = reqRev;
                    seenPlayerChunkX = reqPcx;
                    seenPlayerChunkZ = reqPcz;
                    int seq = tag & 0x3fffffff;
                    boolean cave = (tag & 0x40000000) != 0;
                    if (seq == lastTerrainSeq && hasRealTerrain) return;
                    lastTerrainSeq = seq;
                    autoCaveDetected = cave;
                    boolean stamped = store.stampSnapshot(originX, originZ, rawArgb, rawHeight, dimCode, cave);
                    hasRealTerrain = true;
                    // Dirty-only: redraw and rebuild 3D relief only when a tile
                    // actually changed (or the auto cave layer switched).
                    if (stamped) {
                        ui.post(invalidateUi);
                    }
                    if (!manualLayerOverride && viewCave != autoCaveDetected) {
                        ui.post(new Runnable() {
                            @Override public void run() {
                                if (!manualLayerOverride) viewCave = autoCaveDetected;
                                updateToolbarLabels();
                                if (visible && canvas != null) canvas.invalidate();
                            }
                        });
                    }
                } catch (Throwable t) {
                    Log.w("FreedomMap", "pullRealTerrain failed: " + t.getMessage());
                } finally {
                    terrainPullInFlight = false;
                }
            }
        });
    }

    public void triggerBadgeSyncAsync() {
        exec.execute(new Runnable() {
            @Override public void run() {
                syncBadgesOnly();
            }
        });
    }

    private void syncBadgesOnly() {
        String profRaw = FreedomSecurityManager.apiGet(activity, "/api/features/profiles", 4500);
        if (profRaw != null && !profRaw.isEmpty() && activity instanceof dev.horizon.android.HorizonActivity) {
            try {
                ((dev.horizon.android.HorizonActivity) activity).syncPlayerBadgesFromJava(profRaw);
            } catch (Throwable ignored) {}
        }
    }

    private void pushPrivacyAsync(final boolean show) {
        final String u = selfName;
        final String tm = selfTeam;
        if (u.isEmpty()) return;
        exec.execute(new Runnable() {
            @Override public void run() {
                try {
                    JSONObject body = new JSONObject();
                    body.put("username", u);
                    body.put("show_location", show);
                    body.put("team", tm);
                    body.put("device_hash", FreedomSecurityManager.computeDeviceHash(activity));
                    String tok = FreedomSecurityManager.getSessionToken(activity);
                    if (!tok.isEmpty()) body.put("session_token", tok);
                    FreedomSecurityManager.apiPost(activity, "/api/features/map/privacy", body, 4000);
                } catch (Throwable ignored) {}
            }
        });
    }

    private void syncMapAsync(final boolean includeBadges) {
        final String u = selfName;
        final String tm = selfTeam;
        final double x = selfX, y = selfY, z = selfZ;
        final float yaw = selfYaw;
        final String dim = selfDim;
        exec.execute(new Runnable() {
            @Override public void run() {
                if (!u.isEmpty()) {
                    try {
                        JSONObject p = new JSONObject();
                        p.put("username", u);
                        p.put("device_hash", FreedomSecurityManager.computeDeviceHash(activity));
                        String tok = FreedomSecurityManager.getSessionToken(activity);
                        if (!tok.isEmpty()) p.put("session_token", tok);
                        p.put("x", x); p.put("y", y); p.put("z", z);
                        p.put("yaw", yaw); p.put("dimension", dim);
                        FreedomSecurityManager.apiPost(activity, "/api/features/map/pos", p, 4000);
                    } catch (Throwable ignored) {}
                }
                String q = "/api/features/map/players?viewer=" + android.net.Uri.encode(u)
                        + (tm.isEmpty() ? "" : "&team=" + android.net.Uri.encode(tm));
                String mRaw = FreedomSecurityManager.apiGet(activity, q, 4000);
                if (mRaw == null || mRaw.isEmpty()) {
                    mRaw = FreedomSecurityManager.apiGet(activity, "/api/features/map/state?viewer=" + android.net.Uri.encode(u), 4000);
                }
                if (mRaw != null && !mRaw.isEmpty()) {
                    try {
                        JSONObject obj = new JSONObject(mRaw);
                        if (obj.has("team")) {
                            String srvTeam = obj.optString("team", "");
                            if (!srvTeam.isEmpty()) selfTeam = srvTeam;
                        }
                        JSONArray arr = obj.optJSONArray("players");
                        if (arr != null) {
                            List<MapPlayer> next = new ArrayList<>();
                            for (int i = 0; i < arr.length(); i++) {
                                JSONObject mp = arr.optJSONObject(i);
                                if (mp == null) continue;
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
                if (includeBadges) {
                    lastBadgePushMs = System.currentTimeMillis();
                    syncBadgesOnly();
                    FreedomSkinsTab.syncRemoteSkinsAsync(activity, u);
                }
            }
        });
    }

    private String currentLayerKey() {
        boolean cave = manualLayerOverride ? viewCave : autoCaveDetected;
        return FreedomWorldMapStore.layerKeyFor(selfDimCode, cave);
    }

    private FreedomWorldMapStore.Waypoint activeTargetWaypoint() {
        for (FreedomWorldMapStore.Waypoint w : waypoints) {
            if (w.isTarget && w.visible && w.dimCode == selfDimCode) return w;
        }
        return null;
    }

    /**
     * Renders a true height-extruded tilted isometric 3D terrain bitmap off the UI thread
     * using real Minecraft block colors + elevation heightmap from `FreedomWorldMapStore`.
     */
    private void rasterizeIsometric3DAsync(final boolean force) {
        if (!mode3d || isoRenderInFlight) return;
        final double cx = fullscreen ? camX : selfX;
        final double cz = fullscreen ? camZ : selfZ;
        final String lk = currentLayerKey();
        final int step = fullscreen ? (fsZoom < 0.75f ? 3 : fsZoom < 1.3f ? 2 : 1) : 1;
        if (!force && lk.equals(isoLayerKey) && step == isoStep
                && !Double.isNaN(isoCamX) && Math.hypot(cx - isoCamX, cz - isoCamZ) < 1.5) {
            return;
        }
        isoRenderInFlight = true;
        terrainExec.execute(new Runnable() {
            @Override public void run() {
                try {
                    int icx = (int) Math.floor(cx);
                    int icz = (int) Math.floor(cz);
                    if (!store.sampleArea(lk, icx, icz, ISO_GRID, step, isoSampleArgb, isoSampleHeight)) {
                        return;
                    }
                    long hSum = 0L;
                    int hCnt = 0;
                    short minH = Short.MAX_VALUE;
                    for (int i = 0; i < isoSampleHeight.length; i++) {
                        short hv = isoSampleHeight[i];
                        if (hv != FreedomWorldMapStore.HEIGHT_EMPTY) {
                            hSum += hv;
                            hCnt++;
                            if (hv < minH) minH = hv;
                        }
                    }
                    if (hCnt == 0) return;
                    float baseH = (float) (hSum / (double) hCnt);
                    float relief = 0.85f / Math.max(1f, step * 0.65f);
                    float half = ISO_GRID * 0.5f;
                    float tileW = (ISO_BMP_W * 0.48f) / ISO_GRID;
                    float tileH = tileW * 0.52f;
                    float ox = ISO_BMP_W * 0.5f;
                    float oy = ISO_BMP_H * 0.54f;

                    Bitmap bmp = Bitmap.createBitmap(ISO_BMP_W, ISO_BMP_H, Bitmap.Config.ARGB_8888);
                    Canvas c = new Canvas(bmp);
                    c.drawColor(0xFF060A13);
                    Paint p = new Paint();
                    p.setStyle(Paint.Style.FILL);
                    Path topFace = new Path();
                    // Painter's algorithm back-to-front along isometric diagonal (gx + gz)
                    for (int gz = 0; gz < ISO_GRID; gz++) {
                        for (int gx = 0; gx < ISO_GRID; gx++) {
                            int idx = gz * ISO_GRID + gx;
                            short hv = isoSampleHeight[idx];
                            if (hv == FreedomWorldMapStore.HEIGHT_EMPTY) continue;
                            int col = isoSampleArgb[idx];
                            if (((col >>> 24) & 0xFF) < 80) continue;
                            float dx = gx - half;
                            float dz = gz - half;
                            float sx = ox + (dx - dz) * tileW;
                            float sy = oy + (dx + dz) * tileH - (hv - baseH) * relief;
                            if (sx < -6 || sx > ISO_BMP_W + 6 || sy < -20 || sy > ISO_BMP_H + 20) continue;

                            // Compute neighbor slope shading for crisp 3D relief
                            int hN = gz > 0 && isoSampleHeight[idx - ISO_GRID] != FreedomWorldMapStore.HEIGHT_EMPTY
                                    ? isoSampleHeight[idx - ISO_GRID] : hv;
                            int hW = gx > 0 && isoSampleHeight[idx - 1] != FreedomWorldMapStore.HEIGHT_EMPTY
                                    ? isoSampleHeight[idx - 1] : hv;
                            int hS = gz + 1 < ISO_GRID && isoSampleHeight[idx + ISO_GRID] != FreedomWorldMapStore.HEIGHT_EMPTY
                                    ? isoSampleHeight[idx + ISO_GRID] : minH;
                            int hE = gx + 1 < ISO_GRID && isoSampleHeight[idx + 1] != FreedomWorldMapStore.HEIGHT_EMPTY
                                    ? isoSampleHeight[idx + 1] : minH;
                            float slope = (hv - hN) * 0.6f + (hv - hW) * 0.4f;
                            float shade = Math.max(0.62f, Math.min(1.24f, 1.0f + slope * 0.045f));
                            int topCol = shadeArgb(col, shade);

                            // Extrude vertical cliff wall on S/E edges when higher than neighbor
                            int drop = Math.max(hv - hS, hv - hE);
                            if (drop > 0) {
                                float wallH = Math.min(18f, Math.max(2f, drop * relief));
                                p.setColor(shadeArgb(col, 0.50f));
                                c.drawRect(sx - tileW, sy + tileH * 0.4f, sx + tileW, sy + tileH * 0.4f + wallH, p);
                            }
                            topFace.reset();
                            topFace.moveTo(sx, sy - tileH);
                            topFace.lineTo(sx + tileW + 0.6f, sy);
                            topFace.lineTo(sx, sy + tileH + 0.6f);
                            topFace.lineTo(sx - tileW - 0.6f, sy);
                            topFace.close();
                            p.setColor(topCol);
                            c.drawPath(topFace, p);
                        }
                    }

                    final Bitmap prev = terrain3dBmp;
                    terrain3dBmp = bmp;
                    isoCamX = cx;
                    isoCamZ = cz;
                    isoLayerKey = lk;
                    isoStep = step;
                    isoBaseH = baseH;
                    if (prev != null && !prev.isRecycled() && prev != bmp) {
                        ui.post(new Runnable() {
                            @Override public void run() {
                                if (!prev.isRecycled()) prev.recycle();
                            }
                        });
                    }
                    ui.post(invalidateUi);
                } catch (Throwable t) {
                    Log.w("FreedomMap", "3D isometric rasterize failed: " + t.getMessage());
                } finally {
                    isoRenderInFlight = false;
                }
            }
        });
    }

    private static int shadeArgb(int argb, float factor) {
        int a = (argb >>> 24) & 0xFF;
        int r = Math.max(0, Math.min(255, Math.round(((argb >>> 16) & 0xFF) * factor)));
        int g = Math.max(0, Math.min(255, Math.round(((argb >>> 8) & 0xFF) * factor)));
        int b = Math.max(0, Math.min(255, Math.round((argb & 0xFF) * factor)));
        return (a << 24) | (r << 16) | (g << 8) | b;
    }

    private void pushTargetWaypointToRust() {
        FreedomWorldMapStore.Waypoint t = activeTargetWaypoint();
        if (t != null) host.onSetWaypoint(t.name, t.x, t.z, false);
        else host.onSetWaypoint("", 0, 0, true);
    }

    private void saveWaypoints() {
        store.saveWaypoints(waypoints);
        pushTargetWaypointToRust();
        FreedomWorldMapStore.Waypoint t = activeTargetWaypoint();
        if (t != null && !masterHidden && !fullscreen) ensureCompassAttached();
        else if (t == null) detachCompass();
        updateCompassPill();
        updateToolbarLabels();
        if (canvas != null) canvas.invalidate();
    }

    private void setupGestures() {
        scaleDetector = new ScaleGestureDetector(activity, new ScaleGestureDetector.SimpleOnScaleGestureListener() {
            @Override public boolean onScale(ScaleGestureDetector det) {
                if (!fullscreen) return false;
                float sf = det.getScaleFactor();
                if (Math.abs(sf - 1f) < 0.005f) return true;
                float prev = fsZoom;
                fsZoom = Math.max(0.08f, Math.min(8.0f, fsZoom * sf));
                if (canvas != null && prev != fsZoom) {
                    float cx = canvas.getWidth() / 2f;
                    float cy = canvas.getHeight() / 2f;
                    float fx = det.getFocusX() - cx;
                    float fy = det.getFocusY() - cy;
                    camX += fx * (1f / prev - 1f / fsZoom);
                    camZ += fy * (1f / prev - 1f / fsZoom);
                    canvas.invalidate();
                }
                return true;
            }
        });
        gestureDetector = new GestureDetector(activity, new GestureDetector.SimpleOnGestureListener() {
            @Override public boolean onDown(MotionEvent e) { return true; }

            @Override public boolean onScroll(MotionEvent e1, MotionEvent e2, float distX, float distY) {
                if (!fullscreen || scaleDetector.isInProgress()) return false;
                camX += distX / fsZoom;
                camZ += distY / fsZoom;
                if (canvas != null) canvas.invalidate();
                return true;
            }

            @Override public void onLongPress(MotionEvent e) {
                if (!fullscreen || canvas == null) return;
                double wx, wz;
                if (mode3d && terrain3dBmp != null) {
                    float w = canvas.getWidth(), h = canvas.getHeight();
                    float viewScale = Math.max(w / (float) ISO_BMP_W, h / (float) ISO_BMP_H);
                    float safeStep = Math.max(1f, isoStep);
                    float tileW = (ISO_BMP_W * 0.48f) / ISO_GRID;
                    float tileH = tileW * 0.52f;
                    float bx = (e.getX() - w / 2f) / viewScale;
                    float by = (e.getY() - h / 2f) / viewScale - ISO_BMP_H * 0.04f;
                    float dx = (bx / tileW + by / tileH) * 0.5f;
                    float dz = (by / tileH - bx / tileW) * 0.5f;
                    wx = (Double.isNaN(isoCamX) ? camX : isoCamX) + dx * safeStep;
                    wz = (Double.isNaN(isoCamZ) ? camZ : isoCamZ) + dz * safeStep;
                } else {
                    wx = camX + (e.getX() - canvas.getWidth() / 2f) / fsZoom;
                    wz = camZ + (e.getY() - canvas.getHeight() / 2f) / fsZoom;
                }
                promptWaypointEditor(null, wx, selfY, wz);
            }

            @Override public boolean onSingleTapConfirmed(MotionEvent e) {
                if (!fullscreen || canvas == null) return false;
                float hitR = dp(24);
                float cx = canvas.getWidth() / 2f;
                float cy = canvas.getHeight() / 2f;
                for (FreedomWorldMapStore.Waypoint w : waypoints) {
                    if (!w.visible || w.dimCode != selfDimCode) continue;
                    float sx = cx + (float) ((w.x - camX) * fsZoom);
                    float sy = cy + (float) ((w.z - camZ) * fsZoom);
                    if (Math.hypot(e.getX() - sx, e.getY() - sy) <= hitR) {
                        promptWaypointActions(w);
                        return true;
                    }
                }
                return false;
            }
        });
    }

    private void ensureAttached() {
        IBinder token = activity.getWindow() != null ? activity.getWindow().getDecorView().getWindowToken() : null;
        if (token == null || wm == null) return;
        if (root == null) buildMapView();
        applyLayoutParams(token);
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

    private void applyLayoutParams(IBinder token) {
        DisplayMetrics dm = activity.getResources().getDisplayMetrics();
        if (params == null) {
            params = new WindowManager.LayoutParams(
                    dp(MM_SIZES_DP[mmSizeIdx]), dp(MM_SIZES_DP[mmSizeIdx] + 18),
                    WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                    PixelFormat.TRANSLUCENT);
        }
        if (token != null) params.token = token;
        if (fullscreen) {
            params.gravity = Gravity.TOP | Gravity.START;
            params.width = ViewGroup.LayoutParams.MATCH_PARENT;
            params.height = ViewGroup.LayoutParams.MATCH_PARENT;
            params.x = 0;
            params.y = 0;
            params.flags |= WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                    | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS;
            if (android.os.Build.VERSION.SDK_INT >= 28) {
                params.layoutInDisplayCutoutMode =
                        WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            }
            if (fsToolbar != null) fsToolbar.setVisibility(View.VISIBLE);
            if (fsControls != null) fsControls.setVisibility(View.VISIBLE);
            if (mmFooter != null) mmFooter.setVisibility(View.GONE);
            root.setBackgroundColor(COL_BG);
        } else {
            int sz = dp(MM_SIZES_DP[mmSizeIdx]);
            params.gravity = Gravity.TOP | Gravity.END;
            params.width = sz;
            params.height = sz + dp(18);
            params.flags &= ~(WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                    | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS);
            if (cornerX < 0) cornerX = dp(52);
            if (cornerY < 0) cornerY = dp(10);
            cornerX = Math.max(0, Math.min(dm.widthPixels - sz, cornerX));
            cornerY = Math.max(0, Math.min(dm.heightPixels - (sz + dp(18)), cornerY));
            params.x = cornerX;
            params.y = cornerY;
            if (fsToolbar != null) fsToolbar.setVisibility(View.GONE);
            if (fsControls != null) fsControls.setVisibility(View.GONE);
            if (mmFooter != null) mmFooter.setVisibility(View.VISIBLE);
            root.setBackgroundColor(0x00000000);
        }
        applyCornerBorderStyle();
    }

    private void applyCornerBorderStyle() {
        if (canvas == null) return;
        if (fullscreen) {
            canvas.setBackground(null);
        } else {
            GradientDrawable bg = new GradientDrawable();
            bg.setColor(0xFF0A1220);
            bg.setCornerRadius(mmRound ? dp(MM_SIZES_DP[mmSizeIdx]) : dp(10));
            bg.setStroke(dp(1), 0xCC60A5FA);
            canvas.setBackground(bg);
        }
    }

    private void detachMap() {
        if (attached && root != null && wm != null) {
            try { wm.removeViewImmediate(root); } catch (Throwable ignored) {}
        }
        attached = false;
    }

    private void ensureCompassAttached() {
        if (!inWorld) {
            if (compassPill != null) compassPill.setVisibility(View.GONE);
            return;
        }
        IBinder token = activity.getWindow() != null ? activity.getWindow().getDecorView().getWindowToken() : null;
        if (token == null || wm == null) return;
        if (compassPill == null) {
            compassPill = new TextView(activity);
            compassPill.setTextColor(FreedomGlassKit.GOLD_BRIGHT);
            compassPill.setTextSize(10f);
            compassPill.setTypeface(Typeface.DEFAULT_BOLD);
            compassPill.setPadding(dp(11), dp(4), dp(11), dp(4));
            compassPill.setBackground(FreedomGlassKit.pillBg(activity, 0xD80B1220, FreedomGlassKit.RIM_SHEET));
            compassPill.setOnClickListener(new View.OnClickListener() {
                @Override public void onClick(View v) { showWaypointsDialog(); }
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
            // Sit cleanly below the top Pause / Chat / Perspective / Settings icons.
            compassParams.y = dp(48);
        }
        compassParams.token = token;
        if (!compassAttached) {
            try {
                wm.addView(compassPill, compassParams);
                compassAttached = true;
            } catch (Throwable ignored) {}
        } else {
            compassPill.setVisibility(View.VISIBLE);
        }
    }

    private void detachCompass() {
        if (compassAttached && compassPill != null && wm != null) {
            try { wm.removeViewImmediate(compassPill); } catch (Throwable ignored) {}
        }
        compassAttached = false;
    }

    private void updateCompassPill() {
        FreedomWorldMapStore.Waypoint wp = activeTargetWaypoint();
        if (wp == null || compassPill == null) return;
        double dx = wp.x - selfX;
        double dz = wp.z - selfZ;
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
        compassPill.setText(arrow + " " + wp.name + " • " + dist + "m");
    }

    public void toggleFullscreen() {
        if (!fullscreen && !visible) {
            show();
        }
        fullscreen = !fullscreen;
        if (fullscreen) {
            camX = selfX;
            camZ = selfZ;
            detachCompass();
            readLocalPos();
            if (!attached && !masterHidden) ensureAttached();
        } else if (activeTargetWaypoint() != null && !masterHidden && inWorld) {
            ensureCompassAttached();
        }
        if (root != null && wm != null && attached) {
            applyLayoutParams(params != null ? params.token : null);
            try { wm.updateViewLayout(root, params); } catch (Throwable ignored) {}
        }
        updateToolbarLabels();
        needsRedraw = true;
        if (canvas != null) canvas.invalidate();
    }

    private void buildMapView() {
        root = new FrameLayout(activity);
        canvas = new MapCanvasView(activity);
        LinearLayout mmCol = new LinearLayout(activity);
        mmCol.setOrientation(LinearLayout.VERTICAL);
        mmCol.addView(canvas, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));

        mmFooter = new TextView(activity);
        mmFooter.setTextColor(0xFFF8FAFC);
        mmFooter.setTextSize(8.5f);
        mmFooter.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        mmFooter.setGravity(Gravity.CENTER);
        mmFooter.setSingleLine(true);
        GradientDrawable fBg = new GradientDrawable();
        fBg.setColor(0xCC05080F);
        fBg.setCornerRadius(dp(6));
        mmFooter.setBackground(fBg);
        mmFooter.setPadding(dp(4), dp(1), dp(4), dp(1));
        LinearLayout.LayoutParams fLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(16));
        fLp.topMargin = dp(2);
        mmCol.addView(mmFooter, fLp);
        root.addView(mmCol, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        // Fullscreen top toolbar
        fsToolbar = new LinearLayout(activity);
        fsToolbar.setOrientation(LinearLayout.HORIZONTAL);
        fsToolbar.setGravity(Gravity.CENTER_VERTICAL);
        fsToolbar.setPadding(dp(8), dp(6), dp(8), dp(6));
        GradientDrawable tbBg = new GradientDrawable();
        tbBg.setColor(0xE00B1120);
        tbBg.setCornerRadius(dp(12));
        tbBg.setStroke(dp(1), 0x6660A5FA);
        fsToolbar.setBackground(tbBg);

        locBtn = makeTbBtn(showMyLocation ? "My Location: ON" : "My Location: HIDDEN",
                showMyLocation ? COL_EMERALD : COL_ROSE, new View.OnClickListener() {
            @Override public void onClick(View v) {
                showMyLocation = !showMyLocation;
                activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                        .putBoolean(KEY_SHOW_MY_LOCATION, showMyLocation).apply();
                pushPrivacyAsync(showMyLocation);
                Toast.makeText(activity,
                        showMyLocation ? "Location visible to everyone" : "Location hidden (teammates only)",
                        Toast.LENGTH_SHORT).show();
                updateToolbarLabels();
                needsRedraw = true;
                if (canvas != null) canvas.invalidate();
            }
        });
        layerBtn = makeTbBtn("Surface", COL_GOLD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (selfDimCode == 1) {
                    Toast.makeText(activity, "Nether uses ceiling-safe cave view automatically.", Toast.LENGTH_SHORT).show();
                    return;
                }
                manualLayerOverride = true;
                viewCave = !viewCave;
                updateToolbarLabels();
                if (canvas != null) canvas.invalidate();
            }
        });
        modeBtn = makeTbBtn(mode3d ? "3D" : "2D", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                mode3d = !mode3d;
                activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                        .putBoolean(KEY_MODE_3D, mode3d).apply();
                updateToolbarLabels();
                if (canvas != null) canvas.invalidate();
            }
        });
        gridBtn = makeTbBtn("GRID", COL_EMERALD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                showChunkBorders = !showChunkBorders;
                activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                        .putBoolean(KEY_CHUNK_BORDERS, showChunkBorders).apply();
                updateToolbarLabels();
                if (canvas != null) canvas.invalidate();
            }
        });
        wpBtn = makeTbBtn("WP", COL_GOLD, new View.OnClickListener() {
            @Override public void onClick(View v) { showWaypointsDialog(); }
        });
        rotBtn = makeTbBtn("N↑", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                mmRotate = !mmRotate;
                activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                        .putBoolean(KEY_MM_ROTATE, mmRotate).apply();
                updateToolbarLabels();
                if (canvas != null) canvas.invalidate();
            }
        });
        shapeBtn = makeTbBtn("□", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                mmRound = !mmRound;
                activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                        .putBoolean(KEY_MM_ROUND, mmRound).apply();
                updateToolbarLabels();
            }
        });
        sizeBtn = makeTbBtn("M", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                mmSizeIdx = (mmSizeIdx + 1) % 3;
                activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                        .putInt(KEY_MM_SIZE, mmSizeIdx).apply();
                updateToolbarLabels();
            }
        });
        playersBtn = makeTbBtn("0 online", COL_EMERALD, new View.OnClickListener() {
            @Override public void onClick(View v) { showPlayersDialog(); }
        });
        TextView closeBtn = makeTbBtn("✕", COL_ROSE, new View.OnClickListener() {
            @Override public void onClick(View v) { toggleFullscreen(); }
        });

        TextView fitBtn = makeTbBtn("FIT", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) { fitGeneratedWorld(); }
        });
        for (TextView tv : new TextView[]{locBtn, modeBtn, layerBtn, gridBtn, fitBtn, wpBtn, playersBtn}) {
            fsToolbar.addView(tv);
        }
        fsToolbar.addView(new View(activity), new LinearLayout.LayoutParams(0, 1, 1f));
        fsToolbar.addView(closeBtn);
        FrameLayout.LayoutParams tbLp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT);
        tbLp.gravity = Gravity.TOP;
        tbLp.setMargins(dp(10), dp(8), dp(10), 0);
        root.addView(fsToolbar, tbLp);

        // Fullscreen bottom-right zoom/center/+WP buttons
        fsControls = new FrameLayout(activity);
        LinearLayout zCol = new LinearLayout(activity);
        zCol.setOrientation(LinearLayout.VERTICAL);
        zCol.addView(makeRoundBtn("+", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                fsZoom = Math.min(8.0f, fsZoom * 1.4f);
                if (canvas != null) canvas.invalidate();
            }
        }));
        zCol.addView(makeRoundBtn("−", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                fsZoom = Math.max(0.08f, fsZoom / 1.4f);
                if (canvas != null) canvas.invalidate();
            }
        }));
        zCol.addView(makeRoundBtn("◎", COL_EMERALD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                camX = selfX; camZ = selfZ;
                if (canvas != null) canvas.invalidate();
            }
        }));
        zCol.addView(makeRoundBtn("★", COL_GOLD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                promptWaypointEditor(null, Math.round(camX), selfY, Math.round(camZ));
            }
        }));
        FrameLayout.LayoutParams zcLp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT);
        zcLp.gravity = Gravity.BOTTOM | Gravity.END;
        zcLp.setMargins(0, 0, dp(12), dp(26));
        fsControls.addView(zCol, zcLp);
        root.addView(fsControls, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        updateToolbarLabels();
    }

    private void fitGeneratedWorld() {
        int[] bounds = store.getGeneratedBounds(currentLayerKey());
        if (bounds == null || canvas == null || canvas.getWidth() <= 0 || canvas.getHeight() <= 0) {
            camX = selfX;
            camZ = selfZ;
            fsZoom = 0.5f;
            if (canvas != null) canvas.invalidate();
            return;
        }
        int minX = bounds[0] * FreedomWorldMapStore.REGION_SIZE;
        int minZ = bounds[1] * FreedomWorldMapStore.REGION_SIZE;
        int maxX = (bounds[2] + 1) * FreedomWorldMapStore.REGION_SIZE;
        int maxZ = (bounds[3] + 1) * FreedomWorldMapStore.REGION_SIZE;
        camX = (minX + maxX) * 0.5;
        camZ = (minZ + maxZ) * 0.5;
        float spanX = Math.max(FreedomWorldMapStore.REGION_SIZE, maxX - minX);
        float spanZ = Math.max(FreedomWorldMapStore.REGION_SIZE, maxZ - minZ);
        float zx = (canvas.getWidth() * 0.88f) / spanX;
        float zz = (canvas.getHeight() * 0.82f) / spanZ;
        fsZoom = Math.max(0.08f, Math.min(2.0f, Math.min(zx, zz)));
        needsRedraw = true;
        canvas.invalidate();
    }

    private void updateToolbarLabels() {
        boolean cave = manualLayerOverride ? viewCave : autoCaveDetected;
        if (modeBtn != null) {
            modeBtn.setText(mode3d ? "3D" : "2D");
            modeBtn.setTextColor(mode3d ? COL_GOLD : COL_CYAN);
        }
        if (locBtn != null) {
            locBtn.setText(showMyLocation ? "My Location: ON" : "My Location: HIDDEN");
            locBtn.setTextColor(showMyLocation ? COL_EMERALD : COL_ROSE);
        }
        if (layerBtn != null) {
            if (selfDimCode == 1) {
                layerBtn.setText("NETHER");
                layerBtn.setTextColor(COL_ROSE);
            } else {
                layerBtn.setText(cave ? "Cave" : "Surface");
                layerBtn.setTextColor(cave ? COL_CYAN : COL_GOLD);
            }
        }
        if (gridBtn != null) {
            gridBtn.setTextColor(showChunkBorders ? COL_EMERALD : COL_MUTED);
        }
        if (wpBtn != null) wpBtn.setText("WP(" + waypoints.size() + ")");
        if (rotBtn != null) rotBtn.setText(mmRotate ? "ROT" : "N↑");
        if (shapeBtn != null) shapeBtn.setText(mmRound ? "○" : "□");
        if (sizeBtn != null) sizeBtn.setText(MM_SIZE_LABELS[mmSizeIdx]);
        if (playersBtn != null) playersBtn.setText(remotePlayers.size() + "p");
        if (mmFooter != null) {
            mmFooter.setText(Math.round(selfX) + " " + Math.round(selfY) + " " + Math.round(selfZ)
                    + (cave ? " C" : " S"));
        }
    }

    private TextView makeTbBtn(String txt, int col, View.OnClickListener click) {
        TextView tv = new TextView(activity);
        tv.setText(txt);
        tv.setTextColor(col);
        tv.setTextSize(10f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setPadding(dp(8), dp(5), dp(8), dp(5));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xFF0F1724);
        bg.setCornerRadius(dp(8));
        bg.setStroke(dp(1), 0x44FFFFFF);
        tv.setBackground(bg);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.rightMargin = dp(5);
        tv.setLayoutParams(lp);
        tv.setOnClickListener(click);
        return tv;
    }

    private TextView makeRoundBtn(String txt, int col, View.OnClickListener click) {
        TextView tv = new TextView(activity);
        tv.setText(txt);
        tv.setTextColor(col);
        tv.setTextSize(15f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setGravity(Gravity.CENTER);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xE00F172A);
        bg.setCornerRadius(dp(20));
        bg.setStroke(dp(1), col);
        tv.setBackground(bg);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(dp(36), dp(36));
        lp.topMargin = dp(6);
        tv.setLayoutParams(lp);
        tv.setOnClickListener(click);
        return tv;
    }

    private void showPlayersDialog() {
        List<MapPlayer> list = remotePlayers;
        String[] items = new String[Math.max(1, list.size())];
        if (list.isEmpty()) {
            items[0] = "No other players reporting position yet";
        } else {
            for (int i = 0; i < list.size(); i++) {
                MapPlayer p = list.get(i);
                items[i] = p.name + "  (" + Math.round(p.x) + ", " + Math.round(p.y) + ", " + Math.round(p.z) + " • " + p.dim + ")";
            }
        }
        FreedomGlassKit.showDarkItemsDialog(
                activity,
                "Online Players (" + list.size() + ")",
                items,
                new FreedomGlassKit.ItemClick() {
                    @Override public void onPick(int idx) {
                        if (idx >= 0 && idx < list.size()) {
                            MapPlayer p = list.get(idx);
                            camX = p.x; camZ = p.z;
                            if (canvas != null) canvas.invalidate();
                        }
                    }
                });
    }

    private void showWaypointsDialog() {
        LinearLayout box = new LinearLayout(activity);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(2), dp(2), dp(2), dp(2));
        final android.app.Dialog[] ref = new android.app.Dialog[1];
        if (waypoints.isEmpty()) {
            TextView empty = new TextView(activity);
            empty.setText("No waypoints yet. Long-press anywhere on the World Map or tap + At Player.");
            empty.setTextColor(FreedomGlassKit.TEXT_SEC);
            empty.setTextSize(11f);
            empty.setPadding(0, dp(8), 0, dp(8));
            box.addView(empty);
        } else {
            ScrollView sv = new ScrollView(activity);
            LinearLayout list = new LinearLayout(activity);
            list.setOrientation(LinearLayout.VERTICAL);
            for (final FreedomWorldMapStore.Waypoint w : new ArrayList<>(waypoints)) {
                int dist = (int) Math.round(Math.hypot(w.x - selfX, w.z - selfZ));
                LinearLayout row = new LinearLayout(activity);
                row.setOrientation(LinearLayout.HORIZONTAL);
                row.setGravity(Gravity.CENTER_VERTICAL);
                row.setPadding(dp(10), dp(7), dp(8), dp(7));
                row.setBackground(FreedomGlassKit.cardBg(activity, w.isTarget));
                TextView info = new TextView(activity);
                String dimTag = w.dimCode == 1 ? " [N]" : (w.dimCode == 2 ? " [E]" : "");
                info.setText((w.isTarget ? "★ " : "● ") + w.name + dimTag + "\n" + Math.round(w.x) + ", " + Math.round(w.y) + ", " + Math.round(w.z) + " • " + dist + "m"
                        + (w.visible ? "" : " [hidden]"));
                info.setTextColor(FreedomGlassKit.TEXT);
                info.setTextSize(10.8f);
                row.addView(info, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
                Button btn = FreedomGlassKit.makeSmallButton(activity, "Manage", 0xFF162235, new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        if (ref[0] != null) ref[0].dismiss();
                        promptWaypointActions(w, true);
                    }
                });
                row.addView(btn);
                LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                rlp.bottomMargin = dp(6);
                list.addView(row, rlp);
            }
            sv.addView(list);
            box.addView(sv, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(200)));
        }
        ref[0] = FreedomGlassKit.showDarkDialog(
                activity,
                "Waypoints (" + waypoints.size() + ")",
                box,
                "+ At Player",
                new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        promptWaypointEditor(null, Math.round(selfX), Math.round(selfY), Math.round(selfZ));
                    }
                },
                "Close");
    }

    private void promptWaypointActions(final FreedomWorldMapStore.Waypoint w) {
        promptWaypointActions(w, false);
    }

    private void promptWaypointActions(final FreedomWorldMapStore.Waypoint w, final boolean reopenList) {
        String[] actions = {
            w.isTarget ? "Unset Compass Target" : "Set as Compass Target ★",
            w.visible ? "Hide on Map" : "Show on Map",
            "Center Map Here",
            "Edit Waypoint",
            "Teleport (/tp)",
            "Delete Waypoint"
        };
        FreedomGlassKit.showDarkItemsDialog(
                activity,
                w.name + " (" + Math.round(w.x) + ", " + Math.round(w.y) + ", " + Math.round(w.z) + ")",
                actions,
                new FreedomGlassKit.ItemClick() {
                    @Override public void onPick(int which) {
                        if (which == 0) {
                            boolean next = !w.isTarget;
                            for (FreedomWorldMapStore.Waypoint o : waypoints) o.isTarget = false;
                            w.isTarget = next;
                            if (next) w.visible = true;
                            saveWaypoints();
                            if (reopenList) showWaypointsDialog();
                        } else if (which == 1) {
                            w.visible = !w.visible;
                            saveWaypoints();
                            if (reopenList) showWaypointsDialog();
                        } else if (which == 2) {
                            camX = w.x; camZ = w.z;
                            if (!fullscreen) openFullscreen();
                            else if (canvas != null) canvas.invalidate();
                        } else if (which == 3) {
                            promptWaypointEditor(w, w.x, w.y, w.z);
                        } else if (which == 4) {
                            final Runnable doTp = () -> {
                                host.onSendQuickCommand(String.format(Locale.US, "tp @s %d %d %d",
                                        Math.round(w.x), Math.round(w.y), Math.round(w.z)));
                                FreedomGlassKit.showToast(activity, "Sent /tp to " + w.name, FreedomGlassKit.EMERALD);
                            };
                            if (w.dimCode != selfDimCode) {
                                TextView msg = new TextView(activity);
                                msg.setText("Waypoint \"" + w.name + "\" was saved in another dimension. Teleport to its coordinates here anyway?");
                                msg.setTextColor(FreedomGlassKit.TEXT_SEC);
                                msg.setTextSize(11f);
                                FreedomGlassKit.showDarkDialog(activity, "Different Dimension", msg, "Teleport",
                                        new View.OnClickListener() {
                                            @Override public void onClick(View v) { doTp.run(); }
                                        }, "Cancel");
                            } else {
                                doTp.run();
                            }
                        } else if (which == 5) {
                            waypoints.remove(w);
                            saveWaypoints();
                            if (reopenList) showWaypointsDialog();
                        }
                    }
                });
    }

    private void promptWaypointEditor(final FreedomWorldMapStore.Waypoint existing, double defX, double defY, double defZ) {
        LinearLayout box = new LinearLayout(activity);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(2), dp(2), dp(2), dp(2));
        final EditText nameIn = new EditText(activity);
        nameIn.setHint("Waypoint name (Home, Base, Farm...)");
        nameIn.setText(existing != null ? existing.name : "Base");
        nameIn.setTextColor(FreedomGlassKit.TEXT);
        nameIn.setHintTextColor(FreedomGlassKit.TEXT_SEC);
        nameIn.setBackground(FreedomGlassKit.roundRect(activity, FreedomGlassKit.INPUT_BG, FreedomGlassKit.RIM_SUBTLE, 0.8f, 9f));
        nameIn.setPadding(dp(10), dp(7), dp(10), dp(7));
        box.addView(nameIn);
        LinearLayout coordsRow = new LinearLayout(activity);
        coordsRow.setOrientation(LinearLayout.HORIZONTAL);
        coordsRow.setPadding(0, dp(8), 0, 0);
        final EditText xIn = new EditText(activity);
        xIn.setHint("X");
        xIn.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_SIGNED);
        xIn.setText(String.valueOf(Math.round(defX)));
        xIn.setTextColor(FreedomGlassKit.TEXT);
        xIn.setHintTextColor(FreedomGlassKit.TEXT_SEC);
        xIn.setBackground(FreedomGlassKit.roundRect(activity, FreedomGlassKit.INPUT_BG, FreedomGlassKit.RIM_SUBTLE, 0.8f, 9f));
        xIn.setPadding(dp(8), dp(6), dp(8), dp(6));
        final EditText yIn = new EditText(activity);
        yIn.setHint("Y");
        yIn.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_SIGNED);
        yIn.setText(String.valueOf(Math.round(defY)));
        yIn.setTextColor(FreedomGlassKit.TEXT);
        yIn.setHintTextColor(FreedomGlassKit.TEXT_SEC);
        yIn.setBackground(FreedomGlassKit.roundRect(activity, FreedomGlassKit.INPUT_BG, FreedomGlassKit.RIM_SUBTLE, 0.8f, 9f));
        yIn.setPadding(dp(8), dp(6), dp(8), dp(6));
        final EditText zIn = new EditText(activity);
        zIn.setHint("Z");
        zIn.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_SIGNED);
        zIn.setText(String.valueOf(Math.round(defZ)));
        zIn.setTextColor(FreedomGlassKit.TEXT);
        zIn.setHintTextColor(FreedomGlassKit.TEXT_SEC);
        zIn.setBackground(FreedomGlassKit.roundRect(activity, FreedomGlassKit.INPUT_BG, FreedomGlassKit.RIM_SUBTLE, 0.8f, 9f));
        zIn.setPadding(dp(8), dp(6), dp(8), dp(6));
        LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        cLp.rightMargin = dp(6);
        coordsRow.addView(xIn, cLp);
        coordsRow.addView(yIn, cLp);
        coordsRow.addView(zIn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        box.addView(coordsRow);
        final int[] pickedColor = { existing != null ? existing.color : FreedomWorldMapStore.WP_COLORS[waypoints.size() % FreedomWorldMapStore.WP_COLORS.length] };
        LinearLayout swatches = new LinearLayout(activity);
        swatches.setOrientation(LinearLayout.HORIZONTAL);
        swatches.setPadding(0, dp(10), 0, 0);
        final List<View> swatchViews = new ArrayList<>();
        for (final int col : FreedomWorldMapStore.WP_COLORS) {
            final View sw = new View(activity);
            final GradientDrawable sd = new GradientDrawable();
            sd.setShape(GradientDrawable.OVAL);
            sd.setColor(col);
            sd.setStroke(dp(col == pickedColor[0] ? 3 : 1), col == pickedColor[0] ? 0xFFFFFFFF : 0x55FFFFFF);
            sw.setBackground(sd);
            sw.setOnClickListener(new View.OnClickListener() {
                @Override public void onClick(View v) {
                    pickedColor[0] = col;
                    for (int i = 0; i < swatchViews.size(); i++) {
                        GradientDrawable d2 = (GradientDrawable) swatchViews.get(i).getBackground();
                        int c2 = FreedomWorldMapStore.WP_COLORS[i];
                        d2.setStroke(dp(c2 == col ? 3 : 1), c2 == col ? 0xFFFFFFFF : 0x55FFFFFF);
                    }
                }
            });
            swatchViews.add(sw);
            LinearLayout.LayoutParams slp = new LinearLayout.LayoutParams(dp(24), dp(24));
            slp.rightMargin = dp(8);
            swatches.addView(sw, slp);
        }
        box.addView(swatches);
        FreedomGlassKit.showDarkDialog(
                activity,
                existing != null ? "Edit Waypoint" : "New Waypoint",
                box,
                "Save",
                new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        String nm = nameIn.getText().toString().trim();
                        if (nm.isEmpty()) nm = "Pin";
                        double wx, wy, wz;
                        try {
                            wx = Double.parseDouble(xIn.getText().toString().trim());
                            wy = Double.parseDouble(yIn.getText().toString().trim());
                            wz = Double.parseDouble(zIn.getText().toString().trim());
                        } catch (NumberFormatException e) {
                            FreedomGlassKit.showToast(activity, "Invalid X/Y/Z number", FreedomGlassKit.CORAL);
                            return;
                        }
                        if (existing != null) {
                            existing.name = nm;
                            existing.x = wx;
                            existing.y = wy;
                            existing.z = wz;
                            existing.color = pickedColor[0];
                        } else {
                            for (FreedomWorldMapStore.Waypoint o : waypoints) o.isTarget = false;
                            waypoints.add(new FreedomWorldMapStore.Waypoint(
                                    "wp_" + System.currentTimeMillis(), nm, wx, wy, wz,
                                    selfDimCode, pickedColor[0], true, true));
                        }
                        saveWaypoints();
                    }
                },
                "Cancel");
    }

    private final class MapCanvasView extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint bmpPaint = new Paint(Paint.FILTER_BITMAP_FLAG);
        private final Path arrow = new Path();
        private final Path clipPath = new Path();
        private float downX, downY;
        private int startPx, startPy;
        private long downTimeMs;
        private boolean moved;

        MapCanvasView(Context ctx) { super(ctx); }

        @Override public boolean onTouchEvent(MotionEvent ev) {
            if (fullscreen) {
                boolean s = scaleDetector.onTouchEvent(ev);
                boolean g = gestureDetector.onTouchEvent(ev);
                return s || g || true;
            }
            // Corner minimap: drag to reposition, or single tap to expand Fullscreen World Map!
            if (params == null || !attached) return false;
            int action = ev.getActionMasked();
            if (action == MotionEvent.ACTION_DOWN) {
                downX = ev.getRawX();
                downY = ev.getRawY();
                startPx = params.x;
                startPy = params.y;
                downTimeMs = System.currentTimeMillis();
                moved = false;
                return true;
            } else if (action == MotionEvent.ACTION_MOVE) {
                float dx = ev.getRawX() - downX;
                float dy = ev.getRawY() - downY;
                if (Math.hypot(dx, dy) > dp(6)) moved = true;
                if (moved) {
                    DisplayMetrics dm = activity.getResources().getDisplayMetrics();
                    // Gravity is TOP | END so dragging left increases x offset from right edge.
                    cornerX = Math.max(0, Math.min(dm.widthPixels - params.width, Math.round(startPx - dx)));
                    cornerY = Math.max(0, Math.min(dm.heightPixels - params.height, Math.round(startPy + dy)));
                    params.x = cornerX;
                    params.y = cornerY;
                    try { wm.updateViewLayout(root, params); } catch (Throwable ignored) {}
                }
                return true;
            } else if (action == MotionEvent.ACTION_UP && !moved && (System.currentTimeMillis() - downTimeMs) < 400L) {
                toggleFullscreen();
                return true;
            }
            return true;
        }

        @Override protected void onDraw(Canvas c) {
            int w = getWidth(), h = getHeight();
            if (w <= 0 || h <= 0) return;
            float cx = w / 2f, cy = h / 2f;
            boolean rotateMap = !fullscreen && mmRotate;
            float mapRotDeg = rotateMap ? (180f - selfYaw) : 0f;
            float zoom = fullscreen ? fsZoom : mmZoom;
            double drawCamX = fullscreen ? camX : selfX;
            double drawCamZ = fullscreen ? camZ : selfZ;
            String layerKey = currentLayerKey();

            c.save();
            if (!fullscreen && mmRound) {
                clipPath.reset();
                clipPath.addCircle(cx, cy, Math.min(cx, cy) - 1f, Path.Direction.CW);
                c.clipPath(clipPath);
            }
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(0xFF0A1220);
            c.drawRect(0, 0, w, h, paint);

            c.save();
            if (mode3d) {
                // 60 FPS Cached 2.5D Isometric Tiles: pure hardware-accelerated Canvas matrix composite!
                store.drawCachedIsoRegions(c, layerKey, drawCamX, drawCamZ, zoom, w, h, bmpPaint, invalidateUi);
            } else {
                if (rotateMap) c.rotate(mapRotDeg, cx, cy);
                // Xaero-style razor-sharp 2D tiles (FILTER_BITMAP = false)
                bmpPaint.setFilterBitmap(false);
                store.drawVisibleRegions(c, layerKey, drawCamX, drawCamZ, zoom, w, h, bmpPaint, invalidateUi);

                // Chunk borders
                if (showChunkBorders) {
                    float step = 16f * zoom;
                    if (step >= 10f) {
                        paint.setColor(0x28FFFFFF);
                        paint.setStrokeWidth(1f);
                        float span = rotateMap ? (float) Math.hypot(w, h) : Math.max(w, h);
                        float left = cx - span / 2f, right = cx + span / 2f;
                        float top = cy - span / 2f, bottom = cy + span / 2f;
                        float offX = cx + (float) (((Math.floor((drawCamX - (span / 2f) / zoom) / 16.0) * 16.0) - drawCamX) * zoom);
                        for (float gx = offX; gx <= right; gx += step) c.drawLine(gx, top, gx, bottom, paint);
                        float offZ = cy + (float) (((Math.floor((drawCamZ - (span / 2f) / zoom) / 16.0) * 16.0) - drawCamZ) * zoom);
                        for (float gy = offZ; gy <= bottom; gy += step) c.drawLine(left, gy, right, gy, paint);
                    }
                }
            }
            c.restore();

            if (!hasRealTerrain && store.regionCount(layerKey) == 0) {
                paint.setColor(COL_MUTED);
                paint.setTextSize(dp(fullscreen ? 13 : 8));
                paint.setTextAlign(Paint.Align.CENTER);
                c.drawText("Exploring terrain...", cx, cy + dp(18), paint);
                paint.setTextAlign(Paint.Align.LEFT);
            }

            // Online remote players (projected onto cached 2.5D isometric plane or sharp 2D plane)
            for (MapPlayer mp : remotePlayers) {
                if (mp.name.equalsIgnoreCase(selfName)) continue;
                float[] sp = mode3d
                        ? worldToIsoScreen(mp.x, mp.y, mp.z, drawCamX, drawCamZ, zoom, cx, cy)
                        : worldToScreen(mp.x, mp.z, drawCamX, drawCamZ, zoom, cx, cy, mapRotDeg);
                if (sp[0] < -16 || sp[0] > w + 16 || sp[1] < -16 || sp[1] > h + 16) continue;
                paint.setStyle(Paint.Style.FILL);
                paint.setColor(COL_EMERALD);
                c.drawCircle(sp[0], sp[1], dp(fullscreen ? 5 : 3), paint);
                paint.setColor(0xFF05080F);
                paint.setStyle(Paint.Style.STROKE);
                paint.setStrokeWidth(1.5f);
                c.drawCircle(sp[0], sp[1], dp(fullscreen ? 5 : 3), paint);
                paint.setStyle(Paint.Style.FILL);
                if (fullscreen) {
                    paint.setColor(COL_TEXT);
                    paint.setTextSize(dp(10));
                    c.drawText(mp.name, sp[0] + dp(7), sp[1] + dp(3), paint);
                }
            }

            // Waypoints (with vertical sky beams in 3D cached isometric view!)
            for (FreedomWorldMapStore.Waypoint wp : waypoints) {
                if (!wp.visible || wp.dimCode != selfDimCode) continue;
                float[] sp = mode3d
                        ? worldToIsoScreen(wp.x, wp.y, wp.z, drawCamX, drawCamZ, zoom, cx, cy)
                        : worldToScreen(wp.x, wp.z, drawCamX, drawCamZ, zoom, cx, cy, mapRotDeg);
                boolean inside = sp[0] >= 8 && sp[0] <= w - 8 && sp[1] >= 8 && sp[1] <= h - 8;
                if (inside) {
                    if (mode3d && fullscreen) {
                        paint.setStyle(Paint.Style.STROKE);
                        paint.setStrokeWidth(dp(2));
                        paint.setColor((wp.color & 0x00FFFFFF) | 0x99000000);
                        c.drawLine(sp[0], sp[1], sp[0], Math.max(0, sp[1] - dp(44)), paint);
                    }
                    paint.setStyle(Paint.Style.FILL);
                    paint.setColor(wp.color);
                    float r = dp(fullscreen ? 6 : 4);
                    c.drawCircle(sp[0], sp[1], r, paint);
                    paint.setColor(0xFF05080F);
                    paint.setStyle(Paint.Style.STROKE);
                    paint.setStrokeWidth(1.8f);
                    c.drawCircle(sp[0], sp[1], r, paint);
                    paint.setStyle(Paint.Style.FILL);
                    if (fullscreen || wp.isTarget) {
                        paint.setColor(0xFFFFFFFF);
                        paint.setTextSize(dp(fullscreen ? 10 : 7));
                        int dist = (int) Math.round(Math.hypot(wp.x - selfX, wp.z - selfZ));
                        c.drawText(fullscreen ? (wp.name + " " + dist + "m") : wp.name, sp[0] + r + dp(3), sp[1] + dp(3), paint);
                    }
                } else if (!fullscreen && wp.isTarget) {
                    double ang = Math.atan2(sp[1] - cy, sp[0] - cx);
                    float edgeR = mmRound ? (Math.min(cx, cy) - dp(7)) : (Math.min(cx, cy) - dp(7));
                    float ex = cx + (float) Math.cos(ang) * edgeR;
                    float ey = cy + (float) Math.sin(ang) * edgeR;
                    c.save();
                    c.translate(ex, ey);
                    c.rotate((float) Math.toDegrees(ang) + 90f);
                    arrow.reset();
                    float ar = dp(5);
                    arrow.moveTo(0, -ar);
                    arrow.lineTo(-ar * 0.75f, ar * 0.8f);
                    arrow.lineTo(ar * 0.75f, ar * 0.8f);
                    arrow.close();
                    paint.setStyle(Paint.Style.FILL);
                    paint.setColor(wp.color);
                    c.drawPath(arrow, paint);
                    c.restore();
                }
            }

            // Local player arrow
            float[] selfPt = mode3d
                    ? worldToIsoScreen(selfX, selfY, selfZ, drawCamX, drawCamZ, zoom, cx, cy)
                    : worldToScreen(selfX, selfZ, drawCamX, drawCamZ, zoom, cx, cy, mapRotDeg);
            c.save();
            c.translate(selfPt[0], selfPt[1]);
            c.rotate(rotateMap ? 180f : selfYaw);
            arrow.reset();
            float r = dp(fullscreen ? 7 : 5);
            arrow.moveTo(0, r);
            arrow.lineTo(-r * 0.72f, -r * 0.72f);
            arrow.lineTo(0, -r * 0.35f);
            arrow.lineTo(r * 0.72f, -r * 0.72f);
            arrow.close();
            paint.setColor(0xFF05080F);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(2.4f);
            c.drawPath(arrow, paint);
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(COL_CYAN);
            c.drawPath(arrow, paint);
            c.restore();

            // Corner Minimap N/E/S/W rim letters
            if (!fullscreen) {
                float rimR = Math.min(cx, cy) - dp(9);
                String[] dirs = {"N", "E", "S", "W"};
                double[] baseAngles = {-Math.PI / 2.0, 0.0, Math.PI / 2.0, Math.PI};
                paint.setTextSize(dp(8));
                paint.setTypeface(Typeface.DEFAULT_BOLD);
                paint.setTextAlign(Paint.Align.CENTER);
                double rotRad = Math.toRadians(mapRotDeg);
                for (int i = 0; i < 4; i++) {
                    double a = baseAngles[i] + rotRad;
                    float lx = cx + (float) Math.cos(a) * rimR;
                    float ly = cy + (float) Math.sin(a) * rimR + dp(3);
                    paint.setColor(i == 0 ? COL_ROSE : 0xFFF8FAFC);
                    c.drawText(dirs[i], lx, ly, paint);
                }
                paint.setTextAlign(Paint.Align.LEFT);
            }
            c.restore();

            // Fullscreen subtle center crosshair + bottom-left telemetry pill
            if (fullscreen) {
                paint.setStyle(Paint.Style.STROKE);
                paint.setStrokeWidth(1.5f);
                paint.setColor(0x66FFFFFF);
                c.drawLine(cx - dp(8), cy, cx + dp(8), cy, paint);
                c.drawLine(cx, cy - dp(8), cx, cy + dp(8), paint);
                paint.setStyle(Paint.Style.FILL);
                paint.setColor(0xCC05080F);
                c.drawRect(0, h - dp(22), w, h, paint);
                paint.setColor(0xFFF8FAFC);
                paint.setTextSize(dp(10));
                int regs = store.regionCount(layerKey);
                long chunks = regs * 1024L;
                String lodLbl = FreedomWorldMapStore.currentLodLabel(fsZoom, mode3d);
                c.drawText(
                        String.format(Locale.US,
                                "%s  •  X:%d Y:%d Z:%d  •  %s  •  %.2fx  •  Gen: %d reg (%,d chk)  •  %s",
                                lodLbl,
                                Math.round(selfX), Math.round(selfY), Math.round(selfZ),
                                selfDim,
                                fsZoom, regs, chunks,
                                showMyLocation ? "Loc: ON" : "Loc: HIDDEN"),
                        dp(10), h - dp(7), paint);
            }
        }
    }

    private static float[] worldToIsoScreen(
            double wx, double wy, double wz, double camX, double camZ, float zoom,
            float cx, float cy) {
        float dx = (float) (wx - camX);
        float dz = (float) (wz - camZ);
        float sx = cx + (dx - dz) * FreedomWorldMapStore.ISO_KX * zoom;
        float sy = cy + ((dx + dz) * FreedomWorldMapStore.ISO_KY - ((float) wy - 64f) * FreedomWorldMapStore.ISO_KZ) * zoom;
        return new float[]{sx, sy};
    }

    private static float[] worldToScreen(
            double wx, double wz, double camX, double camZ, float zoom,
            float cx, float cy, float rotDeg) {
        float dx = (float) ((wx - camX) * zoom);
        float dy = (float) ((wz - camZ) * zoom);
        if (rotDeg == 0f) return new float[]{cx + dx, cy + dy};
        double rad = Math.toRadians(rotDeg);
        float cos = (float) Math.cos(rad);
        float sin = (float) Math.sin(rad);
        return new float[]{cx + (dx * cos - dy * sin), cy + (dx * sin + dy * cos)};
    }

    private static int dp(Activity a, int v) {
        return Math.round(v * a.getResources().getDisplayMetrics().density);
    }
    private int dp(int v) { return dp(activity, v); }
}
