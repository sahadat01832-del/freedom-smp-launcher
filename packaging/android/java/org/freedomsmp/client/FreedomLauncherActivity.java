package org.freedomsmp.client;

import android.Manifest;
import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.graphics.SweepGradient;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.animation.ObjectAnimator;
import android.animation.ValueAnimator;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.animation.DecelerateInterpolator;
import android.view.animation.LinearInterpolator;
import android.view.animation.OvershootInterpolator;
import android.widget.FrameLayout;
import android.text.InputFilter;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import android.view.KeyEvent;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import dev.horizon.android.BuildConfig;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.util.regex.Pattern;

/**
 * Main-process supervisor & crash-isolated launcher trampoline for Freedom SMP.
 * Runs outside `:game` so native Vulkan/OpenGL driver crashes never kill the launcher.
 * Handles:
 *  - 2-Tier Fallback Remote Config (Primary 3s -> GitHub Pages Backup 5s -> SharedPreferences cache)
 *  - Remote Controls: forced min_supported_version_code update, maintenance banner, announcements,
 *    dynamic server IP / auto-add servers, and voice relay host/port overrides
 *  - 5-Tier Auto-Graphics probing & 10-Frame Boot-Guard Sentinel
 *  - Tier 5 Hardware Notice with 1-tap "Copy Debug Log"
 *  - 1-Tap Offline Username setup (3-16 chars, A-Z/0-9/_) on first launch
 *  - Seeding bundled starter skins into the Skins wardrobe on first launch
 */
public final class FreedomLauncherActivity extends Activity {
    private static final String PREFS = "freedom_account_prefs";
    private static final String KEY_USERNAME = "offline_username";
    private static final String KEY_SKINS_SEEDED = "starter_skins_seeded_v1";
    private static final String KEY_SHADERS_EXTRACTED_VER = "preinstalled_shaders_extracted_ver";
    private static final Pattern VALID_USER = Pattern.compile("^[A-Za-z0-9_]{3,16}$");

    /**
     * Pure-Canvas 60 FPS animated progress ring with SweepGradient arc, 3 trailing
     * orbiting spark particles, soft breathing glow, monotonic forward lerp, and
     * completion emerald ripple burst + animated vector checkmark.
     */
    private static final class UpdateRingView extends View {
        private final Paint trackPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint arcPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint glowPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint sparkPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint ripplePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint checkPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF arcRect = new RectF();
        private final Path checkPath = new Path();
        private final float density;
        private SweepGradient arcShader;
        private int lastShaderSize = 0;

        private float targetProgress = 0f;
        private float visualProgress = 0f;
        private float animPhase = 0f;
        private float celebrateT = 0f;
        private int mode = 0; // 0=active, 1=success, 2=error
        private long lastFrameNs = 0L;
        private ValueAnimator animator;

        UpdateRingView(Context ctx) {
            super(ctx);
            this.density = ctx.getResources().getDisplayMetrics().density;

            trackPaint.setStyle(Paint.Style.STROKE);
            trackPaint.setStrokeWidth(9f * density);
            trackPaint.setColor(0xFF1A2940);

            arcPaint.setStyle(Paint.Style.STROKE);
            arcPaint.setStrokeWidth(9f * density);
            arcPaint.setStrokeCap(Paint.Cap.ROUND);

            glowPaint.setStyle(Paint.Style.STROKE);
            glowPaint.setStrokeWidth(16f * density);
            glowPaint.setColor(0x282DD4BF);

            sparkPaint.setStyle(Paint.Style.FILL);

            ripplePaint.setStyle(Paint.Style.STROKE);
            ripplePaint.setStrokeWidth(3f * density);

            textPaint.setColor(0xFFF8FAFC);
            textPaint.setTextAlign(Paint.Align.CENTER);
            textPaint.setTypeface(Typeface.DEFAULT_BOLD);
            textPaint.setTextSize(28f * density);

            checkPaint.setStyle(Paint.Style.STROKE);
            checkPaint.setStrokeWidth(5.5f * density);
            checkPaint.setStrokeCap(Paint.Cap.ROUND);
            checkPaint.setStrokeJoin(Paint.Join.ROUND);
            checkPaint.setColor(0xFF34D399);
        }

        void setTargetProgress(float pct) {
            float clamped = Math.max(0f, Math.min(100f, pct));
            if (clamped > targetProgress) {
                targetProgress = clamped;
            }
            if (mode != 0) return;
            invalidate();
        }

        void setModeSuccess() {
            targetProgress = 100f;
            visualProgress = 100f;
            mode = 1;
            celebrateT = 0f;
            startAnim();
            invalidate();
        }

        void setModeError() {
            mode = 2;
            invalidate();
        }

        void reset() {
            targetProgress = 0f;
            visualProgress = 0f;
            celebrateT = 0f;
            mode = 0;
            lastFrameNs = 0L;
            startAnim();
            invalidate();
        }

        void startAnim() {
            if (animator != null && animator.isRunning()) return;
            stopAnim();
            lastFrameNs = 0L;
            animator = ValueAnimator.ofFloat(0f, 1f);
            animator.setDuration(1000L);
            animator.setRepeatCount(ValueAnimator.INFINITE);
            animator.setInterpolator(new LinearInterpolator());
            animator.addUpdateListener(new ValueAnimator.AnimatorUpdateListener() {
                @Override
                public void onAnimationUpdate(ValueAnimator animation) {
                    long now = System.nanoTime();
                    float dt = lastFrameNs == 0L
                            ? 0.016f
                            : Math.min(0.05f, Math.max(0.001f, (now - lastFrameNs) / 1_000_000_000f));
                    lastFrameNs = now;
                    animPhase = (animPhase + dt * 110f) % 360f;
                    if (mode == 0 && visualProgress < targetProgress) {
                        float step = Math.max(dt * 18f, (targetProgress - visualProgress) * Math.min(1f, dt * 8f));
                        visualProgress = Math.min(targetProgress, visualProgress + step);
                    } else if (mode == 1 && celebrateT < 1f) {
                        celebrateT = Math.min(1f, celebrateT + dt * 1.45f);
                    }
                    invalidate();
                }
            });
            animator.start();
        }

        void stopAnim() {
            if (animator != null) {
                try { animator.cancel(); } catch (Throwable ignored) {}
                animator = null;
            }
            lastFrameNs = 0L;
        }

        @Override
        protected void onAttachedToWindow() {
            super.onAttachedToWindow();
            if (mode == 0 || (mode == 1 && celebrateT < 1f)) {
                startAnim();
            }
        }

        @Override
        protected void onDetachedFromWindow() {
            stopAnim();
            super.onDetachedFromWindow();
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            int w = getWidth();
            int h = getHeight();
            if (w <= 0 || h <= 0) return;

            float cx = w * 0.5f;
            float cy = h * 0.5f;
            int minDim = Math.min(w, h);
            float pad = 20f * density;
            float radius = Math.max(12f * density, (minDim * 0.5f) - pad);
            arcRect.set(cx - radius, cy - radius, cx + radius, cy + radius);

            if (arcShader == null || lastShaderSize != minDim) {
                lastShaderSize = minDim;
                arcShader = new SweepGradient(
                        cx, cy,
                        new int[]{0xFF2DD4BF, 0xFF34D399, 0xFF60A5FA, 0xFF2DD4BF},
                        new float[]{0f, 0.35f, 0.72f, 1f});
            }

            float breath = 0.5f + 0.5f * (float) Math.sin(Math.toRadians(animPhase * 1.5f));
            if (mode == 1) {
                glowPaint.setColor(Color.argb(Math.round(45 + 30 * (1f - celebrateT)), 52, 211, 153));
            } else if (mode == 2) {
                glowPaint.setColor(0x38F87171);
            } else {
                glowPaint.setColor(Color.argb(Math.round(28 + 26 * breath), 45, 212, 191));
            }
            canvas.drawCircle(cx, cy, radius, glowPaint);
            canvas.drawCircle(cx, cy, radius, trackPaint);

            if (mode == 1) {
                arcPaint.setShader(null);
                arcPaint.setColor(0xFF34D399);
                canvas.drawArc(arcRect, -90f, 360f, false, arcPaint);

                // Expanding emerald ripple burst on completion.
                if (celebrateT < 1f) {
                    float eased = 1f - (1f - celebrateT) * (1f - celebrateT);
                    float rippleR = radius + eased * 18f * density;
                    int alpha = Math.round((1f - celebrateT) * 165f);
                    ripplePaint.setColor(Color.argb(Math.max(0, alpha), 52, 211, 153));
                    canvas.drawCircle(cx, cy, rippleR, ripplePaint);
                }

                // Animated vector checkmark inside the ring.
                float ck = Math.min(1f, celebrateT * 1.8f);
                float x1 = cx - radius * 0.28f;
                float y1 = cy + radius * 0.02f;
                float x2 = cx - radius * 0.07f;
                float y2 = cy + radius * 0.23f;
                float x3 = cx + radius * 0.30f;
                float y3 = cy - radius * 0.20f;
                checkPath.reset();
                checkPath.moveTo(x1, y1);
                if (ck <= 0.42f) {
                    float t = ck / 0.42f;
                    checkPath.lineTo(x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
                } else {
                    float t = (ck - 0.42f) / 0.58f;
                    checkPath.lineTo(x2, y2);
                    checkPath.lineTo(x2 + (x3 - x2) * t, y2 + (y3 - y2) * t);
                }
                canvas.drawPath(checkPath, checkPaint);
            } else if (mode == 2) {
                arcPaint.setShader(null);
                arcPaint.setColor(0xFFF87171);
                float sweep = Math.max(24f, visualProgress * 3.6f);
                canvas.drawArc(arcRect, -90f, sweep, false, arcPaint);
                textPaint.setColor(0xFFF87171);
                float ty = cy - (textPaint.descent() + textPaint.ascent()) * 0.5f;
                canvas.drawText("!", cx, ty, textPaint);
            } else {
                float sweep = Math.max(12f, Math.min(360f, visualProgress * 3.6f));
                arcPaint.setShader(arcShader);
                canvas.save();
                canvas.rotate(animPhase - 90f, cx, cy);
                canvas.drawArc(arcRect, -animPhase, sweep, false, arcPaint);
                canvas.restore();

                // 3 orbiting spark particles trailing behind the progress tip.
                float tipDeg = -90f + sweep;
                float[] offsets = {0f, -11f, -24f};
                float[] radii = {5.2f * density, 3.6f * density, 2.3f * density};
                int[] alphas = {245, 175, 105};
                for (int i = 0; i < 3; i++) {
                    double rad = Math.toRadians(tipDeg + offsets[i]);
                    float sx = cx + radius * (float) Math.cos(rad);
                    float sy = cy + radius * (float) Math.sin(rad);
                    sparkPaint.setColor(Color.argb(alphas[i] / 3, 94, 234, 212));
                    canvas.drawCircle(sx, sy, radii[i] * 2.1f, sparkPaint);
                    sparkPaint.setColor(Color.argb(alphas[i], i == 0 ? 240 : 94, 253, i == 0 ? 250 : 212));
                    canvas.drawCircle(sx, sy, radii[i], sparkPaint);
                }

                textPaint.setColor(0xFFF8FAFC);
                int pct = Math.min(99, Math.max(0, Math.round(visualProgress)));
                String label = pct + "%";
                float ty = cy - (textPaint.descent() + textPaint.ascent()) * 0.5f;
                canvas.drawText(label, cx, ty, textPaint);
            }
        }
    }

    private FreedomGraphicsProbe.ProbeResult currentProbe;
    private FreedomRemoteConfig.Config remoteConfig;
    private boolean bypassMaintenanceOffline = false;
    private boolean optionalUpdateDismissedThisLaunch = false;
    private boolean splashAnimDone = false;
    private boolean configLoaded = false;
    private View splashRootView;
    private UpdateRingView activeUpdateRing;
    private boolean securityLockedScreen = false;
    private boolean micAskedThisLaunch = false;
    private boolean awaitingMicPermission = false;
    private FreedomGraphicsProbe.ProbeResult pendingLaunchProbe;
    private String pendingLaunchUsername;
    private FreedomRemoteConfig.Config pendingLaunchCfg;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final java.util.List<ObjectAnimator> splashAnimators = new java.util.ArrayList<>();
    private Runnable splashGateRunnable;
    private Runnable activeConnectCreep;

    private void cancelSplashAnimations() {
        for (ObjectAnimator a : splashAnimators) {
            try { a.cancel(); } catch (Throwable ignored) {}
        }
        splashAnimators.clear();
        if (splashGateRunnable != null) {
            mainHandler.removeCallbacks(splashGateRunnable);
            splashGateRunnable = null;
        }
    }

    private void cancelConnectCreep() {
        if (activeConnectCreep != null) {
            mainHandler.removeCallbacks(activeConnectCreep);
            activeConnectCreep = null;
        }
    }

    private void setUpdateKeepScreenOn(boolean keepOn) {
        try {
            if (keepOn) {
                getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        } catch (Throwable ignored) {}
    }

    @Override
    protected void onDestroy() {
        cancelSplashAnimations();
        cancelConnectCreep();
        if (activeUpdateRing != null) {
            try { activeUpdateRing.stopAnim(); } catch (Throwable ignored) {}
            activeUpdateRing = null;
        }
        setUpdateKeepScreenOn(false);
        try { FreedomGlassKit.dismissToastNow(); } catch (Throwable ignored) {}
        super.onDestroy();
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (securityLockedScreen) {
            return;
        }
        super.onBackPressed();
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        FreedomCrashReporter.install(this);
        FreedomCrashReporter.syncPendingReportsAsync(this);
        if (FreedomCrashReporter.hasPendingCrashToShow(this)) {
            showLastCrashDialogUi(FreedomCrashReporter.readLastCrash(this));
            return;
        }
        continueNormalStartup();
    }

    private void continueNormalStartup() {
        showLoadingUi("Connecting to Freedom SMP...");
        new Thread(new Runnable() {
            @Override public void run() {
                seedStarterSkinsOnce();
                extractPreinstalledShadersOnce();
                final String crashedShader = FreedomGraphicsProbe.consumeCrashedShader(FreedomLauncherActivity.this);
                final FreedomGraphicsProbe.ProbeResult resolved = FreedomGraphicsProbe.resolve(FreedomLauncherActivity.this);
                mainHandler.post(new Runnable() {
                    @Override public void run() {
                        if (isFinishing() || isDestroyed()) return;
                        if (crashedShader != null) {
                            Toast.makeText(FreedomLauncherActivity.this,
                                    "Shader reset to Vanilla OFF after crash (" + crashedShader + ")",
                                    Toast.LENGTH_LONG).show();
                        }
                        currentProbe = resolved;
                        if (currentProbe.tier == FreedomGraphicsProbe.TIER_5_UNSUPPORTED) {
                            cancelSplashAnimations();
                            showHardwareNoticeUi(currentProbe);
                            return;
                        }
                        fetchRemoteConfigAndProceed();
                    }
                });
            }
        }, "freedom-launcher-init").start();
    }

    private void showLastCrashDialogUi(final String crashText) {
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(0xFF0F1724);
        int pad = dp(18);
        root.setPadding(pad, pad, pad, pad);

        TextView title = new TextView(this);
        title.setText("Last Crash Details (Copy)");
        title.setTextColor(0xFFF87171);
        title.setTextSize(19f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        root.addView(title);

        TextView sub = new TextView(this);
        sub.setText("Freedom SMP captured the exact crash report from your previous launch. Copy and share this log so it can be fixed immediately.");
        sub.setTextColor(0xFF94A3B8);
        sub.setTextSize(12.5f);
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(4);
        subLp.bottomMargin = dp(10);
        root.addView(sub, subLp);

        ScrollView scroll = new ScrollView(this);
        GradientDrawable boxBg = new GradientDrawable();
        boxBg.setColor(0xFF0F1724);
        boxBg.setCornerRadius(dp(10));
        boxBg.setStroke(dp(1), 0xFF1E3048);
        scroll.setBackground(boxBg);
        scroll.setPadding(dp(10), dp(10), dp(10), dp(10));

        TextView logTv = new TextView(this);
        logTv.setText(crashText != null && !crashText.isEmpty() ? crashText : "(Empty crash report)");
        logTv.setTextColor(0xFFF8FAFC);
        logTv.setTextSize(11f);
        logTv.setTypeface(Typeface.MONOSPACE);
        logTv.setTextIsSelectable(true);
        scroll.addView(logTv);

        LinearLayout.LayoutParams scrollLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f);
        scrollLp.bottomMargin = dp(12);
        root.addView(scroll, scrollLp);

        LinearLayout btnRow = new LinearLayout(this);
        btnRow.setOrientation(LinearLayout.HORIZONTAL);
        btnRow.setGravity(Gravity.CENTER_VERTICAL);

        Button copyBtn = new Button(this);
        copyBtn.setText("Copy Crash Log");
        copyBtn.setAllCaps(false);
        copyBtn.setTextColor(Color.WHITE);
        GradientDrawable copyBg = new GradientDrawable();
        copyBg.setColor(0xFFF87171);
        copyBg.setCornerRadius(dp(10));
        copyBtn.setBackground(copyBg);
        copyBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                try {
                    ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                    if (cm != null) {
                        cm.setPrimaryClip(ClipData.newPlainText("Freedom SMP Crash Log", crashText));
                        Toast.makeText(FreedomLauncherActivity.this, "Crash log copied to clipboard", Toast.LENGTH_SHORT).show();
                    }
                } catch (Throwable ignored) {}
            }
        });
        LinearLayout.LayoutParams copyLp = new LinearLayout.LayoutParams(0, dp(44), 1f);
        copyLp.rightMargin = dp(10);
        btnRow.addView(copyBtn, copyLp);

        Button contBtn = new Button(this);
        contBtn.setText("Dismiss & Launch");
        contBtn.setAllCaps(false);
        contBtn.setTextColor(Color.WHITE);
        GradientDrawable contBg = new GradientDrawable();
        contBg.setColor(0xFF34D399);
        contBg.setCornerRadius(dp(10));
        contBtn.setBackground(contBg);
        contBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                FreedomCrashReporter.acknowledgeCrash(FreedomLauncherActivity.this);
                continueNormalStartup();
            }
        });
        LinearLayout.LayoutParams contLp = new LinearLayout.LayoutParams(0, dp(44), 1f);
        btnRow.addView(contBtn, contLp);

        root.addView(btnRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        setContentView(root);
    }

    private void fetchRemoteConfigAndProceed() {
        FreedomRemoteConfig.fetchAsync(this, new FreedomRemoteConfig.Callback() {
            @Override
            public void onLoaded(FreedomRemoteConfig.Config config) {
                if (isFinishing() || isDestroyed()) return;
                remoteConfig = config;
                configLoaded = true;
                // The security API URL is saved now: retry any queued crash reports.
                FreedomCrashReporter.syncPendingReportsAsync(FreedomLauncherActivity.this);
                if (splashAnimDone) {
                    handleRemoteConfigReady();
                }
            }
        });
    }

    private void handleRemoteConfigReady() {
        if (remoteConfig != null && remoteConfig.killSwitch) {
            showLauncherDisabledUi(remoteConfig.killSwitchMessage, remoteConfig.appealContact);
            return;
        }
        if (remoteConfig != null && remoteConfig.isForcedUpdateRequired(BuildConfig.VERSION_CODE)) {
            showUpdateUi(remoteConfig, true, null);
            return;
        }
        if (remoteConfig != null
                && !optionalUpdateDismissedThisLaunch
                && remoteConfig.isOptionalUpdateAvailable(BuildConfig.VERSION_CODE)
                && remoteConfig.apkDownloadUrl != null
                && remoteConfig.apkDownloadUrl.trim().startsWith("https://")) {
            showUpdateUi(remoteConfig, false, new Runnable() {
                @Override public void run() {
                    optionalUpdateDismissedThisLaunch = true;
                    handleRemoteConfigReady();
                }
            });
            return;
        }

        if (remoteConfig != null && remoteConfig.maintenance && !bypassMaintenanceOffline) {
            showMaintenanceUi(remoteConfig);
            return;
        }

        SharedPreferences sp = getSharedPreferences(PREFS, MODE_PRIVATE);
        String username = sp.getString(KEY_USERNAME, "");
        if (!VALID_USER.matcher(username).matches()) {
            showFirstLaunchUsernameUi(currentProbe, remoteConfig);
            return;
        }

        verifyLeaseAndLaunch(currentProbe, username, remoteConfig);
    }

    private void verifyLeaseAndLaunch(
            final FreedomGraphicsProbe.ProbeResult probe,
            final String username,
            final FreedomRemoteConfig.Config cfg) {
        FreedomSecurityManager.checkInAtLaunchAsync(
                this,
                username,
                cfg,
                new FreedomSecurityManager.CheckinCallback() {
                    @Override
                    public void onDecision(FreedomSecurityManager.LeaseDecision decision) {
                        if (isFinishing() || isDestroyed()) return;
                        switch (decision.type) {
                            case LAUNCHER_DISABLED:
                                showLauncherDisabledUi(decision.banReason, decision.appealContact);
                                break;
                            case FORCE_UPDATE:
                                if (cfg != null) {
                                    showUpdateUi(cfg, true, null);
                                } else {
                                    securityLockedScreen = true;
                                    showLauncherDisabledUi(
                                            "Your launcher version is outdated. Please download the latest APK.",
                                            decision.apkDownloadUrl);
                                }
                                break;
                            case REQUIRE_INTERNET_VERIFY:
                                showRequireInternetUi(probe, username, cfg);
                                break;
                            case UPDATE_BANNER_AVAILABLE:
                                if (!optionalUpdateDismissedThisLaunch
                                        && cfg != null
                                        && cfg.apkDownloadUrl != null
                                        && cfg.apkDownloadUrl.trim().startsWith("https://")) {
                                    showUpdateUi(cfg, false, new Runnable() {
                                        @Override public void run() {
                                            optionalUpdateDismissedThisLaunch = true;
                                            launchGameProcess(probe, username, cfg);
                                        }
                                    });
                                } else {
                                    launchGameProcess(probe, username, cfg);
                                }
                                break;
                            case ALLOW_SMOOTH_PLAY:
                            default:
                                launchGameProcess(probe, username, cfg);
                                break;
                        }
                    }
                });
    }

    private void showRequireInternetUi(
            final FreedomGraphicsProbe.ProbeResult probe,
            final String username,
            final FreedomRemoteConfig.Config cfg) {
        securityLockedScreen = false;
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER);
        root.setBackgroundColor(0xFF05080F);
        int pad = dp(24);
        root.setPadding(pad, pad, pad, pad);

        TextView title = new TextView(this);
        title.setText("Verification Needed");
        title.setTextColor(0xFF60A5FA);
        title.setTextSize(20f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setGravity(Gravity.CENTER);
        root.addView(title);

        TextView msg = new TextView(this);
        msg.setText("Please connect to the internet to verify your Freedom SMP Launcher");
        msg.setTextColor(0xFFF8FAFC);
        msg.setTextSize(14f);
        msg.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams mLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        mLp.topMargin = dp(10);
        mLp.bottomMargin = dp(20);
        root.addView(msg, mLp);

        Button retryBtn = new Button(this);
        retryBtn.setText("Retry");
        retryBtn.setAllCaps(false);
        retryBtn.setTextColor(0xFFF8FAFC);
        retryBtn.setTypeface(Typeface.DEFAULT_BOLD);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xFF60A5FA);
        bg.setCornerRadius(dp(12));
        retryBtn.setBackground(bg);
        retryBtn.setPadding(dp(28), dp(12), dp(28), dp(12));
        retryBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                showLoadingUi("Verifying Freedom SMP Launcher...");
                verifyLeaseAndLaunch(probe, username, cfg);
            }
        });
        root.addView(retryBtn);
        setContentView(root);
    }

    private void showLauncherDisabledUi(final String reason, final String appealContact) {
        securityLockedScreen = true;
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER);
        root.setBackgroundColor(0xFF05080F);
        int pad = dp(24);
        root.setPadding(pad, pad, pad, pad);

        TextView title = new TextView(this);
        title.setText("Freedom SMP Launcher Disabled");
        title.setTextColor(0xFFF87171);
        title.setTextSize(20f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setGravity(Gravity.CENTER);
        root.addView(title);

        TextView body = new TextView(this);
        body.setText("Reason: " + (reason != null && !reason.isEmpty() ? reason : "Disabled by administrator")
                + "\n\nAppeal Contact: " + (appealContact != null && !appealContact.isEmpty() ? appealContact : "Freedom SMP Discord"));
        body.setTextColor(0xFFF8FAFC);
        body.setTextSize(14f);
        body.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams bLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        bLp.topMargin = dp(12);
        root.addView(body, bLp);

        setContentView(root);
    }

    private void launchGameProcess(
            FreedomGraphicsProbe.ProbeResult probe,
            String username,
            FreedomRemoteConfig.Config cfg) {
        // Request RECORD_AUDIO upfront BEFORE launching HorizonActivity (NativeActivity)
        // so an Android system permission dialog never pauses/kills the game mid-session.
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED
                && !micAskedThisLaunch
                && !awaitingMicPermission) {
            micAskedThisLaunch = true;
            awaitingMicPermission = true;
            pendingLaunchProbe = probe;
            pendingLaunchUsername = username;
            pendingLaunchCfg = cfg;
            try {
                requestPermissions(
                        new String[]{Manifest.permission.RECORD_AUDIO},
                        FreedomFloatingMenu.REQ_RECORD_AUDIO);
                return;
            } catch (Throwable err) {
                awaitingMicPermission = false;
                pendingLaunchProbe = null;
                pendingLaunchUsername = null;
                pendingLaunchCfg = null;
            }
        }
        proceedToGameActivity(probe, username, cfg);
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == FreedomFloatingMenu.REQ_RECORD_AUDIO && awaitingMicPermission) {
            awaitingMicPermission = false;
            FreedomGraphicsProbe.ProbeResult p = pendingLaunchProbe;
            String u = pendingLaunchUsername;
            FreedomRemoteConfig.Config c = pendingLaunchCfg;
            pendingLaunchProbe = null;
            pendingLaunchUsername = null;
            pendingLaunchCfg = null;
            if (p != null && u != null && !isFinishing() && !isDestroyed()) {
                if (grantResults == null || grantResults.length == 0
                        || grantResults[0] != PackageManager.PERMISSION_GRANTED) {
                    Toast.makeText(this,
                            "Mic off — you can enable it anytime in Freedom SMP -> Voice.",
                            Toast.LENGTH_SHORT).show();
                }
                proceedToGameActivity(p, u, c);
            }
        }
    }

    private void proceedToGameActivity(
            FreedomGraphicsProbe.ProbeResult probe,
            String username,
            FreedomRemoteConfig.Config cfg) {
        if (probe.justDowngraded) {
            Toast.makeText(this, "Optimizing graphics for your phone...", Toast.LENGTH_LONG).show();
        } else if (cfg != null && cfg.announcement != null && !cfg.announcement.isEmpty()) {
            Toast.makeText(this, cfg.announcement, Toast.LENGTH_LONG).show();
        }
        FreedomGraphicsProbe.markBootPending(this, probe.tier);

        Intent intent = new Intent();
        intent.setClassName(this, "dev.horizon.android.HorizonActivity");
        intent.putExtra("freedom_tier", probe.tier);
        intent.putExtra("freedom_preset", probe.defaultPreset);
        intent.putExtra("freedom_username", username);
        intent.putExtra("freedom_gpu", probe.gpuRenderer);
        intent.putExtra("freedom_ram_mb", probe.totalRamMb);
        if (cfg != null) {
            intent.putExtra("freedom_remote_server_name", cfg.primaryServerName());
            intent.putExtra("freedom_remote_server_addr", cfg.primaryServerAddress());
            intent.putExtra("freedom_remote_servers_json", cfg.rawServersJson);
            intent.putExtra("freedom_voice_host", cfg.voiceHost);
            intent.putExtra("freedom_voice_port", cfg.voicePort);
            intent.putExtra("freedom_config_source", cfg.source);
            intent.putExtra("freedom_maintenance_offline", bypassMaintenanceOffline);
        }
        startActivity(intent);
        overridePendingTransition(android.R.anim.fade_in, android.R.anim.fade_out);
        finish();
    }

    private void showLoadingUi(String statusText) {
        FrameLayout root = new FrameLayout(this);
        GradientDrawable splashBg = new GradientDrawable(
                GradientDrawable.Orientation.TL_BR,
                new int[]{0xFF0A1B26, 0xFF05080F, 0xFF04070D});
        root.setBackground(splashBg);
        splashRootView = root;

        // Subtle radial cyan/gold ambient glow backdrop
        View glow = new View(this);
        GradientDrawable glowBg = new GradientDrawable(
                GradientDrawable.Orientation.TL_BR,
                new int[]{0x3360A5FA, 0x222DD4BF, 0x0005080F});
        glowBg.setGradientType(GradientDrawable.RADIAL_GRADIENT);
        glowBg.setGradientRadius(dp(300));
        glow.setBackground(glowBg);
        glow.setAlpha(0.85f);
        root.addView(glow, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        LinearLayout center = new LinearLayout(this);
        center.setOrientation(LinearLayout.VERTICAL);
        center.setGravity(Gravity.CENTER);
        int pad = dp(24);
        center.setPadding(pad, pad, pad, pad);

        // Shield Crest Container with diagonal light sweep overlay
        FrameLayout crestBox = new FrameLayout(this);
        crestBox.setClipChildren(true);
        crestBox.setLayerType(View.LAYER_TYPE_HARDWARE, null);

        ImageView logo = new ImageView(this);
        int logoRes = getResources().getIdentifier("freedom_emblem", "drawable", getPackageName());
        if (logoRes == 0) logoRes = getResources().getIdentifier("launcher_icon", "drawable", getPackageName());
        if (logoRes != 0) logo.setImageResource(logoRes);
        logo.setScaleType(ImageView.ScaleType.FIT_CENTER);
        crestBox.addView(logo, new FrameLayout.LayoutParams(dp(96), dp(96), Gravity.CENTER));

        final View sweep = new View(this);
        GradientDrawable sweepBg = new GradientDrawable(
                GradientDrawable.Orientation.TL_BR,
                new int[]{0x005EEAD4, 0x885EEAD4, 0x6660A5FA, 0x0060A5FA});
        sweep.setBackground(sweepBg);
        sweep.setRotation(25f);
        sweep.setTranslationX(-dp(130));
        sweep.setAlpha(0f);
        crestBox.addView(sweep, new FrameLayout.LayoutParams(dp(34), dp(140), Gravity.CENTER));

        LinearLayout.LayoutParams crestLp = new LinearLayout.LayoutParams(dp(104), dp(104));
        crestLp.bottomMargin = dp(14);
        center.addView(crestBox, crestLp);

        // Bold FREEDOM SMP Title + v1.0.1 subtitle
        final TextView title = new TextView(this);
        title.setText("FREEDOM SMP");
        title.setTextColor(0xFF5EEAD4);
        title.setTextSize(24);
        title.setLetterSpacing(0.14f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setAlpha(0f);
        title.setTranslationY(dp(8));
        center.addView(title);

        final TextView sub = new TextView(this);
        sub.setText(statusText + "  •  v" + BuildConfig.VERSION_NAME);
        sub.setTextColor(0xFF60A5FA);
        sub.setTextSize(12);
        sub.setTypeface(Typeface.MONOSPACE);
        sub.setAlpha(0f);
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(4);
        center.addView(sub, subLp);

        // Animated 3-bar equalizer pulse below emblem
        LinearLayout eqRow = new LinearLayout(this);
        eqRow.setOrientation(LinearLayout.HORIZONTAL);
        eqRow.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams eqLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, dp(22));
        eqLp.topMargin = dp(16);
        int[] barColors = {0xFF60A5FA, 0xFF5EEAD4, 0xFF34D399};
        for (int i = 0; i < 3; i++) {
            final View bar = new View(this);
            GradientDrawable bBg = new GradientDrawable();
            bBg.setColor(barColors[i]);
            bBg.setCornerRadius(dp(3));
            bar.setBackground(bBg);
            LinearLayout.LayoutParams bLp = new LinearLayout.LayoutParams(dp(5), dp(18));
            bLp.leftMargin = dp(4);
            bLp.rightMargin = dp(4);
            eqRow.addView(bar, bLp);

            ObjectAnimator pulse = ObjectAnimator.ofFloat(bar, "scaleY", 0.35f, 1.0f, 0.35f);
            pulse.setDuration(560);
            pulse.setStartDelay(i * 120L);
            pulse.setRepeatCount(ValueAnimator.INFINITE);
            pulse.start();
            splashAnimators.add(pulse);
        }
        center.addView(eqRow, eqLp);

        root.addView(center, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
        setContentView(root);

        // 1) Shield Crest scales 0.80 -> 1.0 (OvershootInterpolator) + fade-in 0 -> 1 (450ms)
        crestBox.setScaleX(0.80f);
        crestBox.setScaleY(0.80f);
        crestBox.setAlpha(0f);
        crestBox.animate()
                .scaleX(1.0f).scaleY(1.0f).alpha(1.0f)
                .setDuration(450)
                .setInterpolator(new OvershootInterpolator(1.35f))
                .start();

        // 2) Diagonal gold/cyan light sweep across emblem (350ms -> 850ms)
        sweep.animate()
                .alpha(0.85f)
                .translationX(dp(130))
                .setStartDelay(320)
                .setDuration(520)
                .setInterpolator(new DecelerateInterpolator())
                .withEndAction(new Runnable() {
                    @Override public void run() { sweep.setAlpha(0f); }
                })
                .start();

        // 3) Bold FREEDOM SMP title + subtitle fade in smoothly
        title.animate()
                .alpha(1f).translationY(0f)
                .setStartDelay(280)
                .setDuration(380)
                .setInterpolator(new DecelerateInterpolator())
                .start();
        sub.animate()
                .alpha(0.92f)
                .setStartDelay(420)
                .setDuration(320)
                .start();

        // 4) Complete 1.2s animation gate then crossfade (250ms) into Launcher Play screen
        splashGateRunnable = new Runnable() {
            @Override
            public void run() {
                if (isFinishing() || isDestroyed()) return;
                splashAnimDone = true;
                if (configLoaded) {
                    if (splashRootView != null) {
                        splashRootView.animate().alpha(0f).setDuration(250).withEndAction(new Runnable() {
                            @Override public void run() {
                                cancelSplashAnimations();
                                handleRemoteConfigReady();
                            }
                        }).start();
                    } else {
                        cancelSplashAnimations();
                        handleRemoteConfigReady();
                    }
                }
            }
        };
        mainHandler.postDelayed(splashGateRunnable, 1200);
    }

    private void showForcedUpdateUi(final FreedomRemoteConfig.Config cfg) {
        showUpdateUi(cfg, true, null);
    }

    private void styleStepPill(TextView pill, String baseLabel, int state) {
        // state: 0=pending, 1=active, 2=completed
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(12));
        if (state == 2) {
            pill.setText("✓ " + baseLabel);
            pill.setTextColor(0xFF34D399);
            bg.setColor(0x2434D399);
            bg.setStroke(dp(1), 0xCC34D399);
        } else if (state == 1) {
            pill.setText(baseLabel);
            pill.setTextColor(0xFF5EEAD4);
            bg.setColor(0x282DD4BF);
            bg.setStroke(dp(1), 0xCC2DD4BF);
        } else {
            pill.setText(baseLabel);
            pill.setTextColor(0xFF64748B);
            bg.setColor(0xFF111B2B);
            bg.setStroke(dp(1), 0x44475569);
        }
        pill.setBackground(bg);
    }

    private void showUpdateUi(
            final FreedomRemoteConfig.Config cfg,
            final boolean forced,
            final Runnable onLater) {
        cancelConnectCreep();
        if (activeUpdateRing != null) {
            try { activeUpdateRing.stopAnim(); } catch (Throwable ignored) {}
            activeUpdateRing = null;
        }
        securityLockedScreen = forced;
        final FrameLayout screen = new FrameLayout(this);
        screen.setBackgroundColor(0xFF05080F);

        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(0xFF05080F);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER);
        root.setPadding(dp(20), dp(20), dp(20), dp(20));

        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setGravity(Gravity.CENTER_HORIZONTAL);
        card.setPadding(dp(24), dp(24), dp(24), dp(22));
        GradientDrawable cardBg = new GradientDrawable();
        cardBg.setColor(0xFF0E1624);
        cardBg.setCornerRadius(dp(20));
        cardBg.setStroke(dp(1), 0xBB2DD4BF);
        card.setBackground(cardBg);

        ImageView logo = new ImageView(this);
        int logoRes = getResources().getIdentifier("launcher_icon", "drawable", getPackageName());
        if (logoRes != 0) logo.setImageResource(logoRes);
        LinearLayout.LayoutParams logoLp = new LinearLayout.LayoutParams(dp(58), dp(58));
        logoLp.bottomMargin = dp(10);
        card.addView(logo, logoLp);

        TextView title = new TextView(this);
        title.setText((forced ? "Required Update • v" : "Update Available • v") + cfg.latestVersionName);
        title.setTextColor(0xFFF8FAFC);
        title.setTextSize(19f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setGravity(Gravity.CENTER);
        card.addView(title);

        TextView verPill = new TextView(this);
        verPill.setText("v" + BuildConfig.VERSION_NAME + "  →  v" + cfg.latestVersionName);
        verPill.setTextColor(0xFF5EEAD4);
        verPill.setTextSize(12f);
        verPill.setTypeface(Typeface.DEFAULT_BOLD);
        verPill.setPadding(dp(12), dp(4), dp(12), dp(4));
        GradientDrawable verPillBg = new GradientDrawable();
        verPillBg.setColor(0x222DD4BF);
        verPillBg.setCornerRadius(dp(12));
        verPillBg.setStroke(dp(1), 0x662DD4BF);
        verPill.setBackground(verPillBg);
        LinearLayout.LayoutParams vpLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        vpLp.topMargin = dp(8);
        vpLp.bottomMargin = dp(14);
        card.addView(verPill, vpLp);

        LinearLayout notesBox = new LinearLayout(this);
        notesBox.setOrientation(LinearLayout.VERTICAL);
        notesBox.setPadding(dp(14), dp(10), dp(14), dp(10));
        GradientDrawable notesBg = new GradientDrawable();
        notesBg.setColor(0xFF0A111D);
        notesBg.setCornerRadius(dp(12));
        notesBg.setStroke(dp(1), 0x33475569);
        notesBox.setBackground(notesBg);

        TextView body = new TextView(this);
        String rawNotes = cfg.updateChangelog != null ? cfg.updateChangelog.trim() : "";
        if (rawNotes.isEmpty()) {
            rawNotes = forced
                    ? "This version includes required fixes and server compatibility updates."
                    : "A newer version of Freedom SMP is ready with fixes and improvements.";
        }
        body.setText(rawNotes);
        body.setTextColor(0xFFCBD5E1);
        body.setTextSize(12.5f);
        body.setMaxLines(4);
        body.setEllipsize(android.text.TextUtils.TruncateAt.END);
        body.setGravity(Gravity.CENTER);
        notesBox.addView(body, new LinearLayout.LayoutParams(
                dp(290), LinearLayout.LayoutParams.WRAP_CONTENT));
        LinearLayout.LayoutParams nbLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        nbLp.bottomMargin = dp(18);
        card.addView(notesBox, nbLp);

        // Full-Screen Centered Update Loading Overlay with 60 FPS Canvas Ring + 3-Step Stepper
        final LinearLayout overlay = new LinearLayout(this);
        overlay.setOrientation(LinearLayout.VERTICAL);
        overlay.setGravity(Gravity.CENTER);
        overlay.setBackgroundColor(0xF505080F);
        overlay.setPadding(dp(20), dp(18), dp(20), dp(18));
        overlay.setClickable(true);
        overlay.setFocusable(true);
        overlay.setVisibility(View.GONE);

        final LinearLayout ovCard = new LinearLayout(this);
        ovCard.setOrientation(LinearLayout.VERTICAL);
        ovCard.setGravity(Gravity.CENTER_HORIZONTAL);
        ovCard.setPadding(dp(22), dp(20), dp(22), dp(20));
        GradientDrawable ovCardBg = new GradientDrawable();
        ovCardBg.setColor(0xFF0E1624);
        ovCardBg.setCornerRadius(dp(20));
        ovCardBg.setStroke(dp(1), 0xBB2DD4BF);
        ovCard.setBackground(ovCardBg);

        final TextView ovTitle = new TextView(this);
        ovTitle.setText("Updating to v" + cfg.latestVersionName);
        ovTitle.setTextColor(0xFFF8FAFC);
        ovTitle.setTextSize(17.5f);
        ovTitle.setTypeface(Typeface.DEFAULT_BOLD);
        ovTitle.setGravity(Gravity.CENTER);
        ovCard.addView(ovTitle);

        // 3-step horizontal stepper pill row
        LinearLayout stepperRow = new LinearLayout(this);
        stepperRow.setOrientation(LinearLayout.HORIZONTAL);
        stepperRow.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams stepRowLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        stepRowLp.topMargin = dp(12);
        stepRowLp.bottomMargin = dp(8);

        final String[] stepNames = {"1. Download", "2. Verify", "3. Install"};
        final TextView[] stepPills = new TextView[3];
        for (int i = 0; i < 3; i++) {
            TextView pill = new TextView(this);
            pill.setTextSize(11f);
            pill.setTypeface(Typeface.DEFAULT_BOLD);
            pill.setPadding(dp(10), dp(4), dp(10), dp(4));
            styleStepPill(pill, stepNames[i], i == 0 ? 1 : 0);
            LinearLayout.LayoutParams pLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            if (i > 0) pLp.leftMargin = dp(6);
            stepperRow.addView(pill, pLp);
            stepPills[i] = pill;
        }
        ovCard.addView(stepperRow, stepRowLp);

        final UpdateRingView ringView = new UpdateRingView(this);
        activeUpdateRing = ringView;
        LinearLayout.LayoutParams ringLp = new LinearLayout.LayoutParams(dp(168), dp(168));
        ringLp.topMargin = dp(2);
        ringLp.bottomMargin = dp(4);
        ovCard.addView(ringView, ringLp);

        final TextView progStage = new TextView(this);
        progStage.setText("Connecting to update server...");
        progStage.setTextColor(0xFF5EEAD4);
        progStage.setTextSize(14f);
        progStage.setTypeface(Typeface.DEFAULT_BOLD);
        progStage.setGravity(Gravity.CENTER);
        ovCard.addView(progStage);

        final TextView progDetail = new TextView(this);
        progDetail.setText("Preparing download...");
        progDetail.setTextColor(0xFFCBD5E1);
        progDetail.setTextSize(12f);
        progDetail.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams detLp = new LinearLayout.LayoutParams(
                dp(290), LinearLayout.LayoutParams.WRAP_CONTENT);
        detLp.topMargin = dp(4);
        ovCard.addView(progDetail, detLp);

        final TextView progHint = new TextView(this);
        progHint.setText("Please keep this screen open while updating.");
        progHint.setTextColor(0xFF64748B);
        progHint.setTextSize(11f);
        progHint.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams hintLp = new LinearLayout.LayoutParams(
                dp(290), LinearLayout.LayoutParams.WRAP_CONTENT);
        hintLp.topMargin = dp(6);
        ovCard.addView(progHint, hintLp);

        LinearLayout ovBtns = new LinearLayout(this);
        ovBtns.setOrientation(LinearLayout.HORIZONTAL);
        ovBtns.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams ovBtnsLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        ovBtnsLp.topMargin = dp(14);

        final Button ovPermBtn = new Button(this);
        ovPermBtn.setText("Grant Permission");
        ovPermBtn.setTextColor(0xFF041418);
        ovPermBtn.setTypeface(Typeface.DEFAULT_BOLD);
        ovPermBtn.setAllCaps(false);
        GradientDrawable permBg = new GradientDrawable();
        permBg.setColor(0xFFF5B82E);
        permBg.setCornerRadius(dp(10));
        ovPermBtn.setBackground(permBg);
        ovPermBtn.setPadding(dp(14), dp(9), dp(14), dp(9));
        ovPermBtn.setVisibility(View.GONE);
        ovPermBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                try {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                        Intent permIntent = new Intent(
                                android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                Uri.parse("package:" + getPackageName()));
                        startActivity(permIntent);
                    }
                } catch (Throwable ignored) {}
            }
        });
        LinearLayout.LayoutParams permLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        permLp.rightMargin = dp(8);
        ovBtns.addView(ovPermBtn, permLp);

        final Button ovActionBtn = new Button(this);
        ovActionBtn.setText("Retry Download");
        ovActionBtn.setTextColor(0xFFF8FAFC);
        ovActionBtn.setTypeface(Typeface.DEFAULT_BOLD);
        ovActionBtn.setAllCaps(false);
        GradientDrawable ovBtnBg = new GradientDrawable(
                GradientDrawable.Orientation.LEFT_RIGHT,
                new int[]{0xFF0D9488, 0xFF0284C7});
        ovBtnBg.setCornerRadius(dp(10));
        ovActionBtn.setBackground(ovBtnBg);
        ovActionBtn.setPadding(dp(18), dp(9), dp(18), dp(9));
        ovActionBtn.setVisibility(View.GONE);
        ovBtns.addView(ovActionBtn);
        ovCard.addView(ovBtns, ovBtnsLp);

        final Button browserFallbackBtn = new Button(this);
        browserFallbackBtn.setText("Open in Browser");
        browserFallbackBtn.setTextColor(0xFF94A3B8);
        browserFallbackBtn.setAllCaps(false);
        browserFallbackBtn.setTextSize(11.5f);
        browserFallbackBtn.setBackgroundColor(Color.TRANSPARENT);
        browserFallbackBtn.setPadding(dp(12), dp(6), dp(12), dp(4));
        browserFallbackBtn.setVisibility(View.GONE);
        browserFallbackBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                final String url = cfg.apkDownloadUrl != null ? cfg.apkDownloadUrl.trim() : "";
                if (url.startsWith("https://")) {
                    try {
                        startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
                    } catch (Throwable ignored) {}
                }
            }
        });
        ovCard.addView(browserFallbackBtn);

        overlay.addView(ovCard, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        LinearLayout actionRow = new LinearLayout(this);
        actionRow.setOrientation(LinearLayout.HORIZONTAL);
        actionRow.setGravity(Gravity.CENTER);

        final Button downloadBtn = new Button(this);
        downloadBtn.setText("Update Now");
        downloadBtn.setTextColor(0xFFF8FAFC);
        downloadBtn.setTypeface(Typeface.DEFAULT_BOLD);
        downloadBtn.setAllCaps(false);
        GradientDrawable btnBg = new GradientDrawable(
                GradientDrawable.Orientation.LEFT_RIGHT,
                new int[]{0xFF0D9488, 0xFF0284C7});
        btnBg.setCornerRadius(dp(12));
        downloadBtn.setBackground(btnBg);
        downloadBtn.setPadding(dp(24), dp(11), dp(24), dp(11));
        actionRow.addView(downloadBtn);

        if (!forced && onLater != null) {
            Button laterBtn = new Button(this);
            laterBtn.setText("Later");
            laterBtn.setTextColor(0xFFCBD5E1);
            laterBtn.setTypeface(Typeface.DEFAULT_BOLD);
            laterBtn.setAllCaps(false);
            GradientDrawable laterBg = new GradientDrawable();
            laterBg.setColor(0xFF162235);
            laterBg.setCornerRadius(dp(12));
            laterBg.setStroke(dp(1), 0x4494A3B8);
            laterBtn.setBackground(laterBg);
            laterBtn.setPadding(dp(20), dp(11), dp(20), dp(11));
            laterBtn.setOnClickListener(new View.OnClickListener() {
                @Override public void onClick(View v) {
                    cancelConnectCreep();
                    setUpdateKeepScreenOn(false);
                    if (activeUpdateRing != null) {
                        try { activeUpdateRing.stopAnim(); } catch (Throwable ignored) {}
                    }
                    onLater.run();
                }
            });
            LinearLayout.LayoutParams laterLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            laterLp.leftMargin = dp(10);
            actionRow.addView(laterBtn, laterLp);
        }

        final java.util.concurrent.atomic.AtomicBoolean updateRunning = new java.util.concurrent.atomic.AtomicBoolean(false);
        final java.io.File readyApkFile = new java.io.File(new java.io.File(getFilesDir(), "updates"), "freedom_update.apk");
        final boolean[] installReady = {false};

        final java.util.concurrent.atomic.AtomicInteger currentStep = new java.util.concurrent.atomic.AtomicInteger(0);
        final Runnable applyStepper = new Runnable() {
            @Override public void run() {
                int s = currentStep.get();
                for (int i = 0; i < 3; i++) {
                    int pillState = s >= 3 ? 2 : (i < s ? 2 : (i == s ? 1 : 0));
                    styleStepPill(stepPills[i], stepNames[i], pillState);
                }
            }
        };

        final Runnable startDownload = new Runnable() {
            @Override
            public void run() {
                final String url = cfg.apkDownloadUrl != null ? cfg.apkDownloadUrl.trim() : "";
                if (!url.startsWith("https://")) {
                    Toast.makeText(FreedomLauncherActivity.this, "Blocked non-HTTPS update URL", Toast.LENGTH_LONG).show();
                    return;
                }
                if (!url.toLowerCase(java.util.Locale.ROOT).contains(".apk")) {
                    try {
                        startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
                    } catch (Throwable e) {
                        Toast.makeText(FreedomLauncherActivity.this,
                                "Open in browser: " + url, Toast.LENGTH_LONG).show();
                    }
                    return;
                }
                if (!updateRunning.compareAndSet(false, true)) return;
                cancelConnectCreep();
                installReady[0] = false;
                setUpdateKeepScreenOn(true);
                downloadBtn.setEnabled(false);
                downloadBtn.setText("Updating...");
                overlay.setVisibility(View.VISIBLE);
                ovPermBtn.setVisibility(View.GONE);
                ovActionBtn.setVisibility(View.GONE);
                browserFallbackBtn.setVisibility(View.GONE);
                ovTitle.setText("Updating to v" + cfg.latestVersionName);
                currentStep.set(0);
                applyStepper.run();
                ringView.reset();
                ringView.setTargetProgress(1f);
                progStage.setTextColor(0xFF5EEAD4);
                progStage.setText("Connecting to update server...");
                progDetail.setText("Preparing Freedom SMP v" + cfg.latestVersionName + "...");
                progHint.setText("Please keep this screen open while updating.");

                // Smooth creep 1% -> 4% while connecting so the ring feels alive immediately.
                final float[] connectPct = {1f};
                activeConnectCreep = new Runnable() {
                    @Override public void run() {
                        if (isFinishing() || isDestroyed() || !updateRunning.get()) return;
                        if (connectPct[0] < 4f) {
                            connectPct[0] = Math.min(4f, connectPct[0] + 0.5f);
                            ringView.setTargetProgress(connectPct[0]);
                            mainHandler.postDelayed(this, 180L);
                        }
                    }
                };
                mainHandler.postDelayed(activeConnectCreep, 180L);

                new Thread(new Runnable() {
                    @Override public void run() {
                        java.io.File outDir = new java.io.File(getFilesDir(), "updates");
                        if (!outDir.exists()) outDir.mkdirs();
                        java.io.File part = new java.io.File(outDir, "freedom_update.apk.part");
                        java.io.File dst = new java.io.File(outDir, "freedom_update.apk");
                        java.net.HttpURLConnection conn = null;
                        try {
                            conn = (java.net.HttpURLConnection) new java.net.URL(url).openConnection();
                            conn.setConnectTimeout(15000);
                            conn.setReadTimeout(60000);
                            conn.setInstanceFollowRedirects(true);
                            int code = conn.getResponseCode();
                            if (code < 200 || code >= 300) throw new java.io.IOException("HTTP " + code);
                            final long expectedLen = conn.getContentLengthLong();
                            java.security.MessageDigest md = java.security.MessageDigest.getInstance("SHA-256");
                            long total = 0L;
                            long startMs = System.currentTimeMillis();
                            long lastPostMs = 0L;
                            float maxTarget = 4f;
                            try (java.io.InputStream is = conn.getInputStream();
                                 java.io.FileOutputStream fos = new java.io.FileOutputStream(part)) {
                                byte[] buf = new byte[65536];
                                int n;
                                while ((n = is.read(buf)) > 0) {
                                    total += n;
                                    if (total > 256L * 1024L * 1024L) throw new java.io.IOException("APK too large");
                                    md.update(buf, 0, n);
                                    fos.write(buf, 0, n);
                                    long nowMs = System.currentTimeMillis();
                                    if (nowMs - lastPostMs >= 90L || (expectedLen > 0L && total >= expectedLen)) {
                                        lastPostMs = nowMs;
                                        final long fTotal = total;
                                        final double elapsedS = Math.max(0.15, (nowMs - startMs) / 1000.0);
                                        final double speedBytes = fTotal / elapsedS;
                                        final double speedMb = speedBytes / 1048576.0;
                                        final float mapped;
                                        if (expectedLen > 0L) {
                                            float frac = Math.min(1f, (float) fTotal / (float) expectedLen);
                                            mapped = 4f + 82f * frac;
                                        } else {
                                            double mb = fTotal / 1048576.0;
                                            mapped = 4f + 76f * (1f - (float) Math.exp(-mb / 28.0));
                                        }
                                        if (mapped > maxTarget) maxTarget = mapped;
                                        final float fTarget = maxTarget;
                                        final long etaS = (expectedLen > fTotal && speedBytes > 1024.0)
                                                ? Math.max(1L, Math.round((expectedLen - fTotal) / speedBytes))
                                                : -1L;
                                        runOnUiThread(new Runnable() {
                                            @Override public void run() {
                                                if (isFinishing() || isDestroyed()) return;
                                                cancelConnectCreep();
                                                ringView.setTargetProgress(fTarget);
                                                progStage.setText("Downloading Update...");
                                                if (expectedLen > 0L) {
                                                    String etaTxt = etaS > 0L ? ("  •  ~" + etaS + "s left") : "";
                                                    progDetail.setText(String.format(java.util.Locale.US,
                                                            "%.1f / %.1f MB  •  %.1f MB/s%s",
                                                            fTotal / 1048576.0, expectedLen / 1048576.0, speedMb, etaTxt));
                                                } else {
                                                    progDetail.setText(String.format(java.util.Locale.US,
                                                            "%.1f MB downloaded  •  %.1f MB/s",
                                                            fTotal / 1048576.0, speedMb));
                                                }
                                            }
                                        });
                                    }
                                }
                                fos.flush();
                            }
                            if (total == 0L || (expectedLen > 0L && total != expectedLen)) {
                                throw new java.io.IOException("Incomplete download");
                            }
                            runOnUiThread(new Runnable() {
                                @Override public void run() {
                                    if (isFinishing() || isDestroyed()) return;
                                    cancelConnectCreep();
                                    currentStep.set(1);
                                    applyStepper.run();
                                    ringView.setTargetProgress(90f);
                                    progStage.setTextColor(0xFF5EEAD4);
                                    progStage.setText("Verifying Security Checksum...");
                                    progDetail.setText("Checking SHA-256 & APK signature...");
                                }
                            });
                            if (cfg.apkSha256 != null && cfg.apkSha256.length() == 64) {
                                byte[] dig = md.digest();
                                StringBuilder hex = new StringBuilder(dig.length * 2);
                                for (byte b : dig) hex.append(String.format("%02x", b & 0xff));
                                if (!cfg.apkSha256.equalsIgnoreCase(hex.toString())) {
                                    throw new SecurityException("SHA-256 mismatch");
                                }
                            }
                            runOnUiThread(new Runnable() {
                                @Override public void run() {
                                    if (isFinishing() || isDestroyed()) return;
                                    ringView.setTargetProgress(96f);
                                    progDetail.setText("Finalizing update package...");
                                }
                            });
                            if (dst.exists()) dst.delete();
                            if (!part.renameTo(dst)) throw new java.io.IOException("Rename failed");
                            runOnUiThread(new Runnable() {
                                @Override public void run() {
                                    if (isFinishing() || isDestroyed()) return;
                                    cancelConnectCreep();
                                    updateRunning.set(false);
                                    installReady[0] = true;
                                    setUpdateKeepScreenOn(false);
                                    boolean needsUnknownPerm = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                                            && !getPackageManager().canRequestPackageInstalls();
                                    currentStep.set(needsUnknownPerm ? 2 : 3);
                                    applyStepper.run();
                                    ringView.setModeSuccess();
                                    progStage.setTextColor(0xFF34D399);
                                    ovActionBtn.setText("Open Installer");
                                    ovActionBtn.setVisibility(View.VISIBLE);
                                    browserFallbackBtn.setVisibility(View.VISIBLE);
                                    downloadBtn.setEnabled(true);
                                    downloadBtn.setText("Open Installer");
                                    if (needsUnknownPerm) {
                                        progStage.setText("Permission Needed to Install");
                                        progDetail.setText("Step 3: Allow 'Install unknown apps', then tap Install");
                                        progHint.setText("Return here after enabling permission and tap Open Installer.");
                                        ovPermBtn.setVisibility(View.VISIBLE);
                                    } else {
                                        progStage.setText("Ready to Install!");
                                        progDetail.setText("Tap \"Install\" on the popup to finish");
                                        progHint.setText("If you cancelled the popup, tap Open Installer below.");
                                        ovPermBtn.setVisibility(View.GONE);
                                        dev.horizon.android.HorizonActivity.installApk(
                                                FreedomLauncherActivity.this, dst.getAbsolutePath());
                                    }
                                }
                            });
                        } catch (final Throwable t) {
                            try { part.delete(); } catch (Throwable ignored) {}
                            runOnUiThread(new Runnable() {
                                @Override public void run() {
                                    if (isFinishing() || isDestroyed()) return;
                                    cancelConnectCreep();
                                    updateRunning.set(false);
                                    installReady[0] = false;
                                    setUpdateKeepScreenOn(false);
                                    ringView.setModeError();
                                    progStage.setTextColor(0xFFF87171);
                                    progStage.setText("Update Download Failed");
                                    progDetail.setText(t.getMessage() != null ? t.getMessage() : "Network error");
                                    progHint.setText("Check internet connection and retry, or open in browser.");
                                    ovPermBtn.setVisibility(View.GONE);
                                    ovActionBtn.setText("Retry Download");
                                    ovActionBtn.setVisibility(View.VISIBLE);
                                    browserFallbackBtn.setVisibility(View.VISIBLE);
                                    downloadBtn.setEnabled(true);
                                    downloadBtn.setText("Retry Download");
                                    Toast.makeText(FreedomLauncherActivity.this,
                                            "Update failed: " + t.getMessage(),
                                            Toast.LENGTH_LONG).show();
                                }
                            });
                        } finally {
                            if (conn != null) try { conn.disconnect(); } catch (Throwable ignored) {}
                        }
                    }
                }, "freedom-update-download").start();
            }
        };

        ovActionBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (installReady[0] && readyApkFile.isFile() && readyApkFile.length() > 0L) {
                    boolean needsUnknownPerm = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                            && !getPackageManager().canRequestPackageInstalls();
                    if (needsUnknownPerm) {
                        progStage.setTextColor(0xFFF5B82E);
                        progStage.setText("Permission Needed to Install");
                        progDetail.setText("Step 3: Allow 'Install unknown apps', then tap Install");
                        ovPermBtn.setVisibility(View.VISIBLE);
                        currentStep.set(2);
                        applyStepper.run();
                        return;
                    }
                    ovPermBtn.setVisibility(View.GONE);
                    currentStep.set(3);
                    applyStepper.run();
                    progStage.setTextColor(0xFF34D399);
                    progStage.setText("Opening Installer...");
                    progDetail.setText("Tap \"Install\" on the popup to finish");
                    dev.horizon.android.HorizonActivity.installApk(
                            FreedomLauncherActivity.this, readyApkFile.getAbsolutePath());
                } else {
                    startDownload.run();
                }
            }
        });
        downloadBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (installReady[0] && readyApkFile.isFile() && readyApkFile.length() > 0L) {
                    overlay.setVisibility(View.VISIBLE);
                    ovActionBtn.performClick();
                } else {
                    startDownload.run();
                }
            }
        });
        card.addView(actionRow);

        root.addView(card, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        scroll.addView(root);
        screen.addView(scroll, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
        screen.addView(overlay, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
        setContentView(screen);
    }

    private void showMaintenanceUi(final FreedomRemoteConfig.Config cfg) {
        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(0xFF05080F);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER);
        root.setPadding(dp(24), dp(24), dp(24), dp(24));

        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setGravity(Gravity.CENTER_HORIZONTAL);
        card.setPadding(dp(24), dp(24), dp(24), dp(24));
        GradientDrawable cardBg = new GradientDrawable();
        cardBg.setColor(0xFF0F1724);
        cardBg.setCornerRadius(dp(18));
        cardBg.setStroke(dp(1), 0xCC60A5FA);
        card.setBackground(cardBg);

        TextView badge = new TextView(this);
        badge.setText("MAINTENANCE NOTICE");
        badge.setTextColor(0xFF60A5FA);
        badge.setTextSize(12);
        badge.setTypeface(Typeface.DEFAULT_BOLD);
        card.addView(badge);

        TextView title = new TextView(this);
        title.setText("Freedom SMP Server Maintenance");
        title.setTextColor(0xFFF87171);
        title.setTextSize(19);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams tLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        tLp.topMargin = dp(6);
        card.addView(title, tLp);

        TextView msg = new TextView(this);
        msg.setText(cfg.maintenanceMessage);
        msg.setTextColor(0xFFF8FAFC);
        msg.setTextSize(14);
        msg.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams mLp = new LinearLayout.LayoutParams(dp(320), LinearLayout.LayoutParams.WRAP_CONTENT);
        mLp.topMargin = dp(10);
        mLp.bottomMargin = dp(18);
        card.addView(msg, mLp);

        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER);

        Button retryBtn = new Button(this);
        retryBtn.setText("Check Again");
        retryBtn.setTextColor(0xFFF8FAFC);
        retryBtn.setTypeface(Typeface.DEFAULT_BOLD);
        GradientDrawable rBg = new GradientDrawable();
        rBg.setColor(0xFFF87171);
        rBg.setCornerRadius(dp(10));
        retryBtn.setBackground(rBg);
        retryBtn.setPadding(dp(18), dp(10), dp(18), dp(10));
        retryBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                showLoadingUi("Checking server status...");
                fetchRemoteConfigAndProceed();
            }
        });

        Button offlineBtn = new Button(this);
        offlineBtn.setText("Play Offline");
        offlineBtn.setTextColor(Color.WHITE);
        GradientDrawable oBg = new GradientDrawable();
        oBg.setColor(0xFF1E3048);
        oBg.setCornerRadius(dp(10));
        offlineBtn.setBackground(oBg);
        offlineBtn.setPadding(dp(18), dp(10), dp(18), dp(10));
        LinearLayout.LayoutParams oLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        oLp.leftMargin = dp(12);
        offlineBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                bypassMaintenanceOffline = true;
                handleRemoteConfigReady();
            }
        });

        row.addView(retryBtn);
        row.addView(offlineBtn, oLp);
        card.addView(row);

        root.addView(card, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        scroll.addView(root);
        setContentView(scroll);
    }

    private void showFirstLaunchUsernameUi(
            final FreedomGraphicsProbe.ProbeResult probe,
            final FreedomRemoteConfig.Config cfg) {
        if (getWindow() != null) {
            getWindow().setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        }
        int screenHDp = getResources().getConfiguration().screenHeightDp;
        boolean compactHeight = screenHDp > 0 && screenHDp < 420;

        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(true);
        scroll.setBackgroundColor(0xFF05080F);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        // Align TOP|CENTER_HORIZONTAL so soft keyboard resize on 720p landscape
        // never clips or pushes the username input / Continue button off-screen.
        root.setGravity(Gravity.TOP | Gravity.CENTER_HORIZONTAL);
        root.setBackgroundColor(0xFF05080F);
        int pad = dp(compactHeight ? 10 : 14);
        root.setPadding(pad, dp(compactHeight ? 12 : 24), pad, dp(compactHeight ? 18 : 24));

        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setGravity(Gravity.CENTER_HORIZONTAL);
        card.setPadding(dp(compactHeight ? 14 : 18), dp(compactHeight ? 10 : 14),
                dp(compactHeight ? 14 : 18), dp(compactHeight ? 10 : 14));
        GradientDrawable cardBg = new GradientDrawable();
        cardBg.setColor(0xFF0F1724);
        cardBg.setCornerRadius(dp(16));
        cardBg.setStroke(dp(1), 0x66F5B82E);
        card.setBackground(cardBg);

        ImageView logo = new ImageView(this);
        int logoRes = getResources().getIdentifier("launcher_icon", "drawable", getPackageName());
        if (logoRes != 0) logo.setImageResource(logoRes);
        int logoSz = dp(compactHeight ? 32 : 44);
        LinearLayout.LayoutParams logoLp = new LinearLayout.LayoutParams(logoSz, logoSz);
        logoLp.bottomMargin = dp(compactHeight ? 4 : 6);
        card.addView(logo, logoLp);

        TextView title = new TextView(this);
        title.setText("Welcome to Freedom SMP");
        title.setTextColor(0xFFF87171);
        title.setTextSize(compactHeight ? 16 : 18);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setGravity(Gravity.CENTER);
        card.addView(title, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        if (cfg != null && cfg.announcement != null && !cfg.announcement.isEmpty()) {
            TextView ann = new TextView(this);
            ann.setText(cfg.announcement);
            ann.setTextColor(0xFF60A5FA);
            ann.setTextSize(10.5f);
            ann.setGravity(Gravity.CENTER);
            ann.setSingleLine(false);
            ann.setMaxLines(3);
            ann.setEllipsize(android.text.TextUtils.TruncateAt.END);
            ann.setPadding(dp(8), dp(4), dp(8), dp(4));
            GradientDrawable annBg = new GradientDrawable();
            annBg.setColor(0x2260A5FA);
            annBg.setCornerRadius(dp(8));
            annBg.setStroke(dp(1), 0x4460A5FA);
            ann.setBackground(annBg);
            LinearLayout.LayoutParams aLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            aLp.topMargin = dp(6);
            card.addView(ann, aLp);
        }

        TextView sub = new TextView(this);
        sub.setText("Choose your player name (3–16 chars: A-Z, 0-9, _) • No Microsoft account required.");
        sub.setTextColor(0xFF94A3B8);
        sub.setTextSize(compactHeight ? 11 : 12);
        sub.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(4);
        subLp.bottomMargin = dp(compactHeight ? 8 : 10);
        card.addView(sub, subLp);

        // Responsive side-by-side row so EditText + Continue button fit cleanly at 720p landscape.
        LinearLayout inputRow = new LinearLayout(this);
        inputRow.setOrientation(LinearLayout.HORIZONTAL);
        inputRow.setGravity(Gravity.CENTER_VERTICAL);

        final EditText input = new EditText(this);
        input.setHint("e.g. FreedomPlayer");
        input.setHintTextColor(0xFF7D8DA3);
        input.setTextColor(Color.WHITE);
        input.setSingleLine(true);
        input.setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        input.setFilters(new InputFilter[]{new InputFilter.LengthFilter(16)});
        input.setPadding(dp(12), dp(9), dp(12), dp(9));
        GradientDrawable inputBg = new GradientDrawable();
        inputBg.setColor(0xFF05080F);
        inputBg.setCornerRadius(dp(10));
        inputBg.setStroke(dp(1), 0x8860A5FA);
        input.setBackground(inputBg);
        LinearLayout.LayoutParams inLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        inLp.rightMargin = dp(8);
        inputRow.addView(input, inLp);

        final Button playBtn = new Button(this);
        playBtn.setText("Continue");
        playBtn.setTextColor(0xFF03110F);
        playBtn.setTypeface(Typeface.DEFAULT_BOLD);
        playBtn.setAllCaps(false);
        playBtn.setTextSize(12f);
        playBtn.setLetterSpacing(0.02f);
        playBtn.setStateListAnimator(null);
        GradientDrawable btnBg = new GradientDrawable(
                GradientDrawable.Orientation.LEFT_RIGHT,
                new int[]{0xFF5EEAD4, 0xFF2DD4BF});
        btnBg.setCornerRadius(dp(11));
        playBtn.setBackground(btnBg);
        playBtn.setPadding(dp(18), dp(10), dp(18), dp(10));
        FreedomGlassKit.attachPressAnim(playBtn);
        playBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                String name = input.getText().toString().trim();
                if (!VALID_USER.matcher(name).matches()) {
                    Toast.makeText(FreedomLauncherActivity.this,
                            "Use 3–16 characters (letters, numbers, underscore only)", Toast.LENGTH_SHORT).show();
                    return;
                }
                getSharedPreferences(PREFS, MODE_PRIVATE).edit().putString(KEY_USERNAME, name).apply();
                new org.pumpkinvoice.app.VoicePrefs(FreedomLauncherActivity.this).setUsername(name);
                launchGameProcess(probe, name, cfg);
            }
        });
        inputRow.addView(playBtn, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        input.setOnEditorActionListener(new TextView.OnEditorActionListener() {
            @Override
            public boolean onEditorAction(TextView v, int actionId, KeyEvent event) {
                if (actionId == EditorInfo.IME_ACTION_DONE
                        || (event != null && event.getKeyCode() == KeyEvent.KEYCODE_ENTER
                        && event.getAction() == KeyEvent.ACTION_DOWN)) {
                    playBtn.performClick();
                    return true;
                }
                return false;
            }
        });

        card.addView(inputRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        // Clean, non-intrusive Terms of Service notice (no checkbox friction)
        TextView tosLine = new TextView(this);
        String tosFull = "By continuing, you agree to our Terms of Service";
        android.text.SpannableString tosSpan = new android.text.SpannableString(tosFull);
        int tosStart = tosFull.indexOf("Terms of Service");
        if (tosStart >= 0) {
            tosSpan.setSpan(new android.text.style.ForegroundColorSpan(0xFF60A5FA),
                    tosStart, tosStart + "Terms of Service".length(),
                    android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            tosSpan.setSpan(new android.text.style.UnderlineSpan(),
                    tosStart, tosStart + "Terms of Service".length(),
                    android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        tosLine.setText(tosSpan);
        tosLine.setTextColor(0xFF94A3B8);
        tosLine.setTextSize(10.5f);
        tosLine.setGravity(Gravity.CENTER);
        tosLine.setPadding(dp(4), dp(compactHeight ? 8 : 12), dp(4), dp(2));
        tosLine.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { showTermsOfServiceDialog(); }
        });
        card.addView(tosLine, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        int maxCardW = Math.min(dp(500), Math.max(dp(280), getResources().getDisplayMetrics().widthPixels - dp(24)));
        root.addView(card, new LinearLayout.LayoutParams(maxCardW, LinearLayout.LayoutParams.WRAP_CONTENT));
        scroll.addView(root, new ScrollView.LayoutParams(
                ScrollView.LayoutParams.MATCH_PARENT, ScrollView.LayoutParams.WRAP_CONTENT));
        setContentView(scroll);
    }

    private void showTermsOfServiceDialog() {
        final android.app.Dialog dialog = new android.app.Dialog(this);
        dialog.requestWindowFeature(android.view.Window.FEATURE_NO_TITLE);
        if (dialog.getWindow() != null) {
            dialog.getWindow().setBackgroundDrawable(
                    new android.graphics.drawable.ColorDrawable(android.graphics.Color.TRANSPARENT));
        }

        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(20), dp(18), dp(20), dp(16));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xF50B1120);
        bg.setCornerRadius(dp(16));
        bg.setStroke(dp(1), 0x8860A5FA);
        box.setBackground(bg);

        TextView title = new TextView(this);
        title.setText("Terms of Service");
        title.setTextColor(0xFF5EEAD4);
        title.setTextSize(16f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        box.addView(title);

        ScrollView sv = new ScrollView(this);
        TextView body = new TextView(this);
        body.setText(
                "Welcome to Freedom SMP!\n\n"
                        + "By playing through the Freedom SMP Launcher, you agree to these simple terms:\n\n"
                        + "• We collect basic app, device performance, crash, and gameplay activity data "
                        + "solely to improve game performance, stability, and your overall experience.\n"
                        + "• We never access your personal files, photos, or passwords.\n"
                        + "• Play fairly and respect other players on the server.\n"
                        + "• You may stop using the launcher at any time."
        );
        body.setTextColor(0xFFF8FAFC);
        body.setTextSize(12.5f);
        body.setLineSpacing(dp(3), 1.0f);
        body.setPadding(0, dp(10), 0, dp(14));
        sv.addView(body);
        LinearLayout.LayoutParams svLp = new LinearLayout.LayoutParams(
                Math.min(dp(420), (int) (getResources().getDisplayMetrics().widthPixels * 0.85f)),
                LinearLayout.LayoutParams.WRAP_CONTENT);
        box.addView(sv, svLp);

        Button closeBtn = new Button(this);
        closeBtn.setText("Got It");
        closeBtn.setTextColor(0xFFF8FAFC);
        closeBtn.setTypeface(Typeface.DEFAULT_BOLD);
        closeBtn.setAllCaps(false);
        GradientDrawable btnBg = new GradientDrawable();
        btnBg.setColor(0xFFF87171);
        btnBg.setCornerRadius(dp(10));
        closeBtn.setBackground(btnBg);
        closeBtn.setPadding(dp(18), dp(8), dp(18), dp(8));
        closeBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { dialog.dismiss(); }
        });
        LinearLayout.LayoutParams bLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        box.addView(closeBtn, bLp);

        dialog.setContentView(box);
        dialog.setCanceledOnTouchOutside(true);
        dialog.show();
    }

    private void showHardwareNoticeUi(FreedomGraphicsProbe.ProbeResult probe) {
        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(0xFF05080F);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER_HORIZONTAL);
        int pad = dp(24);
        root.setPadding(pad, pad, pad, pad);

        TextView title = new TextView(this);
        title.setText("Freedom SMP • Hardware Notice");
        title.setTextColor(0xFFF87171);
        title.setTextSize(20);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        root.addView(title);

        TextView body = new TextView(this);
        body.setText("Your device's graphics driver could not complete startup on safe tiers.\n"
                + "Freedom SMP stopped auto-relaunch to prevent a crash loop.\n\n"
                + FreedomGraphicsProbe.buildDebugLog(this));
        body.setTextColor(0xFFF8FAFC);
        body.setTextSize(13);
        LinearLayout.LayoutParams bLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        bLp.topMargin = dp(12);
        bLp.bottomMargin = dp(16);
        root.addView(body, bLp);

        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER);

        Button copyBtn = new Button(this);
        copyBtn.setText("Copy Debug Log");
        copyBtn.setTextColor(0xFFF8FAFC);
        GradientDrawable copyBg = new GradientDrawable();
        copyBg.setColor(0xFFF87171);
        copyBg.setCornerRadius(dp(10));
        copyBtn.setBackground(copyBg);
        copyBtn.setPadding(dp(16), dp(10), dp(16), dp(10));
        copyBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText(
                            "Freedom SMP Debug Log", FreedomGraphicsProbe.buildDebugLog(FreedomLauncherActivity.this)));
                    Toast.makeText(FreedomLauncherActivity.this, "Debug log copied!", Toast.LENGTH_SHORT).show();
                }
            }
        });

        Button retryBtn = new Button(this);
        retryBtn.setText("Reset Auto-Graphics");
        retryBtn.setTextColor(Color.WHITE);
        GradientDrawable retryBg = new GradientDrawable();
        retryBg.setColor(0xFF1E3048);
        retryBg.setCornerRadius(dp(10));
        retryBtn.setBackground(retryBg);
        retryBtn.setPadding(dp(16), dp(10), dp(16), dp(10));
        LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        rLp.leftMargin = dp(12);
        retryBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                FreedomGraphicsProbe.resetAutoGraphics(FreedomLauncherActivity.this);
                recreate();
            }
        });

        row.addView(copyBtn);
        row.addView(retryBtn, rLp);
        root.addView(row);
        scroll.addView(root);
        setContentView(scroll);
    }

    private void extractPreinstalledShadersOnce() {
        SharedPreferences sp = getSharedPreferences(PREFS, MODE_PRIVATE);
        int curVer = dev.horizon.android.BuildConfig.VERSION_CODE;
        if (sp.getInt(KEY_SHADERS_EXTRACTED_VER, 0) >= curVer) return;
        try {
            String[] packs = getAssets().list("shaderpacks");
            if (packs == null || packs.length == 0) return;
            File outDir = new File(getFilesDir(), "shaderpacks");
            if (!outDir.exists()) outDir.mkdirs();
            // Remove obsolete classic ZIP packs and superseded 22 tweak .hshader packs on upgrade
            // (custom user-imported packs are never touched).
            String[] obsolete = {
                "Mellow-v3.5.1.zip", "MakeUp-UltraFast-9.6b.zip", "miniature-shader-2.19.zip",
                "astralex_stars.hshader", "aurora_sky.hshader", "bsl_horizon.hshader",
                "cave_ember.hshader", "chocapic_mobile.hshader", "cinema_grade.hshader",
                "complementary_horizon.hshader", "crisp_contrast.hshader", "crystal_water.hshader",
                "end_nebula.hshader", "freedom_reflections.hshader", "glow.hshader",
                "golden_hour.hshader", "golden_hour_0_2.hshader", "kappa_lite.hshader",
                "makeup_ultra_fast.hshader", "nostalgia_vx.hshader", "rethinking_voxels_lite.hshader",
                "sildurs_vibrant_horizon.hshader", "solas_clouds.hshader", "vibrant_pbr.hshader",
                "waving_foliage.hshader"
            };
            for (String oldZip : obsolete) {
                File f = new File(outDir, oldZip);
                if (f.exists()) f.delete();
            }
            byte[] buf = new byte[16384];
            int extracted = 0;
            for (String file : packs) {
                if (!file.endsWith(".hshader") && !"catalog.json".equals(file)) continue;
                File dest = new File(outDir, file);
                // Always overwrite on upgrade so fixed WGSL packs replace old versions
                try (InputStream in = getAssets().open("shaderpacks/" + file);
                     FileOutputStream out = new FileOutputStream(dest)) {
                    int n;
                    while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                }
                if (file.endsWith(".hshader")) extracted++;
            }
            // Also sync into profiles/*/shaderpacks/ if profile directories exist
            File profilesDir = new File(getFilesDir(), "profiles");
            if (profilesDir.isDirectory()) {
                File[] profs = profilesDir.listFiles();
                if (profs != null) {
                    for (File p : profs) {
                        if (!p.isDirectory()) continue;
                        File pSh = new File(p, "shaderpacks");
                        if (!pSh.exists()) pSh.mkdirs();
                        for (String oldZip : obsolete) {
                            File f = new File(pSh, oldZip);
                            if (f.exists()) f.delete();
                        }
                        for (String file : packs) {
                            if (!file.endsWith(".hshader") && !"catalog.json".equals(file)) continue;
                            File dest = new File(pSh, file);
                            try (InputStream in = getAssets().open("shaderpacks/" + file);
                                 FileOutputStream out = new FileOutputStream(dest)) {
                                int n;
                                while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                            }
                        }
                    }
                }
            }
            if (extracted > 0) {
                sp.edit().putInt(KEY_SHADERS_EXTRACTED_VER, curVer).apply();
            }
        } catch (Throwable ignored) {}
    }

    private void seedStarterSkinsOnce() {
        SharedPreferences sp = getSharedPreferences(PREFS, MODE_PRIVATE);
        if (sp.getBoolean(KEY_SKINS_SEEDED, false)) return;
        try {
            String[] skins = getAssets().list("starter_skins");
            if (skins == null || skins.length == 0) return;
            File outDir = new File(getFilesDir(), "wardrobe/skins");
            if (!outDir.exists()) outDir.mkdirs();
            byte[] buf = new byte[8192];
            for (String file : skins) {
                File dest = new File(outDir, file);
                if (dest.exists()) continue;
                try (InputStream in = getAssets().open("starter_skins/" + file);
                     FileOutputStream out = new FileOutputStream(dest)) {
                    int n;
                    while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                }
            }
            sp.edit().putBoolean(KEY_SKINS_SEEDED, true).apply();
        } catch (Throwable ignored) {}
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }
}
