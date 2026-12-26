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
    private static final int MAX_CACHED_REGIONS = 6;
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

    private static final class RawRegionSnapshot {
        final Region regionRef;
        final String layerKey;
        final int rx;
        final int rz;
        final long version;
        final int[] pixels;
        final short[] heights;
        final File dst;

        RawRegionSnapshot(Region regionRef, String layerKey, int rx, int rz, long version,
                          int[] pixels, short[] heights, File dst) {
            this.regionRef = regionRef;
            this.layerKey = layerKey;
            this.rx = rx;
            this.rz = rz;
            this.version = version;
            this.pixels = pixels;
            this.heights = heights;
            this.dst = dst;
        }
    }

    private final Context appCtx;
    private final Object lock = new Object();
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

    public FreedomWorldMapStore(Context ctx) {
        this.appCtx = ctx.getApplicationContext();
        this.srvPrefs = appCtx.getSharedPreferences("freedom_worldmap_server", Context.MODE_PRIVATE);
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
                            for (int i = 0; i < arr.length() && merged < 16; i++) {
                                JSONObject r = arr.optJSONObject(i);
                                if (r == null) continue;
                                int rx = r.optInt("rx", Integer.MIN_VALUE);
                                int rz = r.optInt("rz", Integer.MIN_VALUE);
                                String rev = r.optString("rev", "");
                                if (rx == Integer.MIN_VALUE || rz == Integer.MIN_VALUE || rev.isEmpty()) continue;
                                String rk = "srvrev_" + layerKey + "_" + rx + "_" + rz;
                                if (rev.equals(srvPrefs.getString(rk, ""))) continue;
                                String body = FreedomSecurityManager.apiGet(ctx,
                                        "/api/features/worldmap/region?dim=overworld&rx=" + rx + "&rz=" + rz, 8000);
                                if (body == null || body.isEmpty()) continue;
                                JSONObject t = new JSONObject(body);
                                if (!t.optBoolean("ok", false)) continue;
                                int size = t.optInt("size", 128);
                                byte[] pix = android.util.Base64.decode(t.optString("pixels", ""), android.util.Base64.DEFAULT);
                                byte[] hgt = android.util.Base64.decode(t.optString("heights", ""), android.util.Base64.DEFAULT);
                                if (size <= 0 || REGION_SIZE % size != 0 || pix.length < size * size * 2 || hgt.length < size * size) continue;
                                if (mergeServerTile(layerKey, rx, rz, size, pix, hgt)) {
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
                if (merged > 0 && onChanged != null) onChanged.run();
            }
        });
    }

    /**
     * Merges one downsampled server region tile into the 512x512 region cache.
     * Terrain already explored by the player (non-empty height) is kept as is.
     */
    private boolean mergeServerTile(String layerKey, int rx, int rz, int size, byte[] pix, byte[] hgt) {
        Region reg = getOrLoadSync(layerKey, rx, rz);
        if (reg == null) return false;
        int bpp = REGION_SIZE / size;
        int[] strip = new int[REGION_SIZE * bpp];
        boolean changed = false;
        synchronized (lock) {
            if (reg.bmp.isRecycled()) return false;
            for (int tz = 0; tz < size; tz++) {
                int lz = tz * bpp;
                reg.bmp.getPixels(strip, 0, REGION_SIZE, 0, lz, REGION_SIZE, bpp);
                boolean rowChanged = false;
                for (int tx = 0; tx < size; tx++) {
                    int idx = tz * size + tx;
                    int rgb565 = (pix[idx * 2] & 0xFF) | ((pix[idx * 2 + 1] & 0xFF) << 8);
                    int r = ((rgb565 >> 11) & 0x1F) * 255 / 31;
                    int g = ((rgb565 >> 5) & 0x3F) * 255 / 63;
                    int b = (rgb565 & 0x1F) * 255 / 31;
                    int argb = 0xFF000000 | (r << 16) | (g << 8) | b;
                    int hv = 64 + (int) hgt[idx];
                    if (hv < -64) hv = -64;
                    if (hv > 511) hv = 511;
                    int lx = tx * bpp;
                    for (int dz = 0; dz < bpp; dz++) {
                        int hRow = (lz + dz) * REGION_SIZE + lx;
                        int sRow = dz * REGION_SIZE + lx;
                        for (int dx = 0; dx < bpp; dx++) {
                            if (reg.heights[hRow + dx] != HEIGHT_EMPTY) continue;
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
                    reg.bmp.setPixels(strip, 0, REGION_SIZE, 0, lz, REGION_SIZE, bpp);
                }
            }
            if (changed) {
                reg.dirty = true;
                reg.dirtyVersion++;
                Set<Long> set = diskIndex.get(layerKey);
                if (set == null) {
                    set = new HashSet<>();
                    diskIndex.put(layerKey, set);
                }
                if (set.add(packCoords(rx, rz))) recountLayerLocked(layerKey);
            }
        }
        if (changed) {
            lastSaveCheckMs = 0L;
            flushDirtyAsync();
        }
        return true;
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
        synchronized (lock) {
            if (next.equals(serverKey)) return;
            flushDirtyLocked(true);
            for (Region r : lru.values()) {
                if (!r.bmp.isRecycled()) r.bmp.recycle();
            }
            lru.clear();
            diskIndex.clear();
            cachedRegionCounts.clear();
            indexedLayers.clear();
            loadingKeys.clear();
            serverKey = next;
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
        bmpPaint.setFilterBitmap(zoom < 1.0f);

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
            evictIfNeededLocked();
            lru.put(k, loaded);
            recountLayerLocked(layerKey);
            return loaded;
        }
    }

    private void evictIfNeededLocked() {
        while (lru.size() >= MAX_CACHED_REGIONS) {
            Iterator<Map.Entry<String, Region>> it = lru.entrySet().iterator();
            if (!it.hasNext()) break;
            Region victim = it.next().getValue();
            it.remove();
            if (victim.dirty && !victim.bmp.isRecycled()) {
                final RawRegionSnapshot snap = captureRawSnapshotLocked(victim);
                if (snap != null) {
                    ioExec.execute(new Runnable() {
                        @Override public void run() {
                            byte[] encoded = compressSnapshot(snap);
                            if (encoded != null) writeAtomic(snap.dst, encoded);
                        }
                    });
                }
            }
            if (!victim.bmp.isRecycled()) victim.bmp.recycle();
        }
    }

    public void flushDirtyAsync() {
        final List<RawRegionSnapshot> pending = new ArrayList<>();
        synchronized (lock) {
            for (Region r : lru.values()) {
                if (!r.dirty || r.bmp.isRecycled()) continue;
                RawRegionSnapshot snap = captureRawSnapshotLocked(r);
                if (snap != null) pending.add(snap);
            }
        }
        if (pending.isEmpty()) return;
        ioExec.execute(new Runnable() {
            @Override public void run() {
                for (RawRegionSnapshot snap : pending) {
                    byte[] encoded = compressSnapshot(snap);
                    if (encoded != null && writeAtomic(snap.dst, encoded)) {
                        synchronized (lock) {
                            if (snap.regionRef.dirtyVersion == snap.version) {
                                snap.regionRef.dirty = false;
                            }
                        }
                    }
                }
            }
        });
    }

    private void flushDirtyLocked(boolean sync) {
        final List<RawRegionSnapshot> pending = new ArrayList<>();
        for (Region r : lru.values()) {
            if (!r.dirty || r.bmp.isRecycled()) continue;
            RawRegionSnapshot snap = captureRawSnapshotLocked(r);
            if (snap != null) pending.add(snap);
        }
        if (pending.isEmpty()) return;
        if (sync) {
            for (RawRegionSnapshot snap : pending) {
                byte[] encoded = compressSnapshot(snap);
                if (encoded != null && writeAtomic(snap.dst, encoded) && snap.regionRef.dirtyVersion == snap.version) {
                    snap.regionRef.dirty = false;
                }
            }
        } else {
            ioExec.execute(new Runnable() {
                @Override public void run() {
                    for (RawRegionSnapshot snap : pending) {
                        byte[] encoded = compressSnapshot(snap);
                        if (encoded != null && writeAtomic(snap.dst, encoded)) {
                            synchronized (lock) {
                                if (snap.regionRef.dirtyVersion == snap.version) {
                                    snap.regionRef.dirty = false;
                                }
                            }
                        }
                    }
                }
            });
        }
    }

    public void destroy() {
        synchronized (lock) {
            flushDirtyLocked(false);
            for (Region r : lru.values()) {
                if (!r.bmp.isRecycled()) r.bmp.recycle();
            }
            lru.clear();
        }
        try {
            ioExec.shutdown();
            ioExec.awaitTermination(1500L, java.util.concurrent.TimeUnit.MILLISECONDS);
        } catch (Throwable ignored) {}
    }

    private RawRegionSnapshot captureRawSnapshotLocked(Region r) {
        try {
            int[] pixels = new int[REGION_LEN];
            r.bmp.getPixels(pixels, 0, REGION_SIZE, 0, 0, REGION_SIZE, REGION_SIZE);
            short[] heights = java.util.Arrays.copyOf(r.heights, r.heights.length);
            File dst = new File(layerDirLocked(r.layerKey), "r." + r.rx + "." + r.rz + ".bin");
            return new RawRegionSnapshot(r, r.layerKey, r.rx, r.rz, r.dirtyVersion, pixels, heights, dst);
        } catch (Throwable t) {
            Log.w(TAG, "captureRawSnapshot failed: " + t.getMessage());
            return null;
        }
    }

    private static byte[] compressSnapshot(RawRegionSnapshot snap) {
        try {
            ByteBuffer raw = ByteBuffer.allocate(RAW_BYTES_LEN).order(ByteOrder.BIG_ENDIAN);
            for (int px : snap.pixels) raw.putInt(px);
            for (short h : snap.heights) raw.putShort(h);
            byte[] rawBytes = raw.array();
            Deflater def = new Deflater(Deflater.BEST_SPEED);
            def.setInput(rawBytes);
            def.finish();
            ByteArrayOutputStream bos = new ByteArrayOutputStream(Math.max(4096, rawBytes.length / 8));
            byte[] buf = new byte[8192];
            while (!def.finished()) {
                int n = def.deflate(buf);
                if (n > 0) bos.write(buf, 0, n);
            }
            def.end();
            byte[] deflated = bos.toByteArray();
            ByteArrayOutputStream out = new ByteArrayOutputStream(17 + deflated.length);
            DataOutputStream dos = new DataOutputStream(out);
            dos.writeInt(FILE_MAGIC);
            dos.writeByte(FILE_VERSION);
            dos.writeInt(snap.rx);
            dos.writeInt(snap.rz);
            dos.writeInt(deflated.length);
            dos.write(deflated);
            dos.flush();
            return out.toByteArray();
        } catch (Throwable t) {
            Log.w(TAG, "compressSnapshot failed: " + t.getMessage());
            return null;
        }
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
