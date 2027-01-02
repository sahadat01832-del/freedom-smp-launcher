package org.freedomsmp.client;

import android.app.ActivityManager;
import android.app.ApplicationExitInfo;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.util.Log;
import dev.horizon.android.BuildConfig;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicBoolean;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Captures Java uncaught exceptions, Rust native panics (`files/reports/last_crash.txt`),
 * and Android 11+ silent Native/OOM/ANR/SIGKILL exits (`ApplicationExitInfo`),
 * surfaces the last crash dialog, and automatically uploads pending reports to the
 * Freedom SMP server (`/api/security/crash-report`) over the signed OP_API_PROXY UDP channel.
 */
public final class FreedomCrashReporter {
    private static final String TAG = "FreedomCrashReporter";
    private static final String PREFS = "freedom_crash_reporter_prefs";
    private static final String ACCOUNT_PREFS = "freedom_account_prefs";
    private static final String KEY_USERNAME = "offline_username";
    private static final String KEY_LAUNCH_IN_PROGRESS = "launch_in_progress";
    private static final String KEY_LAST_SHOWN_TS = "last_shown_crash_ts";
    private static final String KEY_LAST_QUEUED_FILE_TS = "last_queued_file_ts";
    private static final String KEY_LAST_VK_FALLBACK_FILE_TS = "last_vk_fallback_file_ts";
    private static final String KEY_LAST_EXIT_TS = "last_exit_info_ts";
    private static final int MAX_PENDING_REPORTS = 10;
    private static final int MAX_LOG_CHARS = 14_000;
    private static volatile boolean sInstalled = false;
    private static final Object QUEUE_LOCK = new Object();
    private static final AtomicBoolean UPLOAD_IN_FLIGHT = new AtomicBoolean(false);

    private FreedomCrashReporter() {}

    public static File crashFile(Context ctx) {
        return new File(new File(ctx.getApplicationContext().getFilesDir(), "reports"), "last_crash.txt");
    }

    private static File queueFile(Context ctx) {
        return new File(new File(ctx.getApplicationContext().getFilesDir(), "reports"), "pending_crash_uploads.json");
    }

    public static synchronized void install(final Context ctx) {
        if (sInstalled || ctx == null) return;
        sInstalled = true;
        final Context appCtx = ctx.getApplicationContext();
        final Thread.UncaughtExceptionHandler previous = Thread.getDefaultUncaughtExceptionHandler();
        Thread.setDefaultUncaughtExceptionHandler(new Thread.UncaughtExceptionHandler() {
            @Override
            public void uncaughtException(Thread thread, Throwable throwable) {
                try {
                    writeJavaCrash(appCtx, thread, throwable);
                } catch (Throwable ignored) {
                }
                if (previous != null) {
                    previous.uncaughtException(thread, throwable);
                }
            }
        });
    }

    private static void writeJavaCrash(Context ctx, Thread thread, Throwable throwable) {
        try {
            File file = crashFile(ctx);
            File parent = file.getParentFile();
            if (parent != null && !parent.exists()) {
                parent.mkdirs();
            }
            String ts = new SimpleDateFormat("yyyy-MM-dd HH:mm:ss.SSS Z", Locale.US).format(new Date());
            StringBuilder sb = new StringBuilder();
            sb.append("=== FREEDOM SMP JAVA UNCAUGHT EXCEPTION ===\n");
            sb.append("time: ").append(ts).append('\n');
            sb.append("app: ").append(BuildConfig.VERSION_NAME)
              .append(" (code ").append(BuildConfig.VERSION_CODE).append(")\n");
            sb.append("device: ").append(Build.MANUFACTURER).append(' ').append(Build.MODEL)
              .append(" (Android ").append(Build.VERSION.RELEASE)
              .append(", API ").append(Build.VERSION.SDK_INT).append(")\n");
            sb.append("thread: ").append(thread != null ? thread.getName() : "unknown").append('\n');
            sb.append("exception: ").append(throwable != null ? throwable.toString() : "null").append('\n');
            sb.append("--- Stack Trace ---\n");
            if (throwable != null) {
                sb.append(Log.getStackTraceString(throwable));
            }
            sb.append('\n');
            try (FileOutputStream fos = new FileOutputStream(file, false)) {
                fos.write(sb.toString().getBytes(StandardCharsets.UTF_8));
                fos.flush();
                try {
                    fos.getFD().sync();
                } catch (Throwable ignored) {}
            }
        } catch (Throwable err) {
            Log.e(TAG, "Failed writing last_crash.txt", err);
        }
    }

    public static void markLaunchStarted(Context ctx) {
        try {
            ctx.getApplicationContext()
                    .getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                    .edit()
                    .putBoolean(KEY_LAUNCH_IN_PROGRESS, true)
                    .commit();
        } catch (Throwable ignored) {}
    }

    public static void markFirstFrameReached(Context ctx) {
        try {
            ctx.getApplicationContext()
                    .getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                    .edit()
                    .putBoolean(KEY_LAUNCH_IN_PROGRESS, false)
                    .apply();
        } catch (Throwable ignored) {}
    }

    public static boolean hasPendingCrashToShow(Context ctx) {
        try {
            File file = crashFile(ctx);
            if (!file.isFile() || file.length() <= 0) {
                return false;
            }
            SharedPreferences sp = ctx.getApplicationContext()
                    .getSharedPreferences(PREFS, Context.MODE_PRIVATE);
            long modMs = file.lastModified();
            if (modMs > sp.getLong(KEY_LAST_VK_FALLBACK_FILE_TS, 0L)) {
                String text = readLastCrash(ctx);
                if (!text.isEmpty() && isVulkanDeviceLostPanic(text)) {
                    applyVulkanFallbackIfNeeded(ctx, modMs, text);
                }
            }
            boolean crashedBeforeFirstFrame = sp.getBoolean(KEY_LAUNCH_IN_PROGRESS, false);
            long lastShown = sp.getLong(KEY_LAST_SHOWN_TS, 0L);
            return crashedBeforeFirstFrame || modMs > lastShown;
        } catch (Throwable ignored) {
            return false;
        }
    }

    public static String readLastCrash(Context ctx) {
        try {
            File file = crashFile(ctx);
            if (!file.isFile()) return "";
            int max = (int) Math.min(file.length(), 32768L);
            byte[] buf = new byte[max];
            int off = 0;
            try (FileInputStream fis = new FileInputStream(file)) {
                while (off < max) {
                    int n = fis.read(buf, off, max - off);
                    if (n <= 0) break;
                    off += n;
                }
            }
            return new String(buf, 0, off, StandardCharsets.UTF_8).trim();
        } catch (Throwable err) {
            return "Could not read last_crash.txt: " + err;
        }
    }

    public static void acknowledgeCrash(Context ctx) {
        try {
            // Queue the crash file for remote upload before archiving it.
            queueCrashFileIfNeeded(ctx);
            File file = crashFile(ctx);
            long ts = file.isFile() ? file.lastModified() : System.currentTimeMillis();
            ctx.getApplicationContext()
                    .getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                    .edit()
                    .putBoolean(KEY_LAUNCH_IN_PROGRESS, false)
                    .putLong(KEY_LAST_SHOWN_TS, Math.max(ts, System.currentTimeMillis()))
                    .commit();
            if (file.isFile()) {
                File prev = new File(file.getParentFile(), "last_crash_prev.txt");
                if (prev.exists()) prev.delete();
                if (!file.renameTo(prev)) {
                    file.delete();
                }
            }
        } catch (Throwable ignored) {}
    }

    /**
     * Collects any un-uploaded crash files (`last_crash.txt`) and Android 11+
     * historical process exits (OOM, Native GPU Crash, ANR, SIGKILL) and uploads
     * them off the main thread via `OP_API_PROXY` (`/api/security/crash-report`).
     */
    public static void syncPendingReportsAsync(final Context ctx) {
        if (ctx == null) return;
        final Context appCtx = ctx.getApplicationContext();
        if (!UPLOAD_IN_FLIGHT.compareAndSet(false, true)) return;
        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    queueCrashFileIfNeeded(appCtx);
                    collectHistoricalExitReasons(appCtx);
                    flushPendingQueue(appCtx);
                } catch (Throwable err) {
                    Log.w(TAG, "Auto crash sync error: " + err);
                } finally {
                    UPLOAD_IN_FLIGHT.set(false);
                }
            }
        }, "freedom-crash-sync");
        t.setDaemon(true);
        t.start();
    }

    private static void queueCrashFileIfNeeded(Context ctx) {
        synchronized (QUEUE_LOCK) {
            try {
                File file = crashFile(ctx);
                if (!file.isFile() || file.length() <= 0) return;
                long modMs = file.lastModified();
                SharedPreferences sp = ctx.getApplicationContext()
                        .getSharedPreferences(PREFS, Context.MODE_PRIVATE);
                long lastQueued = sp.getLong(KEY_LAST_QUEUED_FILE_TS, 0L);
                if (modMs <= lastQueued) return;

                String text = readLastCrash(ctx);
                if (text.isEmpty()) return;
                String crashType = text.contains("JAVA UNCAUGHT") ? "JAVA_CRASH" : "RUST_PANIC";
                if ("RUST_PANIC".equals(crashType) && isVulkanDeviceLostPanic(text)) {
                    applyVulkanFallbackIfNeeded(ctx, modMs, text);
                }
                String summary = extractSummary(text, crashType);
                String reportId = "file_" + (modMs / 1000L) + "_" + Math.abs(text.hashCode());
                JSONObject report = buildBaseReport(ctx, reportId, modMs / 1000L, crashType, 0, summary, text);
                enqueueLocked(ctx, report);
                sp.edit().putLong(KEY_LAST_QUEUED_FILE_TS, modMs).apply();
            } catch (Throwable err) {
                Log.w(TAG, "queueCrashFileIfNeeded failed: " + err);
            }
        }
    }

    private static boolean isVulkanDeviceLostPanic(String text) {
        if (text == null || text.isEmpty() || text.contains("JAVA UNCAUGHT")) {
            return false;
        }
        String lower = text.toLowerCase(Locale.ROOT);
        return lower.contains("parent device is lost")
                || lower.contains("device::poll")
                || lower.contains("device is lost");
    }

    private static void applyVulkanFallbackIfNeeded(Context ctx, long modMs, String text) {
        synchronized (QUEUE_LOCK) {
            try {
                SharedPreferences sp = ctx.getApplicationContext()
                        .getSharedPreferences(PREFS, Context.MODE_PRIVATE);
                if (modMs <= sp.getLong(KEY_LAST_VK_FALLBACK_FILE_TS, 0L)) {
                    return;
                }
                String reason = extractSummary(text, "Parent device is lost");
                FreedomGraphicsProbe.recordVulkanDeviceLostCrash(ctx, reason);
                sp.edit().putLong(KEY_LAST_VK_FALLBACK_FILE_TS, modMs).commit();
            } catch (Throwable err) {
                Log.w(TAG, "applyVulkanFallbackIfNeeded failed: " + err);
            }
        }
    }

    private static void collectHistoricalExitReasons(Context ctx) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return;
        synchronized (QUEUE_LOCK) {
            try {
                ActivityManager am = (ActivityManager) ctx.getSystemService(Context.ACTIVITY_SERVICE);
                if (am == null) return;
                List<ApplicationExitInfo> exits = am.getHistoricalProcessExitReasons(ctx.getPackageName(), 0, 8);
                if (exits == null || exits.isEmpty()) return;

                SharedPreferences sp = ctx.getApplicationContext()
                        .getSharedPreferences(PREFS, Context.MODE_PRIVATE);
                long lastSeenTs = sp.getLong(KEY_LAST_EXIT_TS, 0L);
                long newestTs = lastSeenTs;

                // On very first run after upgrade, only consider exits from the last 12 hours
                // so we capture fresh remote crashes without flooding ancient OS exits.
                long floorTs = lastSeenTs > 0L ? lastSeenTs : (System.currentTimeMillis() - 12L * 3600L * 1000L);

                for (ApplicationExitInfo info : exits) {
                    if (info == null) continue;
                    long tsMs = info.getTimestamp();
                    if (tsMs > newestTs) newestTs = tsMs;
                    if (tsMs <= floorTs) continue;

                    String crashType = mapExitReason(info.getReason(), info.getStatus());
                    if (crashType == null) continue;

                    int rssMb = (int) Math.max(0L, info.getRss() / 1024L);
                    int pssMb = (int) Math.max(0L, info.getPss() / 1024L);
                    String desc = info.getDescription() != null ? info.getDescription() : "";
                    String summary = crashType
                            + " proc=" + safeStr(info.getProcessName())
                            + " status=" + info.getStatus()
                            + " rss=" + rssMb + "MB"
                            + (desc.isEmpty() ? "" : (" (" + desc + ")"));

                    StringBuilder logSb = new StringBuilder();
                    logSb.append("=== ANDROID PROCESS EXIT REPORT ===\n");
                    logSb.append("process: ").append(safeStr(info.getProcessName())).append('\n');
                    logSb.append("reason: ").append(crashType).append(" (code ").append(info.getReason())
                         .append(", status ").append(info.getStatus()).append(")\n");
                    logSb.append("importance: ").append(info.getImportance())
                         .append(" | pss: ").append(pssMb).append(" MB | rss: ").append(rssMb).append(" MB\n");
                    if (!desc.isEmpty()) {
                        logSb.append("description: ").append(desc).append('\n');
                    }
                    String trace = extractSmartAnrTrace(info, 10240);
                    if (!trace.isEmpty()) {
                        logSb.append("--- Native / ANR Trace ---\n").append(trace).append('\n');
                    }
                    String reportId = "exit_" + (tsMs / 1000L) + "_" + info.getPid() + "_" + info.getReason();
                    JSONObject report = buildBaseReport(
                            ctx, reportId, tsMs / 1000L, crashType, rssMb, summary, logSb.toString());
                    enqueueLocked(ctx, report);
                }

                if (newestTs > lastSeenTs) {
                    sp.edit().putLong(KEY_LAST_EXIT_TS, newestTs).apply();
                }
            } catch (Throwable err) {
                Log.w(TAG, "collectHistoricalExitReasons failed: " + err);
            }
        }
    }

    private static String mapExitReason(int reason, int status) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return null;
        switch (reason) {
            case ApplicationExitInfo.REASON_CRASH:
                return "JAVA_CRASH";
            case ApplicationExitInfo.REASON_CRASH_NATIVE:
                return "NATIVE_CRASH";
            case ApplicationExitInfo.REASON_ANR:
                return "ANR";
            case ApplicationExitInfo.REASON_LOW_MEMORY:
                return "OOM_LOW_MEMORY";
            case ApplicationExitInfo.REASON_INITIALIZATION_FAILURE:
                return "INIT_FAILURE";
            case ApplicationExitInfo.REASON_SIGNALED:
                return "SIGNALED_" + status;
            default:
                return null;
        }
    }

    /**
     * Reads ApplicationExitInfo trace stream (scanning up to 512 KB) and prioritizes
     * the header, `"main" prio=...` thread stack, and blocked/waiting/native threads
     * so ART GC histograms never truncate the real ANR stack trace.
     */
    private static String extractSmartAnrTrace(ApplicationExitInfo info, int maxBytes) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return "";
        InputStream is = null;
        try {
            is = info.getTraceInputStream();
            if (is == null) return "";
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[4096];
            int total = 0;
            int maxScan = 512 * 1024;
            while (total < maxScan) {
                int n = is.read(buf, 0, Math.min(buf.length, maxScan - total));
                if (n <= 0) break;
                out.write(buf, 0, n);
                total += n;
            }
            String raw = new String(out.toByteArray(), StandardCharsets.UTF_8);
            if (raw.length() <= maxBytes) return raw.trim();

            StringBuilder header = new StringBuilder();
            StringBuilder mainThread = new StringBuilder();
            StringBuilder important = new StringBuilder();
            String[] lines = raw.split("\n");
            int section = 0; // 0=header, 1=main, 2=important, 3=other
            int headerLines = 0;
            for (String line : lines) {
                String t = line.trim();
                boolean isThreadStart = t.startsWith("\"") && (t.contains("prio=") || t.contains("tid="));
                if (isThreadStart) {
                    if (t.startsWith("\"main\"")) {
                        section = 1;
                    } else if (t.contains("Blocked") || t.contains("BLOCKED")
                            || t.contains("freedom-") || t.contains("horizon")
                            || t.contains("RenderThread") || t.contains("Vulkan")) {
                        section = 2;
                    } else {
                        section = 3;
                    }
                } else if (section == 0 && (t.startsWith("Start dumping") || t.startsWith("Cumulative")
                        || t.startsWith("Total ") || t.startsWith("Suspend"))) {
                    section = 3;
                }

                if (section == 0 && headerLines < 20) {
                    header.append(line).append('\n');
                    headerLines++;
                } else if (section == 1 && mainThread.length() < 6144) {
                    mainThread.append(line).append('\n');
                } else if (section == 2 && important.length() < 3584) {
                    important.append(line).append('\n');
                }
            }
            StringBuilder combined = new StringBuilder();
            if (header.length() > 0) combined.append(header).append('\n');
            if (mainThread.length() > 0) combined.append(mainThread).append('\n');
            if (important.length() > 0) combined.append(important);
            String res = combined.toString().trim();
            if (res.isEmpty()) {
                return raw.substring(0, Math.min(raw.length(), maxBytes)).trim();
            }
            return res.length() > maxBytes ? res.substring(0, maxBytes).trim() : res;
        } catch (Throwable ignored) {
            return "";
        } finally {
            if (is != null) {
                try { is.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private static JSONObject buildBaseReport(
            Context ctx,
            String reportId,
            long timestampSec,
            String crashType,
            int rssMb,
            String summary,
            String fullLog) {
        JSONObject obj = new JSONObject();
        try {
            String username = ctx.getApplicationContext()
                    .getSharedPreferences(ACCOUNT_PREFS, Context.MODE_PRIVATE)
                    .getString(KEY_USERNAME, "");
            if (username == null || username.trim().isEmpty()) username = "Unknown";
            String devModel = (safeStr(Build.MANUFACTURER) + " " + safeStr(Build.MODEL)).trim();
            String activeShader = "";
            String gfxTier = "";
            try {
                activeShader = safeStr(FreedomGraphicsProbe.getActiveShader(ctx));
            } catch (Throwable ignored) {}
            try {
                int preset = FreedomGraphicsProbe.getSavedPreset(ctx, FreedomGraphicsProbe.PRESET_STANDARD);
                gfxTier = "preset=" + preset;
            } catch (Throwable ignored) {}
            int totalRamMb = readTotalRamMb(ctx);
            String latestPerf = "";
            try { latestPerf = dev.horizon.android.HorizonActivity.getLatestPerfJson(); } catch (Throwable ignored) {}
            String logTail = readLatestLogTail(ctx, 6000);
            StringBuilder combined = new StringBuilder(safeStr(fullLog));
            if (latestPerf != null && !latestPerf.isEmpty()) {
                combined.append("\n\n--- LATEST PERF SNAPSHOT ---\n").append(latestPerf);
            }
            if (!logTail.isEmpty()) {
                combined.append("\n\n--- LATEST.LOG TAIL ---\n").append(logTail);
            }
            String combinedStr = combined.toString();
            String trimmedLog = combinedStr.length() > MAX_LOG_CHARS
                    ? combinedStr.substring(0, MAX_LOG_CHARS) + "\n...[truncated]"
                    : combinedStr;

            obj.put("report_id", reportId);
            obj.put("timestamp", timestampSec > 0 ? timestampSec : (System.currentTimeMillis() / 1000L));
            obj.put("username", username.trim());
            obj.put("device_hash", FreedomSecurityManager.computeDeviceHash(ctx));
            obj.put("device_model", devModel.isEmpty() ? "Unknown" : devModel);
            obj.put("android_version", safeStr(Build.VERSION.RELEASE));
            obj.put("api_level", Build.VERSION.SDK_INT);
            obj.put("app_version", BuildConfig.VERSION_NAME);
            obj.put("version_code", BuildConfig.VERSION_CODE);
            obj.put("total_ram_mb", totalRamMb);
            obj.put("rss_mb", rssMb);
            obj.put("active_shader", activeShader);
            obj.put("graphics_tier", gfxTier);
            obj.put("crash_type", crashType);
            obj.put("summary", summary != null && summary.length() > 280 ? summary.substring(0, 280) : safeStr(summary));
            obj.put("specs", FreedomGraphicsProbe.buildDeviceSpecsJson(ctx));
            obj.put("log", trimmedLog);
        } catch (Throwable ignored) {}
        return obj;
    }

    private static int readTotalRamMb(Context ctx) {
        try {
            ActivityManager am = (ActivityManager) ctx.getSystemService(Context.ACTIVITY_SERVICE);
            if (am != null) {
                ActivityManager.MemoryInfo mi = new ActivityManager.MemoryInfo();
                am.getMemoryInfo(mi);
                return (int) (mi.totalMem / (1024L * 1024L));
            }
        } catch (Throwable ignored) {}
        return 0;
    }

    private static String extractSummary(String text, String fallback) {
        if (text == null || text.isEmpty()) return fallback;
        String[] lines = text.split("\n");
        for (String line : lines) {
            String t = line.trim();
            if (t.startsWith("exception:") || t.startsWith("Caused by:") || t.startsWith("panicked at") || t.contains("Exception")) {
                return t.length() > 260 ? t.substring(0, 260) : t;
            }
        }
        for (String line : lines) {
            String t = line.trim();
            if (!t.isEmpty() && !t.startsWith("===") && !t.startsWith("time:")) {
                return t.length() > 260 ? t.substring(0, 260) : t;
            }
        }
        return fallback;
    }

    private static void enqueueLocked(Context ctx, JSONObject report) {
        try {
            String id = report.optString("report_id", "");
            JSONArray arr = loadQueueLocked(ctx);
            for (int i = 0; i < arr.length(); i++) {
                JSONObject existing = arr.optJSONObject(i);
                if (existing != null && id.equals(existing.optString("report_id", ""))) {
                    return;
                }
            }
            JSONArray next = new JSONArray();
            next.put(report);
            for (int i = 0; i < arr.length() && next.length() < MAX_PENDING_REPORTS; i++) {
                next.put(arr.get(i));
            }
            saveQueueLocked(ctx, next);
        } catch (Throwable ignored) {}
    }

    private static void flushPendingQueue(Context ctx) {
        JSONArray snapshot;
        synchronized (QUEUE_LOCK) {
            snapshot = loadQueueLocked(ctx);
        }
        if (snapshot.length() == 0) return;

        java.util.HashSet<String> sentIds = new java.util.HashSet<>();
        for (int i = 0; i < snapshot.length(); i++) {
            JSONObject item = snapshot.optJSONObject(i);
            if (item == null) continue;
            try {
                String resp = FreedomSecurityManager.apiPost(ctx, "/api/security/crash-report", item, 6000);
                // Server answers `{"ok":true,"stored":...}`.
                if (resp != null && (resp.contains("\"ok\":true") || resp.contains("\"ok\": true"))) {
                    sentIds.add(item.optString("report_id", ""));
                }
            } catch (Throwable ignored) {}
        }
        if (sentIds.isEmpty()) return;
        // Drop only the reports this pass sent; anything queued meanwhile stays.
        synchronized (QUEUE_LOCK) {
            JSONArray current = loadQueueLocked(ctx);
            JSONArray remaining = new JSONArray();
            for (int i = 0; i < current.length(); i++) {
                JSONObject item = current.optJSONObject(i);
                if (item == null) continue;
                if (!sentIds.contains(item.optString("report_id", ""))) {
                    remaining.put(item);
                }
            }
            saveQueueLocked(ctx, remaining);
        }
    }

    private static JSONArray loadQueueLocked(Context ctx) {
        try {
            File f = queueFile(ctx);
            if (!f.isFile() || f.length() <= 0) return new JSONArray();
            int max = (int) Math.min(f.length(), 262_144L);
            byte[] buf = new byte[max];
            int off = 0;
            try (FileInputStream fis = new FileInputStream(f)) {
                while (off < max) {
                    int n = fis.read(buf, off, max - off);
                    if (n <= 0) break;
                    off += n;
                }
            }
            String raw = new String(buf, 0, off, StandardCharsets.UTF_8).trim();
            if (raw.startsWith("[")) return new JSONArray(raw);
        } catch (Throwable ignored) {}
        return new JSONArray();
    }

    private static void saveQueueLocked(Context ctx, JSONArray arr) {
        try {
            File f = queueFile(ctx);
            File parent = f.getParentFile();
            if (parent != null && !parent.exists()) parent.mkdirs();
            if (arr.length() == 0) {
                if (f.exists()) f.delete();
                return;
            }
            File tmp = new File(parent, f.getName() + ".tmp");
            byte[] bytes = arr.toString().getBytes(StandardCharsets.UTF_8);
            try (FileOutputStream fos = new FileOutputStream(tmp, false)) {
                fos.write(bytes);
                fos.flush();
            }
            if (!tmp.renameTo(f)) {
                try (FileOutputStream fos = new FileOutputStream(f, false)) {
                    fos.write(bytes);
                    fos.flush();
                }
                tmp.delete();
            }
        } catch (Throwable ignored) {}
    }

    private static String safeStr(String s) {
        return s == null ? "" : s.trim();
    }

    public static String readLatestLogTail(Context ctx, int maxChars) {
        try {
            File f = new File(new File(ctx.getApplicationContext().getFilesDir(), "logs"), "latest.log");
            if (!f.isFile() || f.length() <= 0) return "";
            long len = f.length();
            long readLen = Math.min(len, (long) maxChars * 2L);
            byte[] buf = new byte[(int) readLen];
            try (java.io.RandomAccessFile raf = new java.io.RandomAccessFile(f, "r")) {
                raf.seek(Math.max(0L, len - readLen));
                int n = raf.read(buf);
                if (n <= 0) return "";
                String s = new String(buf, 0, n, StandardCharsets.UTF_8);
                return s.length() > maxChars ? s.substring(s.length() - maxChars) : s;
            }
        } catch (Throwable ignored) {
            return "";
        }
    }

    public static void sendManualDiagnosticsAsync(final Context ctx, final String perfJson) {
        if (ctx == null) return;
        final Context appCtx = ctx.getApplicationContext();
        Thread t = new Thread(new Runnable() {
            @Override public void run() {
                try {
                    String username = appCtx.getSharedPreferences(ACCOUNT_PREFS, Context.MODE_PRIVATE)
                            .getString(KEY_USERNAME, "Unknown");
                    String tail = readLatestLogTail(appCtx, 6000);
                    StringBuilder sb = new StringBuilder();
                    if (perfJson != null && !perfJson.trim().isEmpty()) {
                        sb.append("=== PERF SNAPSHOT ===\n").append(perfJson.trim()).append("\n\n");
                    }
                    if (!tail.isEmpty()) {
                        sb.append("=== LATEST.LOG TAIL ===\n").append(tail);
                    }
                    long nowSec = System.currentTimeMillis() / 1000L;
                    JSONObject report = new JSONObject();
                    report.put("report_id", "diag_" + nowSec + "_" + safeStr(username));
                    report.put("timestamp", nowSec);
                    report.put("username", safeStr(username).isEmpty() ? "Unknown" : safeStr(username));
                    report.put("device_hash", FreedomSecurityManager.computeDeviceHash(appCtx));
                    report.put("device_model", Build.MANUFACTURER + " " + Build.MODEL);
                    report.put("android_version", Build.VERSION.RELEASE);
                    report.put("api_level", Build.VERSION.SDK_INT);
                    report.put("app_version", BuildConfig.VERSION_NAME);
                    report.put("version_code", BuildConfig.VERSION_CODE);
                    report.put("total_ram_mb", (int) FreedomGraphicsProbe.getTotalRamMb(appCtx));
                    report.put("rss_mb", 0);
                    report.put("active_shader", FreedomGraphicsProbe.getActiveShader(appCtx));
                    report.put("graphics_tier", "android");
                    report.put("crash_type", "MANUAL_DIAG");
                    report.put("summary", "Manual FPS & Logs upload");
                    report.put("specs", FreedomGraphicsProbe.buildDeviceSpecsJson(appCtx));
                    report.put("log", sb.toString());
                    FreedomSecurityManager.apiPost(appCtx, "/api/security/crash-report", report, 6000);
                } catch (Throwable ignored) {}
            }
        }, "freedom-diag-upload");
        t.setDaemon(true);
        t.start();
    }

    public static void sendUserFeedbackAsync(
            final Context ctx,
            final String category,
            final String comment,
            final String perfJson) {
        if (ctx == null || comment == null || comment.trim().isEmpty()) return;
        final Context appCtx = ctx.getApplicationContext();
        final String cleanComment = comment.trim().length() > 500
                ? comment.trim().substring(0, 500)
                : comment.trim();
        final String cleanCat = (category == null || category.trim().isEmpty())
                ? "Other"
                : category.trim();
        Thread t = new Thread(new Runnable() {
            @Override public void run() {
                try {
                    String username = appCtx.getSharedPreferences(ACCOUNT_PREFS, Context.MODE_PRIVATE)
                            .getString(KEY_USERNAME, "Unknown");
                    String safeUser = safeStr(username).isEmpty() ? "Unknown" : safeStr(username);
                    String tail = readLatestLogTail(appCtx, 6000);
                    StringBuilder sb = new StringBuilder();
                    if (perfJson != null && !perfJson.trim().isEmpty()) {
                        sb.append("=== PERF SNAPSHOT ===\n").append(perfJson.trim()).append("\n\n");
                    }
                    if (!tail.isEmpty()) {
                        sb.append("=== LATEST.LOG TAIL ===\n").append(tail);
                    }
                    long nowSec = System.currentTimeMillis() / 1000L;
                    String summary = "[" + cleanCat + "] " + cleanComment;
                    if (summary.length() > 280) summary = summary.substring(0, 280);
                    JSONObject report = new JSONObject();
                    report.put("report_id", "fb_" + nowSec + "_" + safeUser);
                    report.put("timestamp", nowSec);
                    report.put("username", safeUser);
                    report.put("device_hash", FreedomSecurityManager.computeDeviceHash(appCtx));
                    report.put("device_model", Build.MANUFACTURER + " " + Build.MODEL);
                    report.put("android_version", Build.VERSION.RELEASE);
                    report.put("api_level", Build.VERSION.SDK_INT);
                    report.put("app_version", BuildConfig.VERSION_NAME);
                    report.put("version_code", BuildConfig.VERSION_CODE);
                    report.put("total_ram_mb", (int) FreedomGraphicsProbe.getTotalRamMb(appCtx));
                    report.put("rss_mb", 0);
                    report.put("active_shader", FreedomGraphicsProbe.getActiveShader(appCtx));
                    report.put("graphics_tier", "android");
                    report.put("crash_type", "USER_FEEDBACK");
                    report.put("issue_category", cleanCat);
                    report.put("user_comment", cleanComment);
                    report.put("summary", summary);
                    report.put("specs", FreedomGraphicsProbe.buildDeviceSpecsJson(appCtx));
                    report.put("log", sb.toString());
                    FreedomSecurityManager.apiPost(appCtx, "/api/security/crash-report", report, 6000);
                } catch (Throwable ignored) {}
            }
        }, "freedom-feedback-upload");
        t.setDaemon(true);
        t.start();
    }
}
