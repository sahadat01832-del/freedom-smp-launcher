package org.freedomsmp.client;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Handler;
import android.util.Base64;
import android.util.LruCache;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;
import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Floating Bar Skin Changer (30 bundled HD skins across 4 styles + custom .png upload + Classic/Slim toggle)
 * plus 100% Manual Event & Auto-Mod Pack sync helper (strictly OFF by default).
 */
public final class FreedomSkinsTab {
    public static final int REQ_PICK_SKIN = 4409;
    private static final String PREFS = "freedom_skins_events_prefs";
    private static final String KEY_SKIN_ID = "selected_skin_id";
    private static final String KEY_SKIN_MODEL = "selected_skin_model";
    private static final String KEY_EVENT_PACK_FILE = "active_event_pack_file";
    private static final String KEY_EVENT_PACK_KIND = "active_event_pack_kind";
    private static final String KEY_EVENT_PACK_ID = "active_event_pack_id";
    private static final int MAX_SKIN_BYTES = 64 * 1024;
    private static final ExecutorService SKIN_SYNC_EXEC = java.util.concurrent.Executors.newSingleThreadExecutor(new java.util.concurrent.ThreadFactory() {
        @Override public Thread newThread(Runnable r) {
            Thread t = new Thread(r, "freedom-skin-sync");
            t.setPriority(Thread.MIN_PRIORITY);
            t.setDaemon(true);
            return t;
        }
    });
    private static final java.util.Map<String, String> REMOTE_SKIN_SHAS = new java.util.concurrent.ConcurrentHashMap<>();
    private static volatile long lastRemoteSkinPollMs = 0L;

    private static final int COL_CARD = 0xFF0F1724;
    private static final int COL_CARD_SEL = 0xFF172A3C;
    private static final int COL_BORDER = 0xFF1E3048;
    private static final int COL_GOLD = 0xFF2DD4BF;
    private static final int COL_GOLD_BRIGHT = 0xFF5EEAD4;
    private static final int COL_CYAN = 0xFF60A5FA;
    private static final int COL_EMERALD = 0xFF34D399;
    private static final int COL_TEXT = 0xFFF8FAFC;
    private static final int COL_MUTED = 0xFF94A3B8;

    private static final String[] GROUPS = {
        "All", "PvP / Tryhard", "Knight / Fantasy", "Anime / Cyber", "Classic / Aesthetic", "Custom"
    };

    private static final String[][] BUNDLED_SKINS = {
        {"pvp_obsidian.png", "Obsidian", "PvP / Tryhard"},
        {"pvp_phantom.png", "Phantom", "PvP / Tryhard"},
        {"pvp_crimson_ace.png", "Crimson Ace", "PvP / Tryhard"},
        {"pvp_neon_strike.png", "Neon Strike", "PvP / Tryhard"},
        {"pvp_frost_blade.png", "Frost Blade", "PvP / Tryhard"},
        {"pvp_shadow_fox.png", "Shadow Fox", "PvP / Tryhard"},
        {"shadow_assassin.png", "Assassin", "PvP / Tryhard"},
        {"knight_paladin.png", "Paladin", "Knight / Fantasy"},
        {"knight_dragon.png", "Dragon", "Knight / Fantasy"},
        {"knight_emerald.png", "Emerald", "Knight / Fantasy"},
        {"knight_royal.png", "Royal", "Knight / Fantasy"},
        {"knight_frost.png", "Frost Guard", "Knight / Fantasy"},
        {"knight_valkyrie.png", "Valkyrie", "Knight / Fantasy"},
        {"freedom_knight.png", "Freedom", "Knight / Fantasy"},
        {"golden_warrior.png", "Gold Warrior", "Knight / Fantasy"},
        {"cyber_nova.png", "Nova", "Anime / Cyber"},
        {"cyber_katana.png", "Katana", "Anime / Cyber"},
        {"cyber_sakura.png", "Sakura", "Anime / Cyber"},
        {"cyber_glitch.png", "Glitch", "Anime / Cyber"},
        {"cyber_volt.png", "Volt", "Anime / Cyber"},
        {"cyber_ronin.png", "Ronin", "Anime / Cyber"},
        {"cyber_ranger.png", "Ranger", "Anime / Cyber"},
        {"classic_sunset.png", "Sunset", "Classic / Aesthetic"},
        {"classic_forest.png", "Forest", "Classic / Aesthetic"},
        {"classic_ocean.png", "Ocean", "Classic / Aesthetic"},
        {"classic_coffee.png", "Coffee", "Classic / Aesthetic"},
        {"classic_cloud.png", "Cloud", "Classic / Aesthetic"},
        {"classic_miner.png", "Miner", "Classic / Aesthetic"},
        {"classic_explorer.png", "Explorer", "Classic / Aesthetic"},
        {"emerald_builder.png", "Builder", "Classic / Aesthetic"},
    };

    private static String activeGroup = "All";
    private static final LruCache<String, Bitmap> FACE_CACHE = new LruCache<String, Bitmap>(24) {
        @Override protected int sizeOf(String key, Bitmap value) { return 1; }
    };

    private FreedomSkinsTab() {}

    private static SharedPreferences prefs(Context ctx) {
        return ctx.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    public static String getSelectedModel(Context ctx) {
        String m = prefs(ctx).getString(KEY_SKIN_MODEL, "classic");
        return "slim".equalsIgnoreCase(m) ? "slim" : "classic";
    }

    public static String getSelectedSkinId(Context ctx) {
        return prefs(ctx).getString(KEY_SKIN_ID, "freedom_knight.png");
    }

    public static void renderSkinsTab(
            final Activity activity,
            final LinearLayout container,
            final String username,
            final ExecutorService exec,
            final Handler ui,
            final Runnable onRerender) {
        container.removeAllViews();
        final String curModel = getSelectedModel(activity);
        final String curId = getSelectedSkinId(activity);

        // Achievements & Permanent Custom Level (Lv. 1–100) compact card
        renderAchievementsCard(activity, container, username, exec, ui);

        // Header: + Add Skin | Classic / Slim toggle
        LinearLayout top = makeRow(activity, 2);
        top.addView(makePillBtn(activity, "+ Add Skin (.png)", COL_GOLD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                try {
                    Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                    i.addCategory(Intent.CATEGORY_OPENABLE);
                    i.setType("image/png");
                    activity.startActivityForResult(i, REQ_PICK_SKIN);
                } catch (Throwable t) {
                    Toast.makeText(activity, "File picker unavailable", Toast.LENGTH_SHORT).show();
                }
            }
        }), weightLp(activity, 1.2f));
        final boolean isSlim = "slim".equals(curModel);
        top.addView(makePillBtn(activity, isSlim ? "Model: Slim (Alex)" : "Model: Classic (Steve)", COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                String next = isSlim ? "classic" : "slim";
                prefs(activity).edit().putString(KEY_SKIN_MODEL, next).apply();
                syncSelectedSkinAsync(activity, username, curId, next, exec, ui);
                onRerender.run();
            }
        }), weightLp(activity, 1f));
        container.addView(top);

        // ---- 3D Avatars (.glb) section: Auto-LOD badge + model pills + Clear ----
        syncRemoteSkinsAsync(activity, username);
        int mq = FreedomGraphicsProbe.getModelsQualityPref(activity);
        String lodText = mq == 4 ? "OFF" : (mq == 1 ? "LOW" : mq == 2 ? "MED" : mq == 3 ? "HIGH" : "AUTO");
        TextView glbLabel = new TextView(activity);
        glbLabel.setText("3D Avatars (.glb) \u00b7 LOD: " + lodText);
        glbLabel.setTextColor(COL_GOLD);
        glbLabel.setTypeface(Typeface.DEFAULT_BOLD);
        glbLabel.setTextSize(10.5f);
        glbLabel.setPadding(0, dp(activity, 6), 0, dp(activity, 2));
        container.addView(glbLabel);
        LinearLayout glbRow = makeRow(activity, 2);
        for (int gi = 0; gi < GLB_MODEL_IDS.length; gi++) {
            final String gid = GLB_MODEL_IDS[gi];
            glbRow.addView(makeSmallBtn(activity, GLB_MODEL_NAMES[gi], COL_CARD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    syncModel3dAsync(activity, username, gid, exec, ui);
                    Toast.makeText(activity, "3D avatar set: " + gid, Toast.LENGTH_SHORT).show();
                }
            }));
        }
        glbRow.addView(makeSmallBtn(activity, "Clear 3D", COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                syncModel3dAsync(activity, username, "", exec, ui);
                Toast.makeText(activity, "3D avatar cleared (2D skin restored)", Toast.LENGTH_SHORT).show();
            }
        }));
        container.addView(glbRow);

        // Style Filter Chips
        HorizontalScrollView gScroll = new HorizontalScrollView(activity);
        gScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout gRow = new LinearLayout(activity);
        gRow.setOrientation(LinearLayout.HORIZONTAL);
        for (final String g : GROUPS) {
            boolean sel = g.equals(activeGroup);
            Button chip = makeSmallBtn(activity, g, sel ? COL_GOLD : COL_CARD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    activeGroup = g;
                    onRerender.run();
                }
            });
            gRow.addView(chip);
        }
        gScroll.addView(gRow);
        container.addView(gScroll, fullLp(activity, 4));

        // Gather matching skins (bundled + custom imported)
        List<String[]> list = new ArrayList<>();
        File customDir = new File(activity.getFilesDir(), "custom_skins");
        if (("All".equals(activeGroup) || "Custom".equals(activeGroup)) && customDir.isDirectory()) {
            File[] files = customDir.listFiles();
            if (files != null) {
                for (File f : files) {
                    if (f.getName().toLowerCase(Locale.ROOT).endsWith(".png")) {
                        list.add(new String[]{"custom:" + f.getName(), f.getName().replace(".png", ""), "Custom"});
                    }
                }
            }
        }
        if (!"Custom".equals(activeGroup)) {
            for (String[] row : BUNDLED_SKINS) {
                if ("All".equals(activeGroup) || row[2].equals(activeGroup)) list.add(row);
            }
        }

        // 4-Column Skin Grid with clean rounded Obsidian-Glass avatar frames
        for (int i = 0; i < list.size(); i += 4) {
            LinearLayout grid = makeRow(activity, 4);
            for (int col = 0; col < 4; col++) {
                if (i + col < list.size()) {
                    final String[] sk = list.get(i + col);
                    final String skinId = sk[0];
                    final String label = sk[1];
                    final boolean sel = skinId.equals(curId);
                    LinearLayout card = new LinearLayout(activity);
                    card.setOrientation(LinearLayout.VERTICAL);
                    card.setGravity(Gravity.CENTER_HORIZONTAL);
                    card.setPadding(dp(activity, 5), dp(activity, 6), dp(activity, 5), dp(activity, 6));
                    card.setBackground(FreedomGlassKit.cardBg(activity, sel));

                    ImageView face = new ImageView(activity);
                    final Context appCtx = activity.getApplicationContext();
                    Bitmap cachedFace = FACE_CACHE.get(skinId);
                    if (cachedFace != null) {
                        face.setImageBitmap(cachedFace);
                    } else if (dev.horizon.android.HorizonActivity.phase4Flag("FREEDOM_UI_ZERO_BLOCK", true)) {
                        face.setTag(skinId);
                        final ImageView faceView = face;
                        try {
                            exec.execute(new Runnable() {
                                @Override public void run() {
                                    final Bitmap bmp = loadFacePreview(appCtx, skinId);
                                    if (bmp != null) {
                                        ui.post(new Runnable() {
                                            @Override public void run() {
                                                if (skinId.equals(faceView.getTag())) {
                                                    faceView.setImageBitmap(bmp);
                                                }
                                            }
                                        });
                                    }
                                }
                            });
                        } catch (Throwable ignored) {}
                    } else {
                        Bitmap bmp = loadFacePreview(activity, skinId);
                        if (bmp != null) face.setImageBitmap(bmp);
                    }
                    face.setScaleType(ImageView.ScaleType.FIT_CENTER);
                    card.addView(face, new LinearLayout.LayoutParams(dp(activity, 32), dp(activity, 32)));

                    TextView nm = new TextView(activity);
                    nm.setText(label);
                    nm.setTextColor(sel ? FreedomGlassKit.GOLD_BRIGHT : FreedomGlassKit.TEXT);
                    nm.setTextSize(8.8f);
                    nm.setTypeface(Typeface.DEFAULT_BOLD);
                    nm.setSingleLine(true);
                    nm.setPadding(0, dp(activity, 3), 0, 0);
                    card.addView(nm);

                    card.setOnClickListener(new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            prefs(activity).edit().putString(KEY_SKIN_ID, skinId).apply();
                            syncSelectedSkinAsync(activity, username, skinId, curModel, exec, ui);
                            FreedomGlassKit.showToast(activity, "Skin applied: " + label, FreedomGlassKit.GOLD);
                            onRerender.run();
                        }
                    });
                    grid.addView(card, weightLp(activity, 1f));
                } else {
                    grid.addView(new View(activity), weightLp(activity, 1f));
                }
            }
            container.addView(grid);
        }
    }

    public static void handlePickedSkinUri(
            final Activity activity,
            final Uri uri,
            final String username,
            final ExecutorService exec,
            final Handler ui) {
        if (uri == null || activity == null) return;
        final Context appCtx = activity.getApplicationContext();
        SKIN_SYNC_EXEC.execute(new Runnable() {
            @Override public void run() {
                try (InputStream is = appCtx.getContentResolver().openInputStream(uri)) {
                    if (is == null) {
                        ui.post(() -> Toast.makeText(appCtx, "Could not open skin file", Toast.LENGTH_SHORT).show());
                        return;
                    }
                    byte[] bytes = readBytesBounded(is, MAX_SKIN_BYTES);
                    if (bytes == null || bytes.length < 24 || bytes[0] != (byte) 0x89 || bytes[1] != 0x50) {
                        ui.post(() -> Toast.makeText(appCtx, "Invalid PNG skin (max 64KB)", Toast.LENGTH_SHORT).show());
                        return;
                    }
                    Bitmap bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
                    if (bmp == null || bmp.getWidth() != 64 || (bmp.getHeight() != 64 && bmp.getHeight() != 32)) {
                        if (bmp != null) bmp.recycle();
                        ui.post(() -> Toast.makeText(appCtx, "Skin must be 64×64 or 64×32 PNG", Toast.LENGTH_SHORT).show());
                        return;
                    }
                    bmp.recycle();
                    File dir = new File(appCtx.getFilesDir(), "custom_skins");
                    if (!dir.exists()) dir.mkdirs();
                    String fname = "custom_" + (System.currentTimeMillis() / 1000L) + ".png";
                    File target = new File(dir, fname);
                    File tmp = new File(dir, fname + ".tmp");
                    try (FileOutputStream fos = new FileOutputStream(tmp)) {
                        fos.write(bytes);
                        fos.flush();
                    }
                    if (!tmp.renameTo(target)) {
                        try (FileOutputStream fos = new FileOutputStream(target)) {
                            fos.write(bytes);
                            fos.flush();
                        }
                        tmp.delete();
                    }
                    String skinId = "custom:" + fname;
                    prefs(appCtx).edit().putString(KEY_SKIN_ID, skinId).apply();
                    syncSelectedSkinAsync(appCtx, username, skinId, getSelectedModel(appCtx), exec, ui);
                    ui.post(() -> Toast.makeText(appCtx, "Custom skin applied!", Toast.LENGTH_SHORT).show());
                } catch (Throwable t) {
                    ui.post(() -> Toast.makeText(appCtx, "Failed to import skin", Toast.LENGTH_SHORT).show());
                }
            }
        });
    }

    private static Bitmap loadFacePreview(Context ctx, String skinId) {
        Bitmap cached = FACE_CACHE.get(skinId);
        if (cached != null) return cached;
        try {
            byte[] bytes = loadSkinBytes(ctx, skinId);
            if (bytes == null) return null;
            BitmapFactory.Options opts = new BitmapFactory.Options();
            opts.inPreferredConfig = Bitmap.Config.ARGB_8888;
            opts.inScaled = false;
            Bitmap full = BitmapFactory.decodeByteArray(bytes, 0, bytes.length, opts);
            if (full == null || full.getWidth() < 16 || full.getHeight() < 16) return null;
            Bitmap composed = Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888);
            android.graphics.Canvas c = new android.graphics.Canvas(composed);
            // Draw base face (8,8,8,8) then composite outer hat/helm/crown/visor layer (40,8,8,8)
            c.drawBitmap(full, new android.graphics.Rect(8, 8, 16, 16), new android.graphics.Rect(0, 0, 8, 8), null);
            if (full.getWidth() >= 48 && full.getHeight() >= 16) {
                c.drawBitmap(full, new android.graphics.Rect(40, 8, 48, 16), new android.graphics.Rect(0, 0, 8, 8), null);
            }
            full.recycle();
            Bitmap scaled = Bitmap.createScaledBitmap(composed, 64, 64, false);
            composed.recycle();
            Bitmap compact = scaled.copy(Bitmap.Config.RGB_565, false);
            if (compact != null) {
                scaled.recycle();
                FACE_CACHE.put(skinId, compact);
                return compact;
            }
            FACE_CACHE.put(skinId, scaled);
            return scaled;
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static byte[] loadSkinBytes(Context ctx, String skinId) {
        try {
            if (skinId == null || skinId.isEmpty()) return null;
            if (skinId.startsWith("custom:")) {
                String rawName = skinId.substring("custom:".length());
                if (rawName.contains("..") || rawName.contains("/") || rawName.contains("\\")
                        || !rawName.toLowerCase(Locale.ROOT).endsWith(".png")) {
                    return null;
                }
                File customDir = new File(ctx.getFilesDir(), "custom_skins");
                File f = new File(customDir, rawName);
                if (!f.getCanonicalPath().startsWith(customDir.getCanonicalPath() + File.separator)) {
                    return null;
                }
                if (f.isFile()) {
                    try (FileInputStream fis = new FileInputStream(f)) {
                        return readBytesBounded(fis, MAX_SKIN_BYTES);
                    }
                }
                return null;
            }
            if (skinId.contains("..") || skinId.contains("/") || skinId.contains("\\")) {
                return null;
            }
            try (InputStream is = ctx.getAssets().open("starter_skins/" + skinId)) {
                return readBytesBounded(is, MAX_SKIN_BYTES);
            }
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static void syncSelectedSkinAsync(
            final Context ctx, final String username, final String skinId, final String model,
            ExecutorService exec, final Handler ui) {
        final Context appCtx = ctx.getApplicationContext();
        SKIN_SYNC_EXEC.execute(new Runnable() {
            @Override public void run() {
                byte[] bytes = loadSkinBytes(appCtx, skinId);
                if (bytes == null) return;
                // Write locally so Horizon's official appearance loader (`horizon-appearance.json`)
                // AND `horizon_skin/active_skin.png` apply the selected skin offline too.
                try {
                    File localDir = new File(appCtx.getFilesDir(), "horizon_skin");
                    if (!localDir.exists()) localDir.mkdirs();
                    File skinFile = new File(localDir, "active_skin.png");
                    File tmpSkin = new File(localDir, "active_skin.png.tmp");
                    try (FileOutputStream fos = new FileOutputStream(tmpSkin)) {
                        fos.write(bytes);
                        fos.flush();
                    }
                    if (!tmpSkin.renameTo(skinFile)) {
                        try (FileOutputStream fos = new FileOutputStream(skinFile)) {
                            fos.write(bytes);
                            fos.flush();
                        }
                        tmpSkin.delete();
                    }
                    try (FileOutputStream mfos = new FileOutputStream(new File(localDir, "active_skin_model.txt"))) {
                        mfos.write((model != null ? model : "classic").getBytes(StandardCharsets.UTF_8));
                        mfos.flush();
                    }
                    JSONObject app = new JSONObject();
                    app.put("schema", 1);
                    app.put("skin", skinFile.getAbsolutePath());
                    app.put("slim", "slim".equalsIgnoreCase(model));
                    app.put("hide_cape", false);
                    File jsonFile = new File(appCtx.getFilesDir(), "horizon-appearance.json");
                    File tmpJson = new File(appCtx.getFilesDir(), "horizon-appearance.json.tmp");
                    try (FileOutputStream afos = new FileOutputStream(tmpJson)) {
                        afos.write(app.toString().getBytes(StandardCharsets.UTF_8));
                        afos.flush();
                    }
                    if (!tmpJson.renameTo(jsonFile)) {
                        try (FileOutputStream afos = new FileOutputStream(jsonFile)) {
                            afos.write(app.toString().getBytes(StandardCharsets.UTF_8));
                            afos.flush();
                        }
                        tmpJson.delete();
                    }
                    // Live reload directly into the running Rust atlas without restarting!
                    boolean reloaded = dev.horizon.android.HorizonActivity.reloadLocalAppearance(appCtx);
                    android.util.Log.d("FreedomSkins", "Local skin reload live=" + reloaded);
                } catch (Throwable t) {
                    android.util.Log.w("FreedomSkins", "Local skin write failed", t);
                }
                if (username == null || username.trim().isEmpty()) return;
                try {
                    JSONObject body = new JSONObject();
                    body.put("username", username.trim());
                    body.put("device_hash", FreedomSecurityManager.computeDeviceHash(appCtx));
                    String tok = FreedomSecurityManager.getSessionToken(appCtx);
                    if (!tok.isEmpty()) body.put("session_token", tok);
                    body.put("model", model);
                    body.put("skin_id", skinId);
                    body.put("png_b64", Base64.encodeToString(bytes, Base64.NO_WRAP));
                    String res = FreedomSecurityManager.apiPost(appCtx, "/api/features/skin/set", body, 8000);
                    if (res == null) {
                        android.util.Log.d("FreedomSkins", "Skin cloud sync skipped/offline (applied locally)");
                    }
                } catch (Throwable ignored) {}
            }
        });
    }

    private static final String[] GLB_MODEL_IDS = {"chisa", "zhongli", "2b", "purple_night_npc"};
    private static final String[] GLB_MODEL_NAMES = {"Chisa", "Zhongli", "2B", "Purple Night"};

    /**
     * Syncs the local 3D `.glb` model id (`""` clears). The server writes `models_db.json`
     * and automatically applies the paired 2D fallback skin for non-Freedom launchers.
     */
    public static void syncModel3dAsync(final Context ctx, final String username, final String modelId,
                                        final ExecutorService exec, final Handler ui) {
        final Context appCtx = ctx.getApplicationContext();
        final String uname = username != null ? username.trim() : "";
        final String mid = modelId != null ? modelId.trim() : "";
        dev.horizon.android.HorizonActivity.setLocalModel3dFromJava(mid);
        SKIN_SYNC_EXEC.execute(new Runnable() {
            @Override public void run() {
                try {
                    if (uname.isEmpty()) return;
                    JSONObject body = new JSONObject();
                    body.put("username", uname);
                    body.put("device_hash", FreedomSecurityManager.computeDeviceHash(appCtx));
                    String tok = FreedomSecurityManager.getSessionToken(appCtx);
                    if (!tok.isEmpty()) body.put("session_token", tok);
                    body.put("model_id", mid);
                    FreedomSecurityManager.apiPost(appCtx, "/api/features/model/set", body, 8000);
                } catch (Throwable ignored) {}
            }
        });
    }

    /**
     * Fetches skins of online players from the Freedom SMP relay (`OP_API_PROXY`) and registers
     * changed PNGs directly into the Rust renderer atlas so everyone sees each other's skins live.
     */
    public static void syncRemoteSkinsAsync(final Context ctx, final String selfUsername) {
        long now = System.currentTimeMillis();
        if (now - lastRemoteSkinPollMs < 15_000L) return;
        lastRemoteSkinPollMs = now;
        final Context appCtx = ctx.getApplicationContext();
        final String selfKey = selfUsername != null ? selfUsername.trim().toLowerCase(Locale.ROOT) : "";
        if (selfUsername != null && !selfUsername.trim().isEmpty()) {
            dev.horizon.android.HorizonActivity.setLocalUsernameFromJava(selfUsername.trim());
        }
        SKIN_SYNC_EXEC.execute(new Runnable() {
            @Override public void run() {
                try {
                    String modelsRaw = FreedomSecurityManager.apiGet(appCtx, "/api/features/models/list", 6000);
                    if (modelsRaw != null && !modelsRaw.isEmpty()) {
                        dev.horizon.android.HorizonActivity.setRemoteModelsFromJava(modelsRaw);
                    }
                } catch (Throwable ignored) {}
                try {
                    String raw = FreedomSecurityManager.apiGet(appCtx, "/api/features/skins/list?online_only=1", 6000);
                    if (raw == null || raw.isEmpty()) return;
                    JSONObject o = new JSONObject(raw);
                    if (!o.optBoolean("ok", false)) return;
                    JSONArray arr = o.optJSONArray("skins");
                    if (arr == null) return;
                    int fetched = 0;
                    for (int i = 0; i < arr.length() && fetched < 12; i++) {
                        JSONObject item = arr.optJSONObject(i);
                        if (item == null) continue;
                        String uname = item.optString("username", "").trim();
                        if (uname.isEmpty()) continue;
                        String key = uname.toLowerCase(Locale.ROOT);
                        if (key.equals(selfKey)) continue;
                        String sha = item.optString("sha256", "").trim();
                        String prevSha = REMOTE_SKIN_SHAS.get(key);
                        if (!sha.isEmpty() && sha.equals(prevSha)) continue;
                        String enc = URLEncoder.encode(uname, "UTF-8");
                        String detail = FreedomSecurityManager.apiGet(appCtx, "/api/features/skin/get?username=" + enc, 6000);
                        if (detail == null || detail.isEmpty()) continue;
                        JSONObject d = new JSONObject(detail);
                        if (!d.optBoolean("ok", false)) continue;
                        String pngB64 = d.optString("png_b64", "");
                        if (pngB64.isEmpty()) continue;
                        byte[] pngBytes = Base64.decode(pngB64, Base64.DEFAULT);
                        boolean slim = "slim".equalsIgnoreCase(d.optString("model", "classic"));
                        if (dev.horizon.android.HorizonActivity.registerRemoteSkin(uname, pngBytes, slim)) {
                            if (!sha.isEmpty()) REMOTE_SKIN_SHAS.put(key, sha);
                            fetched++;
                        }
                    }
                } catch (Throwable ignored) {}
            }
        });
    }

    /**
     * Checks 100% Manual Event status on launch (strictly OFF by default).
     * If admin turned an event OFF, cleanly removes any previously auto-installed event pack.
     */
    public static void syncManualEventAsync(final Context ctx) {
        final Context appCtx = ctx.getApplicationContext();
        new Thread(new Runnable() {
            @Override public void run() {
                try {
                    String raw = FreedomSecurityManager.apiGet(appCtx, "/api/features/event/active", 5000);
                    if (raw == null || raw.isEmpty()) return;
                    JSONObject obj = new JSONObject(raw);
                    boolean active = obj.optBoolean("active", false);
                    SharedPreferences sp = prefs(appCtx);
                    if (!active) {
                        String oldFile = sp.getString(KEY_EVENT_PACK_FILE, "");
                        String oldKind = sp.getString(KEY_EVENT_PACK_KIND, "resourcepack");
                        if (!oldFile.isEmpty()) {
                            File sub = "hmod".equalsIgnoreCase(oldKind) ? new File(appCtx.getFilesDir(), "horizon-mods")
                                    : new File(appCtx.getFilesDir(), "resourcepacks");
                            File target = new File(sub, oldFile);
                            if (target.isFile()) target.delete();
                            if ("hmod".equalsIgnoreCase(oldKind)) {
                                updateHorizonModsTxt(appCtx, oldFile, false);
                            } else {
                                updateOptionsResourcePacks(appCtx, oldFile, false);
                            }
                            sp.edit().remove(KEY_EVENT_PACK_FILE).remove(KEY_EVENT_PACK_ID).apply();
                        }
                        return;
                    }
                    String id = obj.optString("id", "").trim();
                    String url = obj.optString("pack_url", "").trim();
                    String sha = obj.optString("pack_sha256", "").trim().toLowerCase(Locale.ROOT);
                    String kind = obj.optString("kind", "resourcepack").trim();
                    if (id.isEmpty() || !url.startsWith("https://") || sha.length() != 64) return;
                    if (id.equals(sp.getString(KEY_EVENT_PACK_ID, ""))) return;
                    String fname = "freedom_event_" + id.replaceAll("[^A-Za-z0-9_-]", "_")
                            + ("hmod".equalsIgnoreCase(kind) ? ".hmod" : ".zip");
                    File sub = "hmod".equalsIgnoreCase(kind) ? new File(appCtx.getFilesDir(), "horizon-mods")
                            : new File(appCtx.getFilesDir(), "resourcepacks");
                    if (!sub.exists()) sub.mkdirs();
                    File tmp = new File(sub, fname + ".part");
                    File out = new File(sub, fname);
                    if (downloadAndVerifySha256(url, tmp, sha) && tmp.renameTo(out)) {
                        if ("hmod".equalsIgnoreCase(kind)) {
                            updateHorizonModsTxt(appCtx, fname, true);
                        } else {
                            updateOptionsResourcePacks(appCtx, fname, true);
                        }
                        sp.edit().putString(KEY_EVENT_PACK_FILE, fname)
                                .putString(KEY_EVENT_PACK_KIND, kind)
                                .putString(KEY_EVENT_PACK_ID, id).apply();
                    } else if (tmp.exists()) {
                        tmp.delete();
                    }
                } catch (Throwable ignored) {}
            }
        }, "freedom-event-sync").start();
    }

    private static boolean downloadAndVerifySha256(String urlStr, File dst, String expectedSha) {
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) new URL(urlStr).openConnection();
            c.setConnectTimeout(5000);
            c.setReadTimeout(15000);
            if (c.getResponseCode() < 200 || c.getResponseCode() >= 300) return false;
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            try (InputStream is = c.getInputStream(); FileOutputStream fos = new FileOutputStream(dst)) {
                byte[] buf = new byte[16384];
                int n;
                long total = 0L;
                while ((n = is.read(buf)) > 0) {
                    total += n;
                    if (total > 24L * 1024L * 1024L) return false; // 24 MB safety cap
                    md.update(buf, 0, n);
                    fos.write(buf, 0, n);
                }
                fos.flush();
            }
            byte[] dig = md.digest();
            StringBuilder sb = new StringBuilder(dig.length * 2);
            for (byte b : dig) sb.append(String.format("%02x", b & 0xff));
            return expectedSha.equals(sb.toString());
        } catch (Throwable ignored) {
            return false;
        } finally {
            if (c != null) c.disconnect();
        }
    }

    private static byte[] readBytesBounded(InputStream is, int max) throws Exception {
        ByteArrayOutputStream bos = new ByteArrayOutputStream();
        byte[] buf = new byte[4096];
        int n;
        while ((n = is.read(buf)) > 0) {
            if (bos.size() + n > max) return null;
            bos.write(buf, 0, n);
        }
        return bos.toByteArray();
    }

    private static void renderAchievementsCard(
            final Activity activity,
            LinearLayout container,
            final String username,
            ExecutorService exec,
            final Handler ui) {
        final LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(activity, 9), dp(activity, 7), dp(activity, 9), dp(activity, 7));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(COL_CARD);
        bg.setCornerRadius(dp(activity, 10));
        bg.setStroke(dp(activity, 1), 0x662DD4BF);
        card.setBackground(bg);

        final TextView title = new TextView(activity);
        title.setText("🏆 ACHIEVEMENT LEVEL");
        title.setTextColor(COL_GOLD_BRIGHT);
        title.setTextSize(10.5f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        card.addView(title);

        final TextView sub = new TextView(activity);
        sub.setText(username == null || username.trim().isEmpty()
                ? "Sign in on Freedom SMP to track permanent Lv. 1–100."
                : "Loading profile...");
        sub.setTextColor(COL_MUTED);
        sub.setTextSize(9.5f);
        card.addView(sub);

        final View barTrack = new View(activity);
        final View barFill = new View(activity);
        GradientDrawable trBg = new GradientDrawable();
        trBg.setColor(0xFF1E3048);
        trBg.setCornerRadius(dp(activity, 3));
        barTrack.setBackground(trBg);
        GradientDrawable fiBg = new GradientDrawable();
        fiBg.setColor(COL_EMERALD);
        fiBg.setCornerRadius(dp(activity, 3));
        barFill.setBackground(fiBg);
        android.widget.FrameLayout barWrap = new android.widget.FrameLayout(activity);
        barWrap.addView(barTrack, new android.widget.FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(activity, 5)));
        barWrap.addView(barFill, new android.widget.FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(activity, 5)));
        barFill.setPivotX(0f);
        barFill.setScaleX(0.02f);
        LinearLayout.LayoutParams bLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(activity, 5));
        bLp.topMargin = dp(activity, 4);
        card.addView(barWrap, bLp);

        container.addView(card, fullLp(activity, 2));
        if (username == null || username.trim().isEmpty()) return;

        final Context appCtx = activity.getApplicationContext();
        SKIN_SYNC_EXEC.execute(new Runnable() {
            @Override public void run() {
                try {
                    String u = URLEncoder.encode(username.trim(), "UTF-8");
                    String raw = FreedomSecurityManager.apiGet(appCtx, "/api/features/profile?username=" + u, 5000);
                    if (raw == null || raw.isEmpty()) {
                        ui.post(new Runnable() {
                            @Override public void run() {
                                if (activity.isFinishing() || activity.isDestroyed()) return;
                                sub.setText("Server offline — playing locally. Level syncs automatically.");
                                sub.setTextColor(COL_MUTED);
                            }
                        });
                        return;
                    }
                    JSONObject o = new JSONObject(raw);
                    if (!o.optBoolean("ok", false)) {
                        ui.post(new Runnable() {
                            @Override public void run() {
                                if (activity.isFinishing() || activity.isDestroyed()) return;
                                sub.setText("Profile unavailable right now. Reopen tab to retry.");
                                sub.setTextColor(COL_MUTED);
                            }
                        });
                        return;
                    }
                    final int level = o.optInt("level", 1);
                    final long ap = o.optLong("ap", 0L);
                    final long nextAp = Math.max(ap + 1L, o.optLong("next_level_ap", 100L));
                    final long bal = o.optLong("balance", 0L);
                    final long mins = o.optLong("playtime_secs", 0L) / 60L;
                    JSONArray achs = o.optJSONArray("achievements");
                    final int achCount = achs != null ? achs.length() : 0;
                    final float pct = Math.max(0.03f, Math.min(1f, (float) ap / (float) nextAp));
                    ui.post(new Runnable() {
                        @Override public void run() {
                            if (activity.isFinishing() || activity.isDestroyed()) return;
                            title.setText("🏆 LV. " + level + "  •  " + ap + " / " + nextAp + " AP  (" + achCount + " badges)");
                            sub.setText("Permanent (kept on death)  •  " + bal + "c  •  " + mins + "m played");
                            sub.setTextColor(COL_TEXT);
                            barFill.setScaleX(pct);
                        }
                    });
                } catch (Throwable ignored) {
                    ui.post(new Runnable() {
                        @Override public void run() {
                            if (activity.isFinishing() || activity.isDestroyed()) return;
                            sub.setText("Could not load profile (offline).");
                            sub.setTextColor(COL_MUTED);
                        }
                    });
                }
            }
        });
    }

    private static void updateOptionsResourcePacks(Context ctx, String fname, boolean enable) {
        try {
            File opts = new File(ctx.getFilesDir(), "options.txt");
            String entry = "file/" + fname;
            List<String> lines = new ArrayList<>();
            boolean found = false;
            if (opts.isFile()) {
                try (BufferedReader br = new BufferedReader(new InputStreamReader(new FileInputStream(opts), StandardCharsets.UTF_8))) {
                    String l;
                    while ((l = br.readLine()) != null) {
                        if (l.startsWith("resourcePacks:")) {
                            found = true;
                            String rawArr = l.substring("resourcePacks:".length()).trim();
                            JSONArray arr;
                            try { arr = new JSONArray(rawArr); } catch (Throwable ignored) { arr = new JSONArray(); }
                            JSONArray next = new JSONArray();
                            boolean present = false;
                            for (int i = 0; i < arr.length(); i++) {
                                String s = arr.optString(i, "");
                                if (s.equals(entry)) {
                                    present = true;
                                    if (enable) next.put(s);
                                } else {
                                    next.put(s);
                                }
                            }
                            if (enable && !present) next.put(entry);
                            lines.add("resourcePacks:" + next.toString());
                        } else {
                            lines.add(l);
                        }
                    }
                }
            }
            if (!found && enable) {
                JSONArray next = new JSONArray();
                next.put("vanilla");
                next.put(entry);
                lines.add("resourcePacks:" + next.toString());
            }
            if (!lines.isEmpty()) {
                try (FileOutputStream fos = new FileOutputStream(opts)) {
                    for (String l : lines) {
                        fos.write((l + "\n").getBytes(StandardCharsets.UTF_8));
                    }
                    fos.flush();
                }
            }
        } catch (Throwable ignored) {}
    }

    private static void updateHorizonModsTxt(Context ctx, String fname, boolean enable) {
        try {
            File f = new File(ctx.getFilesDir(), "horizon-mods.txt");
            List<String> lines = new ArrayList<>();
            boolean present = false;
            if (f.isFile()) {
                try (BufferedReader br = new BufferedReader(new InputStreamReader(new FileInputStream(f), StandardCharsets.UTF_8))) {
                    String l;
                    while ((l = br.readLine()) != null) {
                        if (l.trim().equals(fname)) {
                            present = true;
                            if (enable) lines.add(l);
                        } else {
                            lines.add(l);
                        }
                    }
                }
            }
            if (enable && !present) lines.add(fname);
            try (FileOutputStream fos = new FileOutputStream(f)) {
                for (String l : lines) {
                    fos.write((l + "\n").getBytes(StandardCharsets.UTF_8));
                }
                fos.flush();
            }
        } catch (Throwable ignored) {}
    }

    private static LinearLayout makeRow(Activity a, int topDp) {
        LinearLayout r = new LinearLayout(a);
        r.setOrientation(LinearLayout.HORIZONTAL);
        r.setGravity(Gravity.CENTER_VERTICAL);
        r.setLayoutParams(fullLp(a, topDp));
        return r;
    }

    private static Button makePillBtn(Activity a, String text, int bgColor, View.OnClickListener click) {
        return StarkHudKit.makeArmorBtn(a, text, bgColor, click);
    }

    private static Button makeSmallBtn(Activity a, String text, int bgColor, View.OnClickListener click) {
        Button b = StarkHudKit.makeArmorSmallBtn(a, text, bgColor, click);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.leftMargin = dp(a, 4);
        b.setLayoutParams(lp);
        return b;
    }

    private static LinearLayout.LayoutParams weightLp(Activity a, float w) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, w);
        lp.leftMargin = dp(a, 2);
        lp.rightMargin = dp(a, 2);
        return lp;
    }

    private static LinearLayout.LayoutParams fullLp(Activity a, int topDp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.topMargin = dp(a, topDp);
        return lp;
    }

    private static int dp(Activity a, int v) {
        return Math.round(v * a.getResources().getDisplayMetrics().density);
    }
}
