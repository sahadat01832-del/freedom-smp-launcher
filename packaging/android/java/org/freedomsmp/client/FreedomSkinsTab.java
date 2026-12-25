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

    private static final int COL_CARD = 0xFF0F172A;
    private static final int COL_CARD_SEL = 0xFF162238;
    private static final int COL_BORDER = 0xFF1E293B;
    private static final int COL_GOLD = 0xFFF59E0B;
    private static final int COL_GOLD_BRIGHT = 0xFFFBBF24;
    private static final int COL_CYAN = 0xFF38BDF8;
    private static final int COL_EMERALD = 0xFF10B981;
    private static final int COL_TEXT = 0xFFF1F5F9;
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

        // 3-Column Skin Grid with crisp head-preview avatars
        for (int i = 0; i < list.size(); i += 3) {
            LinearLayout grid = makeRow(activity, 4);
            for (int col = 0; col < 3; col++) {
                if (i + col < list.size()) {
                    final String[] sk = list.get(i + col);
                    final String skinId = sk[0];
                    final String label = sk[1];
                    final boolean sel = skinId.equals(curId);
                    LinearLayout card = new LinearLayout(activity);
                    card.setOrientation(LinearLayout.VERTICAL);
                    card.setGravity(Gravity.CENTER_HORIZONTAL);
                    card.setPadding(dp(activity, 6), dp(activity, 6), dp(activity, 6), dp(activity, 6));
                    GradientDrawable bg = new GradientDrawable();
                    bg.setColor(sel ? COL_CARD_SEL : COL_CARD);
                    bg.setCornerRadius(dp(activity, 10));
                    bg.setStroke(dp(activity, sel ? 2 : 1), sel ? COL_GOLD : COL_BORDER);
                    card.setBackground(bg);

                    ImageView face = new ImageView(activity);
                    final Context appCtx = activity.getApplicationContext();
                    Bitmap cachedFace = FACE_CACHE.get(skinId);
                    if (cachedFace != null) {
                        face.setImageBitmap(cachedFace);
                    } else if (dev.horizon.android.HorizonActivity.phase4Flag("FREEDOM_UI_ZERO_BLOCK", true)) {
                        // Phase 4: decode off the UI thread (RGB_565 + LRU cache).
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
                    card.addView(face, new LinearLayout.LayoutParams(dp(activity, 34), dp(activity, 34)));

                    TextView nm = new TextView(activity);
                    nm.setText((sel ? "✓ " : "") + label);
                    nm.setTextColor(sel ? COL_GOLD_BRIGHT : COL_TEXT);
                    nm.setTextSize(9.5f);
                    nm.setTypeface(Typeface.DEFAULT_BOLD);
                    nm.setSingleLine(true);
                    nm.setPadding(0, dp(activity, 3), 0, 0);
                    card.addView(nm);

                    card.setOnClickListener(new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            prefs(activity).edit().putString(KEY_SKIN_ID, skinId).apply();
                            syncSelectedSkinAsync(activity, username, skinId, curModel, exec, ui);
                            Toast.makeText(activity, "Skin applied: " + label, Toast.LENGTH_SHORT).show();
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

    public static void handlePickedSkinUri(Activity activity, Uri uri, String username, ExecutorService exec, Handler ui) {
        if (uri == null) return;
        try (InputStream is = activity.getContentResolver().openInputStream(uri)) {
            if (is == null) return;
            byte[] bytes = readBytesBounded(is, MAX_SKIN_BYTES);
            if (bytes == null || bytes.length < 24 || bytes[0] != (byte) 0x89 || bytes[1] != 0x50) {
                Toast.makeText(activity, "Invalid PNG skin (max 64KB)", Toast.LENGTH_SHORT).show();
                return;
            }
            Bitmap bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
            if (bmp == null || bmp.getWidth() != 64 || (bmp.getHeight() != 64 && bmp.getHeight() != 32)) {
                Toast.makeText(activity, "Skin must be 64×64 or 64×32 PNG", Toast.LENGTH_SHORT).show();
                return;
            }
            bmp.recycle();
            File dir = new File(activity.getFilesDir(), "custom_skins");
            if (!dir.exists()) dir.mkdirs();
            String fname = "custom_" + (System.currentTimeMillis() / 1000L) + ".png";
            try (FileOutputStream fos = new FileOutputStream(new File(dir, fname))) {
                fos.write(bytes);
                fos.flush();
            }
            String skinId = "custom:" + fname;
            prefs(activity).edit().putString(KEY_SKIN_ID, skinId).apply();
            syncSelectedSkinAsync(activity, username, skinId, getSelectedModel(activity), exec, ui);
            Toast.makeText(activity, "Custom skin imported & synced!", Toast.LENGTH_SHORT).show();
        } catch (Throwable t) {
            Toast.makeText(activity, "Failed to import skin", Toast.LENGTH_SHORT).show();
        }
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
            if (skinId.startsWith("custom:")) {
                File f = new File(new File(ctx.getFilesDir(), "custom_skins"), skinId.substring("custom:".length()));
                if (f.isFile()) {
                    try (FileInputStream fis = new FileInputStream(f)) {
                        return readBytesBounded(fis, MAX_SKIN_BYTES);
                    }
                }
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
        exec.execute(new Runnable() {
            @Override public void run() {
                byte[] bytes = loadSkinBytes(ctx, skinId);
                if (bytes == null) return;
                // Write locally so Horizon's official appearance loader (`horizon-appearance.json`)
                // AND `horizon_skin/active_skin.png` apply the selected skin offline too.
                try {
                    File localDir = new File(ctx.getFilesDir(), "horizon_skin");
                    if (!localDir.exists()) localDir.mkdirs();
                    File skinFile = new File(localDir, "active_skin.png");
                    try (FileOutputStream fos = new FileOutputStream(skinFile)) {
                        fos.write(bytes);
                        fos.flush();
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
                    try (FileOutputStream afos = new FileOutputStream(new File(ctx.getFilesDir(), "horizon-appearance.json"))) {
                        afos.write(app.toString().getBytes(StandardCharsets.UTF_8));
                        afos.flush();
                    }
                } catch (Throwable ignored) {}
                if (username == null || username.trim().isEmpty()) return;
                try {
                    JSONObject body = new JSONObject();
                    body.put("username", username.trim());
                    body.put("device_hash", FreedomSecurityManager.computeDeviceHash(ctx));
                    String tok = FreedomSecurityManager.getSessionToken(ctx);
                    if (!tok.isEmpty()) body.put("session_token", tok);
                    body.put("model", model);
                    body.put("skin_id", skinId);
                    body.put("png_b64", Base64.encodeToString(bytes, Base64.NO_WRAP));
                    httpPost(FreedomSecurityManager.getPublicHttpBaseUrl(ctx) + "/api/features/skin/set", body);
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
                    String raw = httpGet(FreedomSecurityManager.getPublicHttpBaseUrl(appCtx) + "/api/features/event/active");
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

    private static String httpGet(String urlStr) {
        HttpURLConnection conn = null;
        try {
            conn = (HttpURLConnection) new URL(urlStr).openConnection();
            conn.setConnectTimeout(4000);
            conn.setReadTimeout(5000);
            if (conn.getResponseCode() >= 200 && conn.getResponseCode() < 300) {
                try (BufferedReader br = new BufferedReader(new InputStreamReader(conn.getInputStream(), StandardCharsets.UTF_8))) {
                    StringBuilder sb = new StringBuilder();
                    String line;
                    while ((line = br.readLine()) != null && sb.length() < 65536) sb.append(line);
                    return sb.toString();
                }
            }
        } catch (Throwable ignored) {
        } finally {
            if (conn != null) conn.disconnect();
        }
        return null;
    }

    private static void httpPost(String urlStr, JSONObject body) {
        HttpURLConnection conn = null;
        try {
            conn = (HttpURLConnection) new URL(urlStr).openConnection();
            conn.setRequestMethod("POST");
            conn.setConnectTimeout(4000);
            conn.setReadTimeout(5000);
            conn.setDoOutput(true);
            conn.setRequestProperty("Content-Type", "application/json; charset=utf-8");
            byte[] b = body.toString().getBytes(StandardCharsets.UTF_8);
            try (OutputStream os = conn.getOutputStream()) { os.write(b); os.flush(); }
            conn.getResponseCode();
        } catch (Throwable ignored) {
        } finally {
            if (conn != null) conn.disconnect();
        }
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
        bg.setStroke(dp(activity, 1), 0x66F59E0B);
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
        trBg.setColor(0xFF1E293B);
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
        exec.execute(new Runnable() {
            @Override public void run() {
                try {
                    String u = URLEncoder.encode(username.trim(), "UTF-8");
                    String raw = httpGet(FreedomSecurityManager.getPublicHttpBaseUrl(appCtx)
                            + "/api/features/profile?username=" + u);
                    if (raw == null || raw.isEmpty()) return;
                    JSONObject o = new JSONObject(raw);
                    if (!o.optBoolean("ok", false)) return;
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
                } catch (Throwable ignored) {}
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
        Button b = new Button(a);
        b.setText(text);
        b.setAllCaps(false);
        b.setSingleLine(true);
        b.setTextSize(10f);
        b.setTypeface(Typeface.DEFAULT_BOLD);
        boolean darkText = (bgColor == COL_GOLD || bgColor == COL_GOLD_BRIGHT || bgColor == COL_CYAN || bgColor == COL_EMERALD);
        b.setTextColor(darkText ? 0xFF070B14 : COL_TEXT);
        b.setMinimumHeight(0);
        b.setMinHeight(0);
        b.setPadding(dp(a, 8), dp(a, 6), dp(a, 8), dp(a, 6));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(bgColor);
        bg.setCornerRadius(dp(a, 9));
        if (bgColor == COL_CARD) bg.setStroke(dp(a, 1), COL_BORDER);
        b.setBackground(bg);
        if (click != null) b.setOnClickListener(click);
        return b;
    }

    private static Button makeSmallBtn(Activity a, String text, int bgColor, View.OnClickListener click) {
        Button b = makePillBtn(a, text, bgColor, click);
        b.setTextSize(9.5f);
        b.setPadding(dp(a, 7), dp(a, 4), dp(a, 7), dp(a, 4));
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
