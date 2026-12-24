package org.freedomsmp.client;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.util.Log;
import dev.horizon.android.BuildConfig;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;

/**
 * Captures Java uncaught exceptions and surfaces both Rust native panics
 * (`files/reports/last_crash.txt`) and Java crashes on next launch.
 */
public final class FreedomCrashReporter {
    private static final String TAG = "FreedomCrashReporter";
    private static final String PREFS = "freedom_crash_reporter_prefs";
    private static final String KEY_LAUNCH_IN_PROGRESS = "launch_in_progress";
    private static final String KEY_LAST_SHOWN_TS = "last_shown_crash_ts";
    private static volatile boolean sInstalled = false;

    private FreedomCrashReporter() {}

    public static File crashFile(Context ctx) {
        return new File(new File(ctx.getApplicationContext().getFilesDir(), "reports"), "last_crash.txt");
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
            boolean crashedBeforeFirstFrame = sp.getBoolean(KEY_LAUNCH_IN_PROGRESS, false);
            long lastShown = sp.getLong(KEY_LAST_SHOWN_TS, 0L);
            return crashedBeforeFirstFrame || file.lastModified() > lastShown;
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
}
