package org.freedomsmp.client;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.RectF;
import android.util.Log;
import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ThreadFactory;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.zip.Deflater;
import java.util.zip.Inflater;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Persistent Xaero-style Region Tile Cache (512x512 blocks = 32x32 chunks per file)
 * plus multi-waypoint JSON store per server.
 *
 * Disk format: `files/worldmap/<server_key>/<layer_key>/r.<rx>.<rz>.bin`
 *   [0..3]   ASCII magic "FWM1"
 *   [4]      version = 1
 *   [5..8]   regionX (big-endian i32)
 *   [9..12]  regionZ (big-endian i32)
 *   [13..16] deflated payload length (u32)
 *   [17..]   Deflater(BEST_SPEED) compressed: 512*512 ARGB ints + 512*512 height shorts
 *
 * RAM budget: holds only Bitmap (1 MB) + height shorts (0.5 MB) per active LRU region
 * (max 6 regions = ~9 MB peak only while map is active). All disk I/O runs strictly on `ioExec`.
 */
public final class FreedomWorldMapStore {
    private static final String TAG = "FreedomWorldMap";
    public static final int TEX_SIZE = 128;
    public static final int REGION_SIZE = 512;
    public static final int REGION_SHIFT = 9;
    public static final int REGION_LEN = REGION_SIZE * REGION_SIZE;
    public static final short HEIGHT_EMPTY = Short.MIN_VALUE;
    private static final int DEFAULT_MAX_CACHED_REGIONS = 6;
    private static final int DEFAULT_MAX_CACHED_ISO_TILES = 8;
    private final int maxCachedRegions;
    private final int maxCachedIsoTiles;
    public static final int ISO_TILE_W = 512;
    public static final int ISO_TILE_H = 304;
    public static final float ISO_OX = 256f;
    public static final float ISO_OY = 152f;
    public static final float ISO_KX = 0.475f;
    public static final float ISO_KY = 0.2375f;
    public static final float ISO_KZ = 0.48f;
    private static final int FILE_MAGIC = 0x46574D31; // "FWM1"
    private static final int FILE_VERSION = 1;
    private static final int RAW_BYTES_LEN = REGION_LEN * 4 + REGION_LEN * 2;
    private static final String PREFS = "freedom_map_prefs";

    public static final int[] WP_COLORS = {
        0xFFF59E0B, // Gold
        0xFF38BDF8, // Cyan
        0xFF10B981, // Emerald
        0xFFF43F5E, // Rose
        0xFFA78BFA, // Violet
        0xFFF8FAFC  // White
    };

    public static final class Waypoint {
        public final String id;
        public String name;
        public double x;
        public double y;
        public double z;
        public int dimCode;
        public int color;
        public boolean visible;
        public boolean isTarget;

        public Waypoint(String id, String name, double x, double y, double z,
                        int dimCode, int color, boolean visible, boolean isTarget) {
            this.id = id;
            this.name = name;
            this.x = x;
            this.y = y;
            this.z = z;
            this.dimCode = dimCode;
            this.color = color;
            this.visible = visible;
            this.isTarget = isTarget;
        }
    }

    private static final class Region {
        final String key;
        final String layerKey;
        final int rx;
        final int rz;
        final Bitmap bmp;
        final short[] heights;
        boolean dirty = false;
        long dirtyVersion = 0L;

        Region(String key, String layerKey, int rx, int rz, Bitmap bmp, short[] heights) {
            this.key = key;
            this.layerKey = layerKey;
            this.rx = rx;
            this.rz = rz;
            this.bmp = bmp;
            this.heights = heights;
        }
    }

    private final Context appCtx;
    private final Object lock = new Object();
    private final Object ioWriteLock = new Object();
    private final AtomicBoolean flushQueued = new AtomicBoolean(false);
    // Reusable scratch buffers guarded strictly by ioWriteLock (avoids 1.5 MB LOS queue churn).
    private int[] writePixels;
    private short[] writeHeights;
    private byte[] writeRawBytes;
    private byte[] writeDeflateBuf;
    // Reusable pixel buffer owned strictly by ioExec for fast direct 2.5D iso rasterization.
    private int[] isoBuf;
    private final ExecutorService ioExec = Executors.newSingleThreadExecutor(new ThreadFactory() {
        @Override public Thread newThread(Runnable r) {
            Thread t = new Thread(r, "freedom-worldmap-io");
            t.setPriority(Thread.MIN_PRIORITY);
            t.setDaemon(true);
            return t;
        }
    });

    private String serverKey = "freedom_smp";
    private final LinkedHashMap<String, Region> lru = new LinkedHashMap<>(16, 0.75f, true);
    private final LinkedHashMap<String, Bitmap> isoLru = new LinkedHashMap<>(8, 0.75f, true);
    private final Set<String> isoBaking = new HashSet<>();
    private final Map<String, Set<Long>> diskIndex = new HashMap<>();
    private final Map<String, Integer> cachedRegionCounts = new HashMap<>();
    private final Set<String> indexedLayers = new HashSet<>();
    private final Set<String> loadingKeys = new HashSet<>();
    private final int[] stampScratch = new int[TEX_SIZE * TEX_SIZE];
    private final Rect srcRect = new Rect();
    private final RectF dstRect = new RectF();
    private volatile long lastSaveCheckMs = 0L;
    /** Revision per generated server region tile already merged into the cache. */
    private final SharedPreferences srvPrefs;
    private final Set<String> serverSyncing = new HashSet<>();
    private final Set<String> hdDetailSyncing = new HashSet<>();

    public FreedomWorldMapStore(Context ctx) {
        this.appCtx = ctx.getApplicationContext();
        this.srvPrefs = appCtx.getSharedPreferences("freedom_worldmap_server", Context.MODE_PRIVATE);
        boolean lowRam = FreedomGraphicsProbe.isLowRamOrPowerVr(appCtx);
        this.maxCachedRegions = lowRam ? 3 : DEFAULT_MAX_CACHED_REGIONS;
        this.maxCachedIsoTiles = lowRam ? 4 : DEFAULT_MAX_CACHED_ISO_TILES;
    }

    /**
     * Stitches the server's generated world (`.mca` regions) into the local
     * region cache: fetches `/api/features/worldmap/index`, then only the
     * region tiles whose revision changed, over the signed OP_API_PROXY
     * channel. Runs strictly on the low-priority io thread and caches merged
     * tiles permanently in the regular region files.
     */
    public void syncServerWorldAsync(final Context ctx, final String layerKey, final int dimCode, final Runnable onChanged) {
        if (dimCode != 0) return; // the generated .mca world feed is the Overworld
        final String sk;
        synchronized (lock) {
            sk = serverKey;
        }
        final String guard = sk + "|" + layerKey;
        synchronized (lock) {
            if (serverSyncing.contains(guard)) return;
            serverSyncing.add(guard);
        }
        ioExec.execute(new Runnable() {
            @Override public void run() {
                int merged = 0;
                try {
                    String idx = FreedomSecurityManager.apiGet(ctx, "/api/features/worldmap/index?dim=overworld", 6000);
                    if (idx != null && !idx.isEmpty()) {
                        JSONObject o = new JSONObject(idx);
                        JSONArray arr = o.optJSONArray("regions");
                        if (o.optBoolean("ok", false) && arr != null) {
                            for (int i = 0; i < arr.length() && merged < 6; i++) {
                                JSONObject r = arr.optJSONObject(i);
                                if (r == null) continue;
                                int rx = r.optInt("rx", Integer.MIN_VALUE);
                                int rz = r.optInt("rz", Integer.MIN_VALUE);
                                String rev = r.optString("rev", "");
                                if (rx == Integer.MIN_VALUE || rz == Integer.MIN_VALUE || rev.isEmpty()) continue;
                                String rk = "srvlod2_" + layerKey + "_" + rx + "_" + rz;
                                if (rev.equals(srvPrefs.getString(rk, ""))) continue;
                                String body = FreedomSecurityManager.apiGet(ctx,
                                        "/api/features/worldmap/region?dim=overworld&lod=2&rx=" + rx + "&rz=" + rz, 8000);
                                if (body == null || body.isEmpty()) continue;
                                JSONObject t = new JSONObject(body);
                                if (!t.optBoolean("ok", false)) continue;
                                int size = t.optInt("size", 256);
                                String enc = t.optString("encoding", "raw");
                                byte[] pix = android.util.Base64.decode(t.optString("pixels", ""), android.util.Base64.DEFAULT);
                                byte[] hgt = android.util.Base64.decode(t.optString("heights", ""), android.util.Base64.DEFAULT);
                                if ("deflate".equals(enc)) {
                                    pix = inflateBytes(pix, size * size * 2);
                                    hgt = inflateBytes(hgt, size * size);
                                }
                                if (size <= 0 || REGION_SIZE % size != 0 || pix.length < size * size * 2 || hgt.length < size * size) continue;
                                if (mergeServerTileOffset(layerKey, rx, rz, size, 0, 0, pix, hgt, false)) {
                                    merged++;
                                }
                                srvPrefs.edit().putString(rk, t.optString("rev", rev)).apply();
                            }
                        }
                    }
                } catch (Throwable t) {
                    Log.w(TAG, "syncServerWorld failed: " + t.getMessage());
                } finally {
                    synchronized (lock) {
                        serverSyncing.remove(guard);
                    }
                }
                if (merged > 0) {
                    // Flush all merged regions in ONE coalesced pass instead of once per loop iteration.
                    flushDirtyAsync();
                    if (onChanged != null) onChanged.run();
                }
            }
        });
    }

    /** Lazily fetches a pixel-exact 1:1 256x256 HD quadrant when zoomed in on a region. */
    public void syncDetailQuadrantAsync(
            final Context ctx,
            final String layerKey,
            final int dimCode,
            final double worldX,
            final double worldZ,
            final Runnable onChanged) {
        if (dimCode != 0) return;
        final int wx = (int) Math.floor(worldX);
        final int wz = (int) Math.floor(worldZ);
        final int rx = Math.floorDiv(wx, REGION_SIZE);
        final int rz = Math.floorDiv(wz, REGION_SIZE);
        final int qx = (wx - (rx << REGION_SHIFT)) >= 256 ? 1 : 0;
        final int qz = (wz - (rz << REGION_SHIFT)) >= 256 ? 1 : 0;
        final String rk = "srvhd_" + layerKey + "_" + rx + "_" + rz + "_" + qx + "_" + qz;
        if (!srvPrefs.getString(rk, "").isEmpty()) return;
        synchronized (lock) {
            if (hdDetailSyncing.contains(rk)) return;
            hdDetailSyncing.add(rk);
        }
        ioExec.execute(new Runnable() {
            @Override public void run() {
                try {
                    String body = FreedomSecurityManager.apiGet(ctx,
                            "/api/features/worldmap/region?dim=overworld&lod=1&rx=" + rx + "&rz=" + rz + "&qx=" + qx + "&qz=" + qz,
                            8000);
                    if (body == null || body.isEmpty()) return;
                    JSONObject t = new JSONObject(body);
                    if (!t.optBoolean("ok", false)) return;
                    int size = t.optInt("size", 256);
                    String enc = t.optString("encoding", "raw");
                    byte[] pix = android.util.Base64.decode(t.optString("pixels", ""), android.util.Base64.DEFAULT);
                    byte[] hgt = android.util.Base64.decode(t.optString("heights", ""), android.util.Base64.DEFAULT);
                    if ("deflate".equals(enc)) {
                        pix = inflateBytes(pix, size * size * 2);
                        hgt = inflateBytes(hgt, size * size);
                    }
                    if (size == 256 && pix.length >= 256 * 256 * 2 && hgt.length >= 256 * 256) {
                        if (mergeServerTileOffset(layerKey, rx, rz, 256, qx * 256, qz * 256, pix, hgt, true)) {
                            srvPrefs.edit().putString(rk, t.optString("rev", "1")).apply();
                            flushDirtyAsync();
                            if (onChanged != null) onChanged.run();
                        }
                    }
                } catch (Throwable t) {
                    Log.w(TAG, "syncDetailQuadrant failed: " + t.getMessage());
                } finally {
                    synchronized (lock) { hdDetailSyncing.remove(rk); }
                }
            }
        });
    }

    private static byte[] inflateBytes(byte[] src, int expectedLen) {
        // Matches FreedomWorldMapServer.kt Deflater(BEST_SPEED) (zlib header, nowrap=false).
        byte[] out = inflateWithMode(src, expectedLen, false);
        if (out.length == 0 && src != null && src.length > 0) {
            out = inflateWithMode(src, expectedLen, true);
        }
        return out;
    }

    private static byte[] inflateWithMode(byte[] src, int expectedLen, boolean nowrap) {
        Inflater inf = new Inflater(nowrap);
        inf.setInput(src);
        byte[] out = new byte[expectedLen];
        int pos = 0;
        try {
            while (!inf.finished() && pos < expectedLen) {
                int n = inf.inflate(out, pos, expectedLen - pos);
                if (n <= 0) {
                    if (inf.needsInput() || inf.needsDictionary()) break;
                    continue;
                }
                pos += n;
            }
        } catch (Throwable ignored) {
            return new byte[0];
        } finally {
            inf.end();
        }
        return pos > 0 ? out : new byte[0];
    }

    private static int shadeRgb(int argb, float factor) {
        int a = argb & 0xFF000000;
        int r = Math.min(255, Math.max(0, Math.round(((argb >>> 16) & 0xFF) * factor)));
        int g = Math.min(255, Math.max(0, Math.round(((argb >>> 8) & 0xFF) * factor)));
        int b = Math.min(255, Math.max(0, Math.round((argb & 0xFF) * factor)));
        return a | (r << 16) | (g << 8) | b;
    }

    /**
     * Merges a 1:2 overview (`bpp=2`, full region) or 1:1 HD quadrant (`bpp=1`, `256x256` at `offX, offZ`)
     * with NW Topographic Hill-Shading (`h(x,z) - h(x-1,z-1)`) and crisp water depth tinting.
     */
    private boolean mergeServerTileOffset(
            String layerKey,
            int rx,
            int rz,
            int size,
            int offX,
            int offZ,
            byte[] pix,
            byte[] hgt,
            boolean exactDetail) {
        Region reg = getOrLoadSync(layerKey, rx, rz);
        if (reg == null) return false;
        int bpp = exactDetail ? 1 : (REGION_SIZE / size);
        int spanX = size * bpp;
        int[] strip = new int[spanX * bpp];
        boolean changed = false;
        synchronized (lock) {
            if (reg.bmp.isRecycled()) return false;
            for (int tz = 0; tz < size; tz++) {
                int lz = offZ + tz * bpp;
                reg.bmp.getPixels(strip, 0, spanX, offX, lz, spanX, bpp);
                boolean rowChanged = false;
                for (int tx = 0; tx < size; tx++) {
                    int idx = tz * size + tx;
                    int rgb565 = (pix[idx * 2] & 0xFF) | ((pix[idx * 2 + 1] & 0xFF) << 8);
                    int rawH = hgt[idx];
                    // Skip unmapped sentinel cells and magenta/purple missing-texture artifacts
                    // so clean dark map background shows instead of lavender edge glitches.
                    if (rgb565 == 0x0000 || rgb565 == 0xF81F || rawH == -128) continue;
                    int r = ((rgb565 >> 11) & 0x1F) * 255 / 31;
                    int g = ((rgb565 >> 5) & 0x3F) * 255 / 63;
                    int b = (rgb565 & 0x1F) * 255 / 31;
                    if (isArtifactPurple(r, g, b)) continue;
                    int hv = 64 + rawH;
                    if (hv < -64) hv = -64;
                    if (hv > 511) hv = 511;
                    // NW Topographic Hill-Shading: h(x,z) - h(x-1,z-1)
                    int nwH = hv;
                    if (tx > 0 && tz > 0) {
                        nwH = 64 + (int) hgt[(tz - 1) * size + (tx - 1)];
                    }
                    int slope = hv - nwH;
                    float shade = Math.max(0.76f, Math.min(1.22f, 1.0f + slope * 0.048f));
                    int argb = shadeRgb(0xFF000000 | (r << 16) | (g << 8) | b, shade);
                    int lx = tx * bpp;
                    for (int dz = 0; dz < bpp; dz++) {
                        int hRow = (lz + dz) * REGION_SIZE + offX + lx;
                        int sRow = dz * spanX + lx;
                        for (int dx = 0; dx < bpp; dx++) {
                            if (!exactDetail && reg.heights[hRow + dx] != HEIGHT_EMPTY) continue;
                            reg.heights[hRow + dx] = (short) hv;
                            if (strip[sRow + dx] != argb) {
                                strip[sRow + dx] = argb;
                                changed = true;
                            }
                            rowChanged = true;
                        }
                    }
                }
                if (rowChanged) {
                    reg.bmp.setPixels(strip, 0, spanX, offX, lz, spanX, bpp);
                }
            }
            if (changed) {
                reg.dirty = true;
                reg.dirtyVersion++;
                // Invalidate cached 2.5D iso bitmap so it re-bakes once in background.
                Bitmap stale = isoLru.remove(mapKey(layerKey, rx, rz));
                if (stale != null && !stale.isRecycled()) stale.recycle();
                Set<Long> set = diskIndex.get(layerKey);
                if (set == null) {
                    set = new HashSet<>();
                    diskIndex.put(layerKey, set);
                }
                if (set.add(packCoords(rx, rz))) recountLayerLocked(layerKey);
            }
        }
        return changed;
    }

    /** Hardware-accelerated 60 FPS cached 2.5D isometric tile compositor. */
    public void drawCachedIsoRegions(
            Canvas c,
            String layerKey,
            double camX,
            double camZ,
            float zoom,
            int viewW,
            int viewH,
            Paint bmpPaint,
            final Runnable onReady) {
        ensureLayerIndexedAsync(layerKey);
        float radius = (Math.max(viewW, viewH) * 0.8f) / Math.max(0.15f, zoom * ISO_KX);
        int rx0 = Math.floorDiv((int) Math.floor(camX - radius), REGION_SIZE);
        int rx1 = Math.floorDiv((int) Math.ceil(camX + radius), REGION_SIZE);
        int rz0 = Math.floorDiv((int) Math.floor(camZ - radius), REGION_SIZE);
        int rz1 = Math.floorDiv((int) Math.ceil(camZ + radius), REGION_SIZE);
        float cx = viewW * 0.5f;
        float cy = viewH * 0.5f;
        bmpPaint.setFilterBitmap(zoom < 1.25f);

        for (int rz = rz0; rz <= rz1; rz++) {
            for (int rx = rx0; rx <= rx1; rx++) {
                final String k = mapKey(layerKey, rx, rz);
                Bitmap iso;
                boolean needBake = false;
                synchronized (lock) {
                    iso = isoLru.get(k);
                    if (iso == null || iso.isRecycled()) {
                        // Check BOTH in-RAM live explored regions (`lru`) and persisted `diskIndex`.
                        boolean hasRegion = lru.containsKey(k);
                        if (!hasRegion) {
                            Set<Long> idx = diskIndex.get(layerKey);
                            hasRegion = idx != null && idx.contains(packCoords(rx, rz));
                        }
                        if (hasRegion && !isoBaking.contains(k)) {
                            isoBaking.add(k);
                            needBake = true;
                        }
                    }
                }
                if (iso != null && !iso.isRecycled()) {
                    double rcx = (rx << REGION_SHIFT) + 256.0;
                    double rcz = (rz << REGION_SHIFT) + 256.0;
                    float dx = (float) (rcx - camX);
                    float dz = (float) (rcz - camZ);
                    float dstCx = cx + (dx - dz) * ISO_KX * zoom;
                    float dstCy = cy + (dx + dz) * ISO_KY * zoom;
                    srcRect.set(0, 0, ISO_TILE_W, ISO_TILE_H);
                    dstRect.set(
                            dstCx - ISO_OX * zoom,
                            dstCy - ISO_OY * zoom,
                            dstCx + (ISO_TILE_W - ISO_OX) * zoom,
                            dstCy + (ISO_TILE_H - ISO_OY) * zoom);
                    c.drawBitmap(iso, srcRect, dstRect, bmpPaint);
                } else if (needBake) {
                    final String lk = layerKey;
                    final int frx = rx;
                    final int frz = rz;
                    ioExec.execute(new Runnable() {
                        @Override public void run() {
                            try {
                                Region reg = getOrLoadSync(lk, frx, frz);
                                if (reg != null && !reg.bmp.isRecycled()) {
                                    Bitmap baked = bakeIsoTile(reg);
                                    if (baked != null) {
                                        synchronized (lock) {
                                            isoLru.put(k, baked);
                                            while (isoLru.size() > maxCachedIsoTiles) {
                                                Iterator<Map.Entry<String, Bitmap>> it = isoLru.entrySet().iterator();
                                                if (!it.hasNext()) break;
                                                Bitmap old = it.next().getValue();
                                                it.remove();
                                                if (old != null && !old.isRecycled()) old.recycle();
                                            }
                                        }
                                        if (onReady != null) onReady.run();
                                    }
                                }
                            } finally {
                                synchronized (lock) { isoBaking.remove(k); }
                            }
                        }
                    });
                }
            }
        }
    }

    private Bitmap bakeIsoTile(Region reg) {
        int[] pix;
        short[] hs;
        synchronized (ioWriteLock) {
            ensureWriteBuffersLocked();
            synchronized (lock) {
                if (reg.bmp.isRecycled()) return null;
                reg.bmp.getPixels(writePixels, 0, REGION_SIZE, 0, 0, REGION_SIZE, REGION_SIZE);
                System.arraycopy(reg.heights, 0, writeHeights, 0, REGION_LEN);
            }
            pix = writePixels;
            hs = writeHeights;
            if (isoBuf == null) isoBuf = new int[ISO_TILE_W * ISO_TILE_H];
            else java.util.Arrays.fill(isoBuf, 0);
            final int step = 2;
            for (int lz = 0; lz < REGION_SIZE; lz += step) {
                for (int lx = 0; lx < REGION_SIZE; lx += step) {
                    int idx = (lz << REGION_SHIFT) + lx;
                    short hv = hs[idx];
                    if (hv == HEIGHT_EMPTY) continue;
                    int col = pix[idx];
                    if (((col >>> 24) & 0xFF) < 60) continue;
                    int sx = Math.round(ISO_OX + ((lx - 256) - (lz - 256)) * ISO_KX);
                    int sy = Math.round(ISO_OY + ((lx - 256) + (lz - 256)) * ISO_KY - (hv - 64f) * ISO_KZ);
                    if (sx < -2 || sx >= ISO_TILE_W + 2 || sy < -16 || sy >= ISO_TILE_H + 2) continue;
                    int nwH = (lx >= step && lz >= step && hs[((lz - step) << REGION_SHIFT) + (lx - step)] != HEIGHT_EMPTY)
                            ? hs[((lz - step) << REGION_SHIFT) + (lx - step)] : hv;
                    float shade = Math.max(0.78f, Math.min(1.26f, 1.04f + (hv - nwH) * 0.048f));
                    int hS = (lz + step < REGION_SIZE && hs[((lz + step) << REGION_SHIFT) + lx] != HEIGHT_EMPTY)
                            ? hs[((lz + step) << REGION_SHIFT) + lx] : (hv - 4);
                    int drop = hv - hS;
                    if (drop > 1) {
                        int wallH = Math.min(14, Math.max(2, Math.round(drop * ISO_KZ)));
                        int wallCol = shadeRgb(col, 0.68f);
                        int wx0 = Math.max(0, sx - 1);
                        int wx1 = Math.min(ISO_TILE_W - 1, sx + 1);
                        int wy0 = Math.max(0, sy + 1);
                        int wy1 = Math.min(ISO_TILE_H - 1, sy + wallH);
                        for (int py = wy0; py <= wy1; py++) {
                            int row = py * ISO_TILE_W;
                            for (int px = wx0; px <= wx1; px++) {
                                isoBuf[row + px] = wallCol;
                            }
                        }
                    }
                    int topCol = shadeRgb(col, shade);
                    int tx0 = Math.max(0, sx - 1);
                    int tx1 = Math.min(ISO_TILE_W - 1, sx + 1);
                    int ty0 = Math.max(0, sy - 1);
                    int ty1 = Math.min(ISO_TILE_H - 1, sy);
                    for (int py = ty0; py <= ty1; py++) {
                        int row = py * ISO_TILE_W;
                        for (int px = tx0; px <= tx1; px++) {
                            isoBuf[row + px] = topCol;
                        }
                    }
                    if (sx >= 0 && sx < ISO_TILE_W && sy + 1 >= 0 && sy + 1 < ISO_TILE_H) {
                        isoBuf[(sy + 1) * ISO_TILE_W + sx] = topCol;
                    }
                }
            }
            Bitmap out = Bitmap.createBitmap(ISO_TILE_W, ISO_TILE_H, Bitmap.Config.ARGB_8888);
            out.setPixels(isoBuf, 0, ISO_TILE_W, 0, 0, ISO_TILE_W, ISO_TILE_H);
            return out;
        }
    }

    public static String layerKeyFor(int dimCode, boolean cave) {
        if (dimCode == 1) return "ne_c";
        if (dimCode == 2) return cave ? "en_c" : "en_s";
        return cave ? "ow_c" : "ow_s";
    }

    public static String sanitizeServerKey(String raw) {
        if (raw == null || raw.trim().isEmpty()) return "freedom_smp";
        String s = raw.trim().toLowerCase(Locale.ROOT).replaceAll("[^a-z0-9_.-]+", "_");
        if (s.length() > 48) s = s.substring(0, 48);
        return s.isEmpty() ? "freedom_smp" : s;
    }

    public void setServerKey(String raw) {
        String next = sanitizeServerKey(raw);
        List<Region> toFlush = null;
        String oldSk;
        synchronized (lock) {
            if (next.equals(serverKey)) return;
            oldSk = serverKey;
            for (Region r : lru.values()) {
                if (r.dirty && !r.bmp.isRecycled()) {
                    if (toFlush == null) toFlush = new ArrayList<>(lru.size());
                    toFlush.add(r);
                } else if (!r.bmp.isRecycled()) {
                    r.bmp.recycle();
                }
            }
            lru.clear();
            diskIndex.clear();
            cachedRegionCounts.clear();
            indexedLayers.clear();
            loadingKeys.clear();
            serverKey = next;
        }
        if (toFlush != null) {
            for (Region r : toFlush) {
                writeRegionDirect(r, oldSk);
                if (!r.bmp.isRecycled()) r.bmp.recycle();
            }
        }
    }

    public String getServerKey() {
        synchronized (lock) {
            return serverKey;
        }
    }

    private File layerDirLocked(String layerKey) {
        return new File(new File(new File(appCtx.getFilesDir(), "worldmap"), serverKey), layerKey);
    }

    private static long packCoords(int rx, int rz) {
        return (((long) rx) << 32) | (rz & 0xffffffffL);
    }

    private static String mapKey(String layerKey, int rx, int rz) {
        return layerKey + ":" + rx + ":" + rz;
    }

    private void ensureLayerIndexedAsync(final String layerKey) {
        final String sk;
        synchronized (lock) {
            if (indexedLayers.contains(layerKey)) return;
            indexedLayers.add(layerKey);
            sk = serverKey;
        }
        ioExec.execute(new Runnable() {
            @Override public void run() {
                File dir = new File(new File(new File(appCtx.getFilesDir(), "worldmap"), sk), layerKey);
                Set<Long> found = new HashSet<>();
                File[] files = dir.listFiles();
                if (files != null) {
                    for (File f : files) {
                        String n = f.getName();
                        if (!n.startsWith("r.") || !n.endsWith(".bin")) continue;
                        String[] parts = n.substring(2, n.length() - 4).split("\\.");
                        if (parts.length != 2) continue;
                        try {
                            found.add(packCoords(Integer.parseInt(parts[0]), Integer.parseInt(parts[1])));
                        } catch (NumberFormatException ignored) {}
                    }
                }
                synchronized (lock) {
                    if (sk.equals(serverKey)) {
                        Set<Long> cur = diskIndex.get(layerKey);
                        if (cur == null) diskIndex.put(layerKey, found);
                        else cur.addAll(found);
                        recountLayerLocked(layerKey);
                    }
                }
            }
        });
    }

    private void recountLayerLocked(String layerKey) {
        Set<Long> disk = diskIndex.get(layerKey);
        int count = disk != null ? disk.size() : 0;
        for (Region r : lru.values()) {
            if (r.layerKey.equals(layerKey) && (disk == null || !disk.contains(packCoords(r.rx, r.rz)))) {
                count++;
            }
        }
        cachedRegionCounts.put(layerKey, count);
    }

    public int regionCount(String layerKey) {
        ensureLayerIndexedAsync(layerKey);
        synchronized (lock) {
            Integer c = cachedRegionCounts.get(layerKey);
            return c != null ? c : 0;
        }
    }

    /**
     * Copies a centered `size x size` block grid of ARGB colors + elevation heights
     * from cached regions into caller-owned arrays for true 3D isometric relief rasterization.
     */
    public boolean sampleArea(
            String layerKey, int centerX, int centerZ, int size, int step,
            int[] outArgb, short[] outHeight) {
        if (size <= 0 || step <= 0 || outArgb.length < size * size || outHeight.length < size * size) {
            return false;
        }
        int half = (size / 2) * step;
        int startX = centerX - half;
        int startZ = centerZ - half;
        boolean any = false;
        synchronized (lock) {
            int lastRx = Integer.MIN_VALUE;
            int lastRz = Integer.MIN_VALUE;
            Region cur = null;
            for (int gz = 0; gz < size; gz++) {
                int wz = startZ + gz * step;
                int rz = Math.floorDiv(wz, REGION_SIZE);
                int lz = wz - (rz << REGION_SHIFT);
                int rowOff = gz * size;
                for (int gx = 0; gx < size; gx++) {
                    int wx = startX + gx * step;
                    int rx = Math.floorDiv(wx, REGION_SIZE);
                    if (rx != lastRx || rz != lastRz) {
                        lastRx = rx;
                        lastRz = rz;
                        cur = lru.get(mapKey(layerKey, rx, rz));
                    }
                    int idx = rowOff + gx;
                    if (cur == null || cur.bmp.isRecycled()) {
                        outArgb[idx] = 0;
                        outHeight[idx] = HEIGHT_EMPTY;
                        continue;
                    }
                    int lx = wx - (rx << REGION_SHIFT);
                    short hv = cur.heights[(lz << REGION_SHIFT) + lx];
                    outHeight[idx] = hv;
                    if (hv == HEIGHT_EMPTY) {
                        outArgb[idx] = 0;
                    } else {
                        outArgb[idx] = cur.bmp.getPixel(lx, lz);
                        any = true;
                    }
                }
            }
        }
        return any;
    }

    /**
     * Stamps a north-up 128x128 1-block/px snapshot from `minimap.rs` into the persistent
     * 512x512 region cache. Runs strictly off the UI thread (`terrainExec`).
     */
    public boolean stampSnapshot(
            int originX, int originZ, int[] argb, short[] height, int dimCode, boolean cave) {
        if (argb == null || height == null || argb.length < TEX_SIZE * TEX_SIZE || height.length < TEX_SIZE * TEX_SIZE) {
            return false;
        }
        String layerKey = layerKeyFor(dimCode, cave);
        int minWx = originX + 1;
        int maxWx = originX + TEX_SIZE - 2;
        int minWz = originZ + 1;
        int maxWz = originZ + TEX_SIZE - 2;
        int rx0 = Math.floorDiv(minWx, REGION_SIZE);
        int rx1 = Math.floorDiv(maxWx, REGION_SIZE);
        int rz0 = Math.floorDiv(minWz, REGION_SIZE);
        int rz1 = Math.floorDiv(maxWz, REGION_SIZE);
        boolean anyChanged = false;

        for (int rz = rz0; rz <= rz1; rz++) {
            for (int rx = rx0; rx <= rx1; rx++) {
                Region reg = getOrLoadSync(layerKey, rx, rz);
                if (reg == null) continue;
                int regOriginX = rx << REGION_SHIFT;
                int regOriginZ = rz << REGION_SHIFT;
                int wx0 = Math.max(minWx, regOriginX);
                int wx1 = Math.min(maxWx, regOriginX + REGION_SIZE - 1);
                int wz0 = Math.max(minWz, regOriginZ);
                int wz1 = Math.min(maxWz, regOriginZ + REGION_SIZE - 1);
                int w = wx1 - wx0 + 1;
                int h = wz1 - wz0 + 1;
                if (w <= 0 || h <= 0) continue;
                int lx0 = wx0 - regOriginX;
                int lz0 = wz0 - regOriginZ;

                synchronized (lock) {
                    if (reg.bmp.isRecycled()) continue;
                    reg.bmp.getPixels(stampScratch, 0, w, lx0, lz0, w, h);
                    boolean changed = false;
                    for (int row = 0; row < h; row++) {
                        int wz = wz0 + row;
                        int srcRow = (wz - originZ) * TEX_SIZE;
                        int dstHRow = (lz0 + row) * REGION_SIZE + lx0;
                        int scratchRow = row * w;
                        for (int col = 0; col < w; col++) {
                            int wx = wx0 + col;
                            int sIdx = srcRow + (wx - originX);
                            short hv = height[sIdx];
                            if (hv == HEIGHT_EMPTY) continue;
                            int px = argb[sIdx];
                            if (((px >>> 24) & 0xFF) < 120) continue;
                            int pr = (px >>> 16) & 0xFF;
                            int pg = (px >>> 8) & 0xFF;
                            int pb = px & 0xFF;
                            if (isArtifactPurple(pr, pg, pb)) continue;
                            int hIdx = dstHRow + col;
                            int scIdx = scratchRow + col;
                            if (reg.heights[hIdx] != hv || stampScratch[scIdx] != px) {
                                stampScratch[scIdx] = px;
                                reg.heights[hIdx] = hv;
                                changed = true;
                            }
                        }
                    }
                    if (changed) {
                        reg.bmp.setPixels(stampScratch, 0, w, lx0, lz0, w, h);
                        reg.dirty = true;
                        reg.dirtyVersion++;
                        Bitmap staleIso = isoLru.remove(mapKey(layerKey, rx, rz));
                        if (staleIso != null && !staleIso.isRecycled()) staleIso.recycle();
                        anyChanged = true;
                        Set<Long> set = diskIndex.get(layerKey);
                        if (set == null) {
                            set = new HashSet<>();
                            diskIndex.put(layerKey, set);
                        }
                        if (set.add(packCoords(rx, rz))) {
                            recountLayerLocked(layerKey);
                        }
                    }
                }
            }
        }

        long now = System.currentTimeMillis();
        if (anyChanged && now - lastSaveCheckMs >= 10_000L) {
            lastSaveCheckMs = now;
            flushDirtyAsync();
        }
        return anyChanged;
    }

    /**
     * Draws all intersecting regions for the viewport onto `c` (safe to call on UI thread;
     * disk reads for uncached regions happen asynchronously via `ioExec`).
     */
    public void drawVisibleRegions(
            Canvas c,
            String layerKey,
            double camX,
            double camZ,
            float zoom,
            int viewW,
            int viewH,
            Paint bmpPaint,
            Runnable onAsyncLoaded) {
        ensureLayerIndexedAsync(layerKey);
        float halfW = (viewW / 2f) / zoom;
        float halfH = (viewH / 2f) / zoom;
        int rx0 = Math.floorDiv((int) Math.floor(camX - halfW), REGION_SIZE);
        int rx1 = Math.floorDiv((int) Math.ceil(camX + halfW), REGION_SIZE);
        int rz0 = Math.floorDiv((int) Math.floor(camZ - halfH), REGION_SIZE);
        int rz1 = Math.floorDiv((int) Math.ceil(camZ + halfH), REGION_SIZE);
        float cx = viewW / 2f;
        float cy = viewH / 2f;
        bmpPaint.setFilterBitmap(false);

        for (int rz = rz0; rz <= rz1; rz++) {
            for (int rx = rx0; rx <= rx1; rx++) {
                String k = mapKey(layerKey, rx, rz);
                Region reg;
                boolean shouldLoad = false;
                synchronized (lock) {
                    reg = lru.get(k);
                    if (reg != null && !reg.bmp.isRecycled()) {
                        float left = cx + (float) (((rx << REGION_SHIFT) - camX) * zoom);
                        float top = cy + (float) (((rz << REGION_SHIFT) - camZ) * zoom);
                        srcRect.set(0, 0, REGION_SIZE, REGION_SIZE);
                        dstRect.set(left, top, left + REGION_SIZE * zoom, top + REGION_SIZE * zoom);
                        c.drawBitmap(reg.bmp, srcRect, dstRect, bmpPaint);
                    } else {
                        Set<Long> idx = diskIndex.get(layerKey);
                        if (idx != null && idx.contains(packCoords(rx, rz)) && !loadingKeys.contains(k)) {
                            loadingKeys.add(k);
                            shouldLoad = true;
                        }
                    }
                }
                if (shouldLoad) {
                    final String lk = layerKey;
                    final int frx = rx;
                    final int frz = rz;
                    final String fk = k;
                    ioExec.execute(new Runnable() {
                        @Override public void run() {
                            try {
                                getOrLoadSync(lk, frx, frz);
                            } finally {
                                synchronized (lock) { loadingKeys.remove(fk); }
                            }
                            if (onAsyncLoaded != null) onAsyncLoaded.run();
                        }
                    });
                }
            }
        }
    }

    private Region getOrLoadSync(String layerKey, int rx, int rz) {
        String k = mapKey(layerKey, rx, rz);
        String sk;
        synchronized (lock) {
            Region existing = lru.get(k);
            if (existing != null && !existing.bmp.isRecycled()) return existing;
            sk = serverKey;
        }
        File file = new File(new File(new File(appCtx.getFilesDir(), "worldmap"), sk),
                layerKey + File.separator + "r." + rx + "." + rz + ".bin");
        Region loaded = readRegionFile(file, k, layerKey, rx, rz);
        if (loaded == null) {
            Bitmap bmp = Bitmap.createBitmap(REGION_SIZE, REGION_SIZE, Bitmap.Config.ARGB_8888);
            short[] hs = new short[REGION_LEN];
            java.util.Arrays.fill(hs, HEIGHT_EMPTY);
            loaded = new Region(k, layerKey, rx, rz, bmp, hs);
        }
        List<Region> evictedDirty = null;
        synchronized (lock) {
            if (!sk.equals(serverKey)) {
                if (!loaded.bmp.isRecycled()) loaded.bmp.recycle();
                return null;
            }
            Region raced = lru.get(k);
            if (raced != null && !raced.bmp.isRecycled()) {
                if (!loaded.bmp.isRecycled()) loaded.bmp.recycle();
                return raced;
            }
            evictedDirty = evictIfNeededLocked();
            lru.put(k, loaded);
            recountLayerLocked(layerKey);
        }
        // Compress & write evicted dirty region off-lock using reusable buffers (zero queue pileup).
        if (evictedDirty != null) {
            for (Region victim : evictedDirty) {
                writeRegionDirect(victim, sk);
                if (!victim.bmp.isRecycled()) victim.bmp.recycle();
            }
        }
        return loaded;
    }

    /**
     * Filters missing-texture magenta / unmapped lavender artifact colors while keeping
     * real water, ice, stone, grass, sand, and biome tints untouched.
     */
    private static boolean isArtifactPurple(int r, int g, int b) {
        return (r >= 200 && g <= 48 && b >= 200)
                || (r >= 150 && g <= 90 && b >= 195 && (b - g) >= 110 && (r - g) >= 70);
    }

    /** Evicts cached region/isometric bitmaps on Android memory pressure. */
    public void trimMemory(boolean aggressive) {
        List<Region> toFlush = null;
        String sk;
        int keepRegions = aggressive ? 0 : Math.min(2, maxCachedRegions);
        int keepIso = aggressive ? 0 : Math.min(1, maxCachedIsoTiles);
        synchronized (lock) {
            sk = serverKey;
            while (isoLru.size() > keepIso) {
                Iterator<Map.Entry<String, Bitmap>> it = isoLru.entrySet().iterator();
                if (!it.hasNext()) break;
                Bitmap old = it.next().getValue();
                it.remove();
                if (old != null && !old.isRecycled()) old.recycle();
            }
            while (lru.size() > keepRegions) {
                Iterator<Map.Entry<String, Region>> it = lru.entrySet().iterator();
                if (!it.hasNext()) break;
                Region victim = it.next().getValue();
                it.remove();
                if (victim.dirty && !victim.bmp.isRecycled()) {
                    if (toFlush == null) toFlush = new ArrayList<>(2);
                    toFlush.add(victim);
                } else if (!victim.bmp.isRecycled()) {
                    victim.bmp.recycle();
                }
            }
        }
        if (toFlush != null) {
            final List<Region> flushList = toFlush;
            final String fsk = sk;
            ioExec.execute(new Runnable() {
                @Override public void run() {
                    for (Region r : flushList) {
                        writeRegionDirect(r, fsk);
                        if (!r.bmp.isRecycled()) r.bmp.recycle();
                    }
                }
            });
        }
    }

    private List<Region> evictIfNeededLocked() {
        List<Region> evictedDirty = null;
        while (lru.size() >= maxCachedRegions) {
            Iterator<Map.Entry<String, Region>> it = lru.entrySet().iterator();
            if (!it.hasNext()) break;
            Region victim = it.next().getValue();
            it.remove();
            if (victim.dirty && !victim.bmp.isRecycled()) {
                if (evictedDirty == null) evictedDirty = new ArrayList<>(2);
                evictedDirty.add(victim);
            } else if (!victim.bmp.isRecycled()) {
                victim.bmp.recycle();
            }
        }
        return evictedDirty;
    }

    public void flushDirtyAsync() {
        // Coalesce all concurrent flush requests into at most ONE queued ioExec pass.
        if (!flushQueued.compareAndSet(false, true)) return;
        try {
            ioExec.execute(new Runnable() {
                @Override public void run() {
                    flushQueued.set(false);
                    drainDirtyRegionsDirect();
                }
            });
        } catch (Throwable ignored) {
            flushQueued.set(false);
        }
    }

    private void drainDirtyRegionsDirect() {
        List<String> keys = null;
        String sk;
        synchronized (lock) {
            sk = serverKey;
            for (Map.Entry<String, Region> e : lru.entrySet()) {
                Region r = e.getValue();
                if (r.dirty && !r.bmp.isRecycled()) {
                    if (keys == null) keys = new ArrayList<>(MAX_CACHED_REGIONS);
                    keys.add(e.getKey());
                }
            }
        }
        if (keys == null) return;
        for (String key : keys) {
            writeRegionByKeyDirect(key, sk);
        }
    }

    private void ensureWriteBuffersLocked() {
        if (writePixels == null) writePixels = new int[REGION_LEN];
        if (writeHeights == null) writeHeights = new short[REGION_LEN];
        if (writeRawBytes == null) writeRawBytes = new byte[RAW_BYTES_LEN];
        if (writeDeflateBuf == null) writeDeflateBuf = new byte[8192];
    }

    private byte[] compressFromWriteBuffersLocked(int rx, int rz) {
        try {
            int pos = 0;
            for (int i = 0; i < REGION_LEN; i++) {
                int px = writePixels[i];
                writeRawBytes[pos++] = (byte) (px >>> 24);
                writeRawBytes[pos++] = (byte) (px >>> 16);
                writeRawBytes[pos++] = (byte) (px >>> 8);
                writeRawBytes[pos++] = (byte) px;
            }
            for (int i = 0; i < REGION_LEN; i++) {
                short h = writeHeights[i];
                writeRawBytes[pos++] = (byte) (h >>> 8);
                writeRawBytes[pos++] = (byte) h;
            }
            Deflater def = new Deflater(Deflater.BEST_SPEED);
            def.setInput(writeRawBytes);
            def.finish();
            ByteArrayOutputStream bos = new ByteArrayOutputStream(Math.max(4096, RAW_BYTES_LEN / 10));
            while (!def.finished()) {
                int n = def.deflate(writeDeflateBuf);
                if (n > 0) bos.write(writeDeflateBuf, 0, n);
            }
            def.end();
            byte[] deflated = bos.toByteArray();
            ByteArrayOutputStream out = new ByteArrayOutputStream(17 + deflated.length);
            DataOutputStream dos = new DataOutputStream(out);
            dos.writeInt(FILE_MAGIC);
            dos.writeByte(FILE_VERSION);
            dos.writeInt(rx);
            dos.writeInt(rz);
            dos.writeInt(deflated.length);
            dos.write(deflated);
            dos.flush();
            return out.toByteArray();
        } catch (Throwable t) {
            Log.w(TAG, "compressFromWriteBuffers failed: " + t.getMessage());
            return null;
        }
    }

    private void writeRegionDirect(Region r, String sk) {
        if (r == null || r.bmp.isRecycled()) return;
        File dst = new File(new File(new File(appCtx.getFilesDir(), "worldmap"), sk),
                r.layerKey + File.separator + "r." + r.rx + "." + r.rz + ".bin");
        byte[] encoded;
        synchronized (ioWriteLock) {
            ensureWriteBuffersLocked();
            r.bmp.getPixels(writePixels, 0, REGION_SIZE, 0, 0, REGION_SIZE, REGION_SIZE);
            System.arraycopy(r.heights, 0, writeHeights, 0, REGION_LEN);
            encoded = compressFromWriteBuffersLocked(r.rx, r.rz);
        }
        if (encoded != null) writeAtomic(dst, encoded);
    }

    private void writeRegionByKeyDirect(String key, String sk) {
        Region r;
        long ver;
        File dst;
        byte[] encoded;
        // Lock order is strictly ioWriteLock -> lock everywhere to prevent deadlocks.
        synchronized (ioWriteLock) {
            ensureWriteBuffersLocked();
            synchronized (lock) {
                if (!sk.equals(serverKey)) return;
                r = lru.get(key);
                if (r == null || !r.dirty || r.bmp.isRecycled()) return;
                ver = r.dirtyVersion;
                r.bmp.getPixels(writePixels, 0, REGION_SIZE, 0, 0, REGION_SIZE, REGION_SIZE);
                System.arraycopy(r.heights, 0, writeHeights, 0, REGION_LEN);
                dst = new File(layerDirLocked(r.layerKey), "r." + r.rx + "." + r.rz + ".bin");
            }
            encoded = compressFromWriteBuffersLocked(r.rx, r.rz);
        }
        if (encoded != null && writeAtomic(dst, encoded)) {
            synchronized (lock) {
                if (r.dirtyVersion == ver) {
                    r.dirty = false;
                }
            }
        }
    }

    public void destroy() {
        List<Region> toFlush = null;
        String sk;
        synchronized (lock) {
            sk = serverKey;
            for (Region r : lru.values()) {
                if (r.dirty && !r.bmp.isRecycled()) {
                    if (toFlush == null) toFlush = new ArrayList<>(lru.size());
                    toFlush.add(r);
                } else if (!r.bmp.isRecycled()) {
                    r.bmp.recycle();
                }
            }
            lru.clear();
            for (Bitmap iso : isoLru.values()) {
                if (iso != null && !iso.isRecycled()) iso.recycle();
            }
            isoLru.clear();
        }
        if (toFlush != null) {
            for (Region r : toFlush) {
                writeRegionDirect(r, sk);
                if (!r.bmp.isRecycled()) r.bmp.recycle();
            }
        }
        try {
            ioExec.shutdown();
            ioExec.awaitTermination(250L, java.util.concurrent.TimeUnit.MILLISECONDS);
        } catch (Throwable ignored) {}
    }

    private static Region readRegionFile(File file, String key, String layerKey, int rx, int rz) {
        if (!file.isFile() || file.length() < 18L || file.length() > 8L * 1024L * 1024L) return null;
        try (DataInputStream dis = new DataInputStream(new BufferedInputStream(new FileInputStream(file), 16384))) {
            int magic = dis.readInt();
            int ver = dis.readUnsignedByte();
            int frx = dis.readInt();
            int frz = dis.readInt();
            int compLen = dis.readInt();
            if (magic != FILE_MAGIC || ver != FILE_VERSION || frx != rx || frz != rz
                    || compLen <= 0 || compLen > 4 * 1024 * 1024) {
                return null;
            }
            byte[] comp = new byte[compLen];
            dis.readFully(comp);
            Inflater inf = new Inflater();
            inf.setInput(comp);
            byte[] raw = new byte[RAW_BYTES_LEN];
            int total = 0;
            while (!inf.finished() && total < RAW_BYTES_LEN) {
                int n = inf.inflate(raw, total, RAW_BYTES_LEN - total);
                if (n <= 0) break;
                total += n;
            }
            inf.end();
            if (total != RAW_BYTES_LEN) return null;
            ByteBuffer bb = ByteBuffer.wrap(raw).order(ByteOrder.BIG_ENDIAN);
            int[] pixels = new int[REGION_LEN];
            for (int i = 0; i < REGION_LEN; i++) pixels[i] = bb.getInt();
            short[] heights = new short[REGION_LEN];
            for (int i = 0; i < REGION_LEN; i++) heights[i] = bb.getShort();
            Bitmap bmp = Bitmap.createBitmap(REGION_SIZE, REGION_SIZE, Bitmap.Config.ARGB_8888);
            bmp.setPixels(pixels, 0, REGION_SIZE, 0, 0, REGION_SIZE, REGION_SIZE);
            return new Region(key, layerKey, rx, rz, bmp, heights);
        } catch (Throwable t) {
            Log.w(TAG, "readRegionFile failed for " + file.getName() + ": " + t.getMessage());
            return null;
        }
    }

    private static boolean writeAtomic(File dst, byte[] bytes) {
        try {
            File parent = dst.getParentFile();
            if (parent != null && !parent.exists()) parent.mkdirs();
            File tmp = new File(dst.getParentFile(), dst.getName() + ".tmp");
            try (BufferedOutputStream bos = new BufferedOutputStream(new FileOutputStream(tmp), 16384)) {
                bos.write(bytes);
                bos.flush();
            }
            if (!tmp.renameTo(dst)) {
                try (BufferedOutputStream bos = new BufferedOutputStream(new FileOutputStream(dst), 16384)) {
                    bos.write(bytes);
                    bos.flush();
                }
                tmp.delete();
            }
            return true;
        } catch (Throwable t) {
            Log.w(TAG, "writeAtomic failed: " + t.getMessage());
            return false;
        }
    }

    // ---------- Multi-Waypoint Persistence (auto-migrates legacy single waypoint) ----------

    public List<Waypoint> loadWaypoints() {
        List<Waypoint> out = new ArrayList<>();
        SharedPreferences sp = appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        String key = "waypoints_v2_" + getServerKey();
        String raw = sp.getString(key, null);
        if (raw != null && !raw.isEmpty()) {
            try {
                JSONArray arr = new JSONArray(raw);
                for (int i = 0; i < arr.length(); i++) {
                    JSONObject o = arr.optJSONObject(i);
                    if (o == null) continue;
                    out.add(new Waypoint(
                            o.optString("id", "wp_" + i),
                            o.optString("name", "Waypoint"),
                            o.optDouble("x", 0.0),
                            o.optDouble("y", 64.0),
                            o.optDouble("z", 0.0),
                            o.optInt("dim", 0),
                            o.optInt("color", WP_COLORS[0]),
                            o.optBoolean("visible", true),
                            o.optBoolean("target", false)));
                }
                return out;
            } catch (Throwable ignored) {}
        }
        // Migrate legacy single waypoint once
        if (sp.getBoolean("wp_set", false)) {
            String nm = sp.getString("wp_name", "Home");
            double wx = Double.longBitsToDouble(sp.getLong("wp_x", 0L));
            double wz = Double.longBitsToDouble(sp.getLong("wp_z", 0L));
            out.add(new Waypoint("wp_legacy", nm, wx, 64.0, wz, 0, WP_COLORS[0], true, true));
            saveWaypoints(out);
        }
        return out;
    }

    public void saveWaypoints(List<Waypoint> list) {
        try {
            JSONArray arr = new JSONArray();
            for (Waypoint w : list) {
                JSONObject o = new JSONObject();
                o.put("id", w.id);
                o.put("name", w.name);
                o.put("x", w.x);
                o.put("y", w.y);
                o.put("z", w.z);
                o.put("dim", w.dimCode);
                o.put("color", w.color);
                o.put("visible", w.visible);
                o.put("target", w.isTarget);
                arr.put(o);
            }
            appCtx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                    .edit()
                    .putString("waypoints_v2_" + getServerKey(), arr.toString())
                    .apply();
        } catch (Throwable ignored) {}
    }
}
