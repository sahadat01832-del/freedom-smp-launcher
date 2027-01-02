package org.freedomsmp.client;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.provider.Settings;
import android.content.pm.PackageManager;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.os.IBinder;
import android.graphics.drawable.GradientDrawable;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.AudioTrack;
import android.media.MediaRecorder;
import android.media.audiofx.AcousticEchoCanceler;
import android.media.audiofx.AutomaticGainControl;
import android.media.audiofx.NoiseSuppressor;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.util.DisplayMetrics;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.animation.DecelerateInterpolator;
import android.view.animation.OvershootInterpolator;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.TextView;
import android.widget.Toast;
import java.io.BufferedReader;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ThreadFactory;
import java.util.concurrent.atomic.AtomicInteger;
import org.json.JSONArray;
import org.json.JSONObject;
import org.pumpkinvoice.app.NativeVoiceEngine;
import org.pumpkinvoice.app.VoicePrefs;

/**
 * In-Game Draggable Freedom SMP Floating Orb + 4-Tab Panel (Voice, Shop, Graphics, Quick).
 * Mounted in app-owned TYPE_APPLICATION_PANEL sub-windows anchored to HorizonActivity's
 * window token (renders cleanly ON TOP of NativeActivity's Vulkan surface, requires ZERO
 * SYSTEM_ALERT_WINDOW permission, and NEVER steals touches outside the 46dp orb).
 * ALL NativeVoiceEngine JNI & UDP calls run strictly off the Android main/UI thread on
 * a dedicated single-thread ExecutorService ("freedom-voice-worker").
 */
public final class FreedomFloatingMenu {
    public interface Callbacks {
        void onApplyGraphicsPreset(int presetId);
        void onApplyShader(String shaderFile);
        void onToggleFps(boolean enabled);
        void onToggleShowCoordinates(boolean enabled);
        void onResetAutoGraphics();
        void onSubmitPinNow(String pin);
        void onSetPerformanceBoost(boolean enabled, int flags);
        void onSetAutoFpsTuner(boolean enabled);
        void onSetTargetFps(int fps);
        void onSetRenderScale(int scalePct);
        void onSetDisplayHz(int hz);
        void onSetRenderDistance(int chunks);
        String getLiveDiagInfo();
        default String getPerfOverlaySummary() { return ""; }
        default String getLatestPerfSnapshotJson() { return ""; }
        default void onSetPerfProfilerEnabled(boolean enabled) {}
        String getGpuDebugInfo();
        String getInventoryJson();
        String getPlayerPosJson();
        void onSetMapWaypoint(String name, double x, double z, boolean clear);
        void onSetMinimapActive(boolean active);
        int copyMinimapPixels(int[] outArgb, short[] outHeight);
        int copyMinimapSnapshot(int[] outArgb, short[] outHeight, long[] outMeta);
        void onSetVisualPolish(int flags);
        void onSetNameplateHud(boolean enabled);
        void onSendQuickCommand(String cmd);
        FreedomControlsManager.Callbacks getControlsCallbacks();
    }

    public static final int REQ_RECORD_AUDIO = 4401;
    // Must match libpumpkin_voice.so (IMA-ADPCM mono/stereo codec runs at 16 kHz / 20 ms = 320 samples).
    private static final int SAMPLE_RATE = 16000;
    private static final int FRAME_SAMPLES = 320; // 20ms @ 16kHz (mono 320 / stereo 640 shorts)
    private static final long POLL_OPEN_MS = 800L;
    private static final long POLL_CLOSED_MS = 3000L;
    private static final String DEFAULT_VOICE_HOST = "stalling-malaria.tun.ply.gg";
    private static final int DEFAULT_VOICE_PORT = 47740;
    private static final String UI_PREFS = "freedom_ui_prefs";
    private static final String KEY_SHOW_ORB = "show_floating_orb";
    private static final String KEY_SHOW_COORDS = "show_coordinates_hud";
    private static final String KEY_PERF_BOOST = "ultra_perf_boost_enabled";
    private static final String KEY_AUTO_FPS_TUNER = "auto_fps_tuner_enabled";
    private static final String KEY_AUTO_FPS_RESET_V170 = "auto_fps_tuner_reset_v170";
    private static final String KEY_TARGET_FPS = "target_fps_cap";
    private static final String KEY_PERF_FLAGS = "ultra_perf_boost_flags";
    public static final int PERF_FLAG_CAVE_CULLING = 1;
    public static final int PERF_FLAG_SMART_LOD = 2;
    public static final int PERF_FLAG_DYNAMIC_FPS = 4;
    public static final int PERF_FLAG_LEAF_ENTITY = 8;
    public static final int PERF_FLAG_UPLOAD_THROTTLE = 16;
    public static final int PERF_FLAGS_ALL = 31;

    // Exact Freedom SMP Design System Palette
    private static final int COL_BG = 0xF505080F;
    private static final int COL_CARD = 0xFF0F1724;
    private static final int COL_BORDER = 0xFF1E3048;
    private static final int COL_GOLD = 0xFF2DD4BF;
    private static final int COL_GOLD_BRIGHT = 0xFF5EEAD4;
    private static final int COL_CYAN = 0xFF60A5FA;
    private static final int COL_EMERALD = 0xFF34D399;
    private static final int COL_ROSE = 0xFFFB7185;
    private static final int COL_TEXT = 0xFFF8FAFC;
    private static final int COL_MUTED = 0xFF94A3B8;

    private final Activity activity;
    private final Callbacks callbacks;
    private final VoicePrefs prefs;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final ExecutorService voiceExec = Executors.newSingleThreadExecutor(new ThreadFactory() {
        @Override
        public Thread newThread(Runnable r) {
            Thread t = new Thread(r, "freedom-voice-worker");
            t.setDaemon(true);
            return t;
        }
    });
    private final ExecutorService audioControlExec = Executors.newSingleThreadExecutor(new ThreadFactory() {
        @Override
        public Thread newThread(Runnable r) {
            Thread t = new Thread(r, "freedom-voice-ctrl");
            t.setDaemon(true);
            return t;
        }
    });
    private final java.util.concurrent.atomic.AtomicInteger audioGeneration =
            new java.util.concurrent.atomic.AtomicInteger(0);
    private volatile AudioRecord activeRec;
    private volatile AudioTrack activeTrack;
    private volatile int pendingMeterPct = 0;
    private final Runnable meterUpdateTask = new Runnable() {
        @Override public void run() { updateMicMeterUi(pendingMeterPct); }
    };

    private volatile NativeVoiceEngine voice;
    private volatile NativeVoiceEngine.EngineState lastState = new NativeVoiceEngine.EngineState();
    private volatile boolean destroyed = false;
    private volatile boolean audioRunning = false;
    private volatile boolean paused = false;
    private volatile boolean micMuted = false;
    private volatile boolean userMutedThisSession = false;
    private volatile boolean deafened = false;
    private volatile boolean pttMode = false;
    private volatile boolean pttHeld = false;
    private volatile boolean fpsEnabled = false;
    private volatile boolean selfSpeaking = false;
    private volatile boolean orbHiddenUntilResume = false;

    private int activePreset;
    private int activeTier;
    private static final String KEY_VISUAL_POLISH = "visual_polish_flags";
    private static final String KEY_NAMEPLATE_HUD = "nameplate_hud_enabled";
    private static final String KEY_MIC_VOLUME_PCT = "voice_mic_volume_pct";
    private static final String KEY_NOISE_GATE_PCT = "voice_noise_gate_pct";
    private static final String KEY_NOISE_CANCEL = "voice_noise_cancel";
    private static final String KEY_LIVE_PERF_PROFILER = "live_perf_profiler_enabled";
    private static final int POLISH_HORIZON_FOG = 1;
    private static final int POLISH_WATER_SHIMMER = 2;
    private static final int POLISH_COLOR_GRADE = 4;
    private static final int POLISH_ALL = 7;
    private int activeTab = 0; // 0=Play&TPA, 1=Shop&Trade, 2=Voice&Team, 3=Map&Skins, 4=Graphics&Boost, 5=Controls, 6=Admin
    private int visualPolishFlags = 0;
    private boolean livePerfEnabled = false;
    private final java.util.concurrent.ConcurrentHashMap<String, Boolean> localMutedOverrides = new java.util.concurrent.ConcurrentHashMap<>();
    private final java.util.concurrent.ConcurrentHashMap<String, Integer> localVolOverrides = new java.util.concurrent.ConcurrentHashMap<>();
    private boolean nameplateHudEnabled = true;
    private boolean masterHudHidden = false;
    private View restoreCornerPill;
    private WindowManager.LayoutParams restoreCornerParams;
    private boolean restoreCornerAttached = false;
    private final FreedomHubTabs.State hubState = new FreedomHubTabs.State();
    private final FreedomServerSession serverSession = new FreedomServerSession();
    private final FreedomExternalVoiceClient extVoice = new FreedomExternalVoiceClient();
    private FreedomBridgeClient bridgeClient;
    private final long[] extPosSnapBuf = new long[4];
    private final short[] extStereoBuf = new short[FRAME_SAMPLES * 2];
    private final SpectralNoiseCanceller extNoiseCanceller = new SpectralNoiseCanceller();
    private final FreedomMapOverlay mapOverlay;
    private final ExecutorService hubExec = Executors.newSingleThreadExecutor(new ThreadFactory() {
        @Override public Thread newThread(Runnable r) {
            Thread t = new Thread(r, "freedom-hub-worker");
            t.setDaemon(true);
            return t;
        }
    });
    private int lastIncomingTradeCount = 0;
    private int lastIncomingTpaCount = 0;
    private long lastBadgeSyncMs = 0L;
    private abstract static class HubHostAdapter implements FreedomHubTabs.Host, FreedomHubTabs.TpaBadgeHost {}
    private final HubHostAdapter hubHost = new HubHostAdapter() {
        @Override public void onRequestFocusable(boolean focusable) { setPanelFocusable(focusable); }
        @Override public void onJumpToPay(String targetUser) {
            hubState.payTarget = targetUser;
            hubState.shopMode = "pay";
            hubState.shopSubTab = "shop";
            activeTab = 1;
            lastTabRenderSig = "";
            styleTabs();
            refreshActiveTab(lastState);
        }
        @Override public void onJumpToTrade(String targetUser) {
            hubState.tradeBuyer = targetUser;
            hubState.tradeSubTab = "send";
            hubState.shopSubTab = "trade";
            activeTab = 1;
            lastTabRenderSig = "";
            styleTabs();
            refreshActiveTab(lastState);
        }
        @Override public void onRefreshActiveTab() {
            if (panelOpen && (activeTab == 0 || activeTab == 1 || activeTab == 2)) {
                lastTabRenderSig = "";
                refreshActiveTab(lastState);
            }
        }
        @Override public void onTradeBadgeChanged(int incomingCount) {
            if (incomingCount > lastIncomingTradeCount && incomingCount > 0) {
                Toast.makeText(activity,
                        "New Trade Offer (" + incomingCount + ")! Open Freedom SMP -> Shop -> Trade",
                        Toast.LENGTH_LONG).show();
                if (orbBgDrawable != null) orbBgDrawable.setStroke(dp(3), COL_CYAN);
            }
            lastIncomingTradeCount = incomingCount;
            updateOrbAlertDot();
            if (tabShopBtn != null) {
                boolean shopLocked = !serverSession.isFeatureUnlocked("shop");
                tabShopBtn.setText(shopLocked ? "Shop 🔒" : (incomingCount > 0 ? ("Shop (" + incomingCount + ")") : "Shop"));
            }
        }
        @Override public void onTpaBadgeChanged(int incomingCount) {
            if (incomingCount > lastIncomingTpaCount && incomingCount > 0) {
                Toast.makeText(activity,
                        "New TPA Request (" + incomingCount + ")! Open Freedom SMP -> Play",
                        Toast.LENGTH_LONG).show();
                if (orbBgDrawable != null) orbBgDrawable.setStroke(dp(3), COL_GOLD);
            }
            lastIncomingTpaCount = incomingCount;
            updateOrbAlertDot();
            if (tabPlayBtn != null) {
                tabPlayBtn.setText(incomingCount > 0 ? ("Play (" + incomingCount + ")") : "Play");
            }
        }
        @Override public String getInventoryJson() {
            try {
                String j = callbacks.getInventoryJson();
                return j != null ? j : "[]";
            } catch (Throwable ignored) {
                return "[]";
            }
        }
    };
    private volatile boolean micPermRequested = false;
    private volatile boolean inMultiplayerSession = false;
    private volatile boolean voiceAuthReceivedThisSession = false;
    private volatile boolean quietVoiceCmdSentThisSession = false;
    private final AtomicInteger voiceAuthGen = new AtomicInteger(0);
    private volatile boolean voiceAuthInFlight = false;
    private volatile boolean voiceShopSyncedForSession = false;
    private volatile boolean voiceTokenRejectedThisSession = false;
    private volatile boolean repairVoiceCmdSentThisSession = false;
    private volatile boolean retry7sVoiceCmdSentThisSession = false;
    private volatile long lastVoiceConnectAttemptMs = 0L;
    private volatile String lastVoiceServerKey = "";
    private volatile String lastVoiceUsername = "";
    private static final long PENDING_VOICE_AUTH_TTL_MS = 15000L;
    private static final class PendingVoiceAuth {
        final String username;
        final String code;
        final String host;
        final int port;
        final long tsMs;
        PendingVoiceAuth(String username, String code, String host, int port, long tsMs) {
            this.username = username;
            this.code = code;
            this.host = host;
            this.port = port;
            this.tsMs = tsMs;
        }
    }
    private volatile PendingVoiceAuth pendingVoiceAuth = null;
    private volatile String voiceDiagStatus = "Singleplayer";
    private volatile int micRmsPercent = 0;
    private View micMeterFill = null;
    private StarkHudKit.SegmentedMeterView micSegmentedMeter = null;
    private TextView micMeterLabel = null;
    private volatile int noiseGatePct = 12;
    private volatile boolean noiseCancel = true;
    private volatile NoiseSuppressor activeNoiseSuppressor = null;
    private volatile int micVolumePct = 100;
    private volatile long noiseGateHangoverUntilMs = 0L;
    private volatile float remotePlaybackRms = 0f;
    private volatile boolean cachedHeadsetConnected = false;
    private volatile long lastHeadsetCheckMs = 0L;

    private boolean isHeadsetConnected() {
        long now = System.currentTimeMillis();
        if (now - lastHeadsetCheckMs < 1500L) {
            return cachedHeadsetConnected;
        }
        lastHeadsetCheckMs = now;
        boolean connected = false;
        try {
            android.media.AudioManager am = (android.media.AudioManager) activity.getSystemService(Context.AUDIO_SERVICE);
            if (am != null) {
                android.media.AudioDeviceInfo[] devs = am.getDevices(android.media.AudioManager.GET_DEVICES_OUTPUTS);
                if (devs != null) {
                    for (android.media.AudioDeviceInfo d : devs) {
                        int type = d.getType();
                        if (type == android.media.AudioDeviceInfo.TYPE_WIRED_HEADSET
                                || type == android.media.AudioDeviceInfo.TYPE_WIRED_HEADPHONES
                                || type == android.media.AudioDeviceInfo.TYPE_BLUETOOTH_A2DP
                                || type == android.media.AudioDeviceInfo.TYPE_BLUETOOTH_SCO
                                || type == android.media.AudioDeviceInfo.TYPE_USB_HEADSET
                                || type == android.media.AudioDeviceInfo.TYPE_BLE_HEADSET) {
                            connected = true;
                            break;
                        }
                    }
                }
            }
        } catch (Throwable ignored) {}
        cachedHeadsetConnected = connected;
        return connected;
    }
    private int gfxSubTab = 0; // 0=Presets, 1=Shaders, 2=Display, 3=Boost
    private FreedomGlassKit.SleekOrbDrawable sleekOrbDrawable = null;
    private TextView topCoinsView = null;
    private TextView topPingView = null;
    private TextView topFpsToggleBtn = null;
    private TextView topHeadToggleBtn = null;
    private LinearLayout miniDockView = null;
    private WindowManager.LayoutParams miniDockParams = null;
    private boolean miniDockOpen = false;
    private boolean miniDockAttached = false;
    private StarkHudKit.ArcReactorOrbDrawable arcOrbDrawable = null;
    private int lastMeterPct = -1;
    private boolean lastMeterSpeaking = false;
    private boolean lastMeterMuted = false;
    private int lastFooterMicState = -1;
    private GradientDrawable footerMicBg = null;
    private String shopCategory = "All";
    private String currentUsername = "";
    private String activeShader = "";
    private String shaderRuntimeStatus = "OFF (Vanilla 60+ FPS)";
    private boolean perfBoostEnabled = false;
    private boolean autoFpsTunerEnabled = false;
    private int perfBoostFlags = PERF_FLAGS_ALL;
    private String lastShopResultShown = "";
    private int currentRange = 48;
    private List<String[]> bundledShaderPacks = null;

    private int[] readFreedomNativeShaderOptions() {
        int tier = 0;
        int style = 0;
        try {
            File f = new File(activity.getFilesDir(), "shaderpacks/golden_hour.hshader.txt");
            if (f.isFile()) {
                try (BufferedReader br = new BufferedReader(new InputStreamReader(new FileInputStream(f), StandardCharsets.UTF_8))) {
                    String line;
                    while ((line = br.readLine()) != null) {
                        int eq = line.indexOf('=');
                        if (eq <= 0) continue;
                        String k = line.substring(0, eq).trim();
                        String v = line.substring(eq + 1).trim();
                        if ("perf_tier".equals(k)) {
                            tier = Math.max(0, Math.min(2, (int) Math.round(Double.parseDouble(v))));
                        } else if ("visual_style".equals(k)) {
                            style = Math.max(0, Math.min(2, (int) Math.round(Double.parseDouble(v))));
                        }
                    }
                }
            }
        } catch (Throwable ignored) {}
        return new int[]{tier, style};
    }

    private void writeFreedomNativeShaderOptions(int tier, int style) {
        int t = Math.max(0, Math.min(2, tier));
        int s = Math.max(0, Math.min(2, style));
        int bloomVal = t == 0 ? 0 : 1;
        int shMode = t == 0 ? 0 : 1;
        int shRes = t >= 2 ? 1 : 0;
        int shDist = t >= 2 ? 1 : 0;
        int mirror = t >= 2 ? 1 : 0;
        String txt = "perf_tier=" + t + "\nvisual_style=" + s
                + "\nwaving_world=1\nbloom=" + bloomVal + "\nfog_density=1.0"
                + "\nshadow_mode=" + shMode + "\nshadow_res=" + shRes
                + "\nshadow_dist=" + shDist + "\nwater_mirror=" + mirror + "\n";
        try {
            File sp = new File(activity.getFilesDir(), "shaderpacks");
            if (!sp.exists()) sp.mkdirs();
            try (FileOutputStream fos = new FileOutputStream(new File(sp, "golden_hour.hshader.txt"))) {
                fos.write(txt.getBytes(StandardCharsets.UTF_8));
            }
            File profiles = new File(activity.getFilesDir(), "profiles");
            if (profiles.isDirectory()) {
                File[] arr = profiles.listFiles();
                if (arr != null) {
                    for (File p : arr) {
                        if (!p.isDirectory()) continue;
                        File psp = new File(p, "shaderpacks");
                        if (!psp.exists()) psp.mkdirs();
                        try (FileOutputStream fos = new FileOutputStream(new File(psp, "golden_hour.hshader.txt"))) {
                            fos.write(txt.getBytes(StandardCharsets.UTF_8));
                        }
                    }
                }
            }
        } catch (Throwable ignored) {}
    }

    private void writeFreedomActiveShaderFile(String value) {
        try {
            File f = new File(activity.getFilesDir(), "freedom_active_shader.txt");
            try (FileOutputStream fos = new FileOutputStream(f)) {
                fos.write((value == null ? "" : value).getBytes(StandardCharsets.UTF_8));
            }
        } catch (Throwable ignored) {}
    }

    private List<String[]> loadBundledShaderCatalog() {
        if (bundledShaderPacks != null) return bundledShaderPacks;
        List<String[]> out = new ArrayList<>();
        try (InputStream is = activity.getAssets().open("shaderpacks/catalog.json");
             BufferedReader br = new BufferedReader(new InputStreamReader(is, StandardCharsets.UTF_8))) {
            StringBuilder sb = new StringBuilder();
            String line;
            while ((line = br.readLine()) != null) sb.append(line);
            JSONObject root = new JSONObject(sb.toString());
            JSONArray arr = root.optJSONArray("packs");
            if (arr != null) {
                for (int i = 0; i < arr.length(); i++) {
                    JSONObject p = arr.optJSONObject(i);
                    if (p == null) continue;
                    String file = p.optString("file", "");
                    if (!file.endsWith(".hshader")) continue;
                    String name = p.optString("name", file);
                    StringBuilder badge = new StringBuilder();
                    if (p.optBoolean("shadow", false)) badge.append("Shadows");
                    if (p.optBoolean("reflection", false)) badge.append(badge.length() > 0 ? " • Refl" : "Refl");
                    if (p.optBoolean("sky", false)) badge.append(badge.length() > 0 ? " • Sky" : "Sky");
                    if (p.optBoolean("material", false)) badge.append(badge.length() > 0 ? " • Mat" : "Mat");
                    int post = p.optInt("post_passes", 0);
                    if (post > 0) badge.append(badge.length() > 0 ? " • " : "").append(post).append(" Post");
                    out.add(new String[]{file, name, badge.length() > 0 ? badge.toString() : "WGSL Pass"});
                }
            }
        } catch (Throwable ignored) {}
        bundledShaderPacks = out;
        return out;
    }

    // App-owned TYPE_APPLICATION_PANEL sub-windows (render above NativeActivity Vulkan surface)
    private WindowManager wm;
    private WindowManager.LayoutParams orbParams;
    private boolean orbAttached = false;
    private final Runnable orbDragApply = new Runnable() {
        @Override public void run() {
            if (orbParams == null || orbContainer == null || wm == null) return;
            try { wm.updateViewLayout(orbContainer, orbParams); } catch (Throwable ignored) {}
        }
    };

    // Draggable 46dp Orb window
    private FrameLayout orbContainer;
    private ImageView orbIconView;
    private View muteDotView;
    private View alertDotView;
    private GradientDrawable orbBgDrawable;

    // Expandable 4-Tab Panel sub-window (added only while open)
    private WindowManager.LayoutParams panelParams;
    private boolean panelAttached = false;
    private boolean panelFocusable = false;
    private FrameLayout panelScrim;
    private LinearLayout panelCard;
    private LinearLayout contentContainer;
    private TextView tabPlayBtn, tabShopBtn, tabVoiceBtn, tabSkinsBtn, tabGfxBtn, tabCtrlBtn, tabAdminBtn, mapToggleBtn, masterHudBtn;
    private TextView headerStatusView;
    private TextView footerStatusView;
    private TextView footerMicBtn;
    private TextView voiceStatusLabel;
    private String lastTabRenderSig = "";
    private volatile boolean panelOpen = false;
    private int panelAnimSeq = 0;
    private int lastContentTab = -1;

    private Thread micThread;
    private Thread playThread;

    private final Runnable dimOrbTask = new Runnable() {
        @Override
        public void run() {
            if (orbContainer != null && !panelOpen) {
                orbContainer.setAlpha(0.65f);
            }
        }
    };

    private final Runnable pollScheduleTask = new Runnable() {
        @Override
        public void run() {
            if (destroyed) return;
            if (!paused && inMultiplayerSession) {
                if (bridgeClient != null) bridgeClient.pollIncoming();
                if (extVoice.isRunning() && dev.horizon.android.HorizonActivity.readMapSnapshot(extPosSnapBuf)) {
                    int dim = (int) (extPosSnapBuf[3] >> 32);
                    extVoice.updatePosition(dim,
                            (float) (extPosSnapBuf[0] / 1000.0),
                            (float) (extPosSnapBuf[1] / 1000.0),
                            (float) (extPosSnapBuf[2] / 1000.0));
                }
                if (serverSession.getMode() != FreedomServerSession.Mode.FREEDOM_SMP) {
                    String activeJson = dev.horizon.android.HorizonActivity.getActiveServerJson();
                    if (activeJson.isEmpty() && !serverSession.getServerAddress().isEmpty()) {
                        teardownServerIsolation();
                    }
                }
            }
            if (!paused && (inMultiplayerSession || (panelOpen && activeTab <= 2))) {
                pollVoiceAsync();
            }
            ui.postDelayed(this, voiceAuthInFlight ? 250L : (panelOpen ? POLL_OPEN_MS : POLL_CLOSED_MS));
        }
    };

    public FreedomFloatingMenu(Activity activity, Callbacks callbacks, int initialTier, int initialPreset, String username) {
        this.activity = activity;
        this.callbacks = callbacks;
        this.prefs = new VoicePrefs(activity);
        this.activeTier = initialTier;
        this.activePreset = initialPreset;
        this.currentUsername = username != null ? username.trim() : "";
        if (this.currentUsername.isEmpty()) {
            try {
                String saved = this.prefs.getUsername();
                if (saved != null && !saved.trim().isEmpty()) {
                    this.currentUsername = saved.trim();
                }
            } catch (Throwable ignored) {}
        }
        if (this.currentUsername.isEmpty()) {
            try {
                String saved = activity.getSharedPreferences("freedom_account_prefs", Context.MODE_PRIVATE)
                        .getString("offline_username", "");
                if (saved != null && !saved.trim().isEmpty()) {
                    this.currentUsername = saved.trim();
                }
            } catch (Throwable ignored) {}
        }
        if (!this.currentUsername.isEmpty()) {
            this.prefs.setUsername(this.currentUsername);
        }
        this.activeShader = FreedomGraphicsProbe.getActiveShader(activity);
        this.currentRange = prefs.getRange();
        this.wm = activity.getWindowManager();
        this.perfBoostEnabled = isPerfBoostEnabledPref(activity);
        this.autoFpsTunerEnabled = isAutoFpsTunerEnabledPref(activity);
        this.perfBoostFlags = getPerfBoostFlagsPref(activity);
        SharedPreferences uiSp = activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE);
        this.visualPolishFlags = uiSp.getInt(KEY_VISUAL_POLISH, 0) & POLISH_ALL;
        this.nameplateHudEnabled = uiSp.getBoolean(KEY_NAMEPLATE_HUD, true);
        this.noiseGatePct = Math.max(0, Math.min(60, uiSp.getInt(KEY_NOISE_GATE_PCT, 12)));
        this.noiseCancel = uiSp.getBoolean(KEY_NOISE_CANCEL, true);
        this.micVolumePct = Math.max(0, Math.min(150, uiSp.getInt(KEY_MIC_VOLUME_PCT, 100)));
        this.livePerfEnabled = uiSp.getBoolean(KEY_LIVE_PERF_PROFILER, false);
        try { callbacks.onSetVisualPolish(this.visualPolishFlags); } catch (Throwable ignored) {}
        try { callbacks.onSetNameplateHud(this.nameplateHudEnabled); } catch (Throwable ignored) {}
        if (!this.activeShader.isEmpty()) {
            this.shaderRuntimeStatus = "Pending: " + this.activeShader;
        } else {
            this.shaderRuntimeStatus = "OFF (Vanilla)";
        }
        this.mapOverlay = new FreedomMapOverlay(activity, new FreedomMapOverlay.Host() {
            @Override public String getPlayerPosJson() {
                try {
                    String raw = callbacks.getPlayerPosJson();
                    return raw != null ? raw : "{}";
                } catch (Throwable ignored) {
                    return "{}";
                }
            }
            @Override public void onSetWaypoint(String name, double x, double z, boolean clear) {
                try {
                    callbacks.onSetMapWaypoint(name, x, z, clear);
                } catch (Throwable ignored) {}
            }
            @Override public void onSetMinimapActive(boolean active) {
                try { callbacks.onSetMinimapActive(active); } catch (Throwable ignored) {}
            }
            @Override public int copyMinimapPixels(int[] outArgb, short[] outHeight) {
                try { return callbacks.copyMinimapPixels(outArgb, outHeight); } catch (Throwable ignored) { return 0; }
            }
            @Override public int copyMinimapSnapshot(int[] outArgb, short[] outHeight, long[] outMeta) {
                try { return callbacks.copyMinimapSnapshot(outArgb, outHeight, outMeta); } catch (Throwable ignored) { return 0; }
            }
            @Override public void onSendQuickCommand(String cmd) {
                try { callbacks.onSendQuickCommand(cmd); } catch (Throwable ignored) {}
            }
        }, hubExec);
        if (!this.currentUsername.isEmpty()) {
            this.mapOverlay.setUsername(this.currentUsername);
        }
        String initServerKey = resolveCurrentServerKey();
        this.mapOverlay.setServerKey(initServerKey);
        this.bridgeClient = new FreedomBridgeClient(new FreedomBridgeClient.Listener() {
            @Override public void onBridgeHandshake(org.json.JSONObject msg) {
                serverSession.applyBridgeHandshake(msg);
                if (mapOverlay != null) mapOverlay.setServerKey(serverSession.getServerId());
                if (tabAdminBtn != null) {
                    tabAdminBtn.setVisibility(serverSession.isAdmin() ? View.VISIBLE : View.GONE);
                }
                if (serverSession.getMode() == FreedomServerSession.Mode.BRIDGE_PLUGIN
                        && serverSession.isFeatureUnlocked("voice_3d")
                        && !extVoice.isRunning()
                        && !currentUsername.isEmpty()) {
                    startExternalVoiceRoom();
                }
                styleTabs();
                if (panelOpen) {
                    lastTabRenderSig = "";
                    refreshActiveTab(lastState);
                }
            }
            @Override public void onBridgeResult(String action, boolean ok, String message, double balance, boolean hasBalance) {
                if (hasBalance) serverSession.setBridgeBalance(balance);
                if (message != null && !message.isEmpty() && !activity.isFinishing()) {
                    Toast.makeText(activity, message, Toast.LENGTH_SHORT).show();
                }
                if (panelOpen && (activeTab == 1 || activeTab == 6)) {
                    lastTabRenderSig = "";
                    refreshActiveTab(lastState);
                }
            }
            @Override public void onBridgeMapPrivacy(boolean showLocation, String message) {
                serverSession.setShowLocation(showLocation);
                if (message != null && !message.isEmpty() && !activity.isFinishing()) {
                    Toast.makeText(activity, message, Toast.LENGTH_SHORT).show();
                }
            }
            @Override public void onBridgeMapPlayers(java.util.List<org.json.JSONObject> players) {
                serverSession.setBridgeMapPlayers(players);
            }
            @Override public void onBridgeBadgesPlayers(java.util.List<org.json.JSONObject> players) {
                serverSession.setBridgePlayers(players);
            }
            @Override public void onBridgeTradeInbox(org.json.JSONArray incoming, org.json.JSONArray outgoing) {
                serverSession.setBridgeTrades(incoming, outgoing);
            }
        });
    }

    public static boolean isOrbEnabledPref(Context ctx) {
        if (ctx == null) return true;
        return ctx.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).getBoolean(KEY_SHOW_ORB, true);
    }

    public static boolean isPerfBoostEnabledPref(Context ctx) {
        if (ctx == null) return false;
        return ctx.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).getBoolean(KEY_PERF_BOOST, false);
    }

    public static boolean isAutoFpsTunerEnabledPref(Context ctx) {
        if (ctx == null) return false;
        SharedPreferences sp = ctx.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE);
        if (!sp.getBoolean(KEY_AUTO_FPS_RESET_V170, false)) {
            sp.edit()
                    .putBoolean(KEY_AUTO_FPS_TUNER, false)
                    .putBoolean(KEY_AUTO_FPS_RESET_V170, true)
                    .apply();
            return false;
        }
        return sp.getBoolean(KEY_AUTO_FPS_TUNER, false);
    }

    /** FPS cap values offered in the Graphics tab (30/40/45/60/70/90/120). */
    private static final int[] TARGET_FPS_OPTIONS = {30, 40, 45, 60, 70, 90, 120};

    private static int sanitizeTargetFps(int fps) {
        for (int opt : TARGET_FPS_OPTIONS) {
            if (fps == opt) return opt;
        }
        return 60;
    }

    public static int getTargetFpsPref(Context ctx) {
        if (ctx == null) return 60;
        int v = ctx.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).getInt(KEY_TARGET_FPS, 60);
        return sanitizeTargetFps(v);
    }

    public static void saveTargetFpsPref(Context ctx, int fps) {
        if (ctx == null) return;
        ctx.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).edit()
                .putInt(KEY_TARGET_FPS, sanitizeTargetFps(fps)).apply();
    }

    private static final long PAGE_SIZE_BYTES = resolvePageSizeBytes();

    private static long resolvePageSizeBytes() {
        try {
            long sz = android.system.Os.sysconf(android.system.OsConstants._SC_PAGESIZE);
            if (sz > 0L) return sz;
        } catch (Throwable ignored) {}
        return 4096L;
    }

    private static long readLiveRssMb() {
        try (java.io.BufferedReader br = new java.io.BufferedReader(
                new java.io.FileReader("/proc/self/statm"))) {
            String line = br.readLine();
            if (line != null) {
                int sp1 = line.indexOf(' ');
                if (sp1 >= 0) {
                    int start = sp1 + 1;
                    while (start < line.length() && line.charAt(start) == ' ') start++;
                    int end = start;
                    while (end < line.length() && line.charAt(end) >= '0' && line.charAt(end) <= '9') end++;
                    if (end > start) {
                        long pages = Long.parseLong(line.substring(start, end));
                        return (pages * PAGE_SIZE_BYTES) / (1024L * 1024L);
                    }
                }
            }
        } catch (Throwable ignored) {}
        return 0L;
    }

    public static void saveAutoFpsTunerPref(Context ctx, boolean enabled) {
        if (ctx == null) return;
        ctx.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).edit()
                .putBoolean(KEY_AUTO_FPS_TUNER, enabled)
                .apply();
    }

    public static int getPerfBoostFlagsPref(Context ctx) {
        if (ctx == null) return PERF_FLAGS_ALL;
        return ctx.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).getInt(KEY_PERF_FLAGS, PERF_FLAGS_ALL);
    }

    public static void savePerfBoostPref(Context ctx, boolean enabled, int flags) {
        if (ctx == null) return;
        ctx.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).edit()
                .putBoolean(KEY_PERF_BOOST, enabled)
                .putInt(KEY_PERF_FLAGS, flags & PERF_FLAGS_ALL)
                .apply();
    }

    public void syncPerfBoostState(boolean enabled, int flags) {
        this.perfBoostEnabled = enabled;
        this.perfBoostFlags = flags & PERF_FLAGS_ALL;
        if (panelOpen && activeTab == 4) {
            renderGraphicsTab();
        }
    }

    public void onShaderStatusChanged(String status) {
        if (status != null && !status.isEmpty()) {
            this.shaderRuntimeStatus = status;
        }
        if (panelOpen && activeTab == 4) {
            renderGraphicsTab();
        }
    }

    public static void setOrbEnabledPref(Context ctx, boolean enabled) {
        if (ctx == null) return;
        ctx.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).edit().putBoolean(KEY_SHOW_ORB, enabled).apply();
    }

    public void setOrbEnabled(final boolean enabled) {
        setOrbEnabledPref(activity, enabled);
        ui.post(new Runnable() {
            @Override public void run() {
                if (destroyed) return;
                if (enabled) {
                    orbHiddenUntilResume = false;
                    ensureAttached();
                } else {
                    closePanelImmediate();
                    detachOrbWindow();
                }
            }
        });
    }

    public void attach() {
        runVoiceTask(new Runnable() {
            @Override public void run() { initVoiceEngineOffUi(); }
        });
        ui.post(new Runnable() {
            @Override
            public void run() {
                ensureAttached();
                ui.removeCallbacks(pollScheduleTask);
                ui.postDelayed(pollScheduleTask, POLL_CLOSED_MS);
            }
        });
    }

    private void runVoiceTask(final Runnable task) {
        if (destroyed || voiceExec.isShutdown()) return;
        try {
            voiceExec.execute(new Runnable() {
                @Override
                public void run() {
                    if (destroyed) return;
                    try {
                        task.run();
                    } catch (Throwable ignored) {}
                }
            });
        } catch (Throwable ignored) {}
    }

    private void pollVoiceAsync() {
        runVoiceTask(new Runnable() {
            @Override
            public void run() {
                NativeVoiceEngine eng = voice;
                if (eng == null || paused || destroyed) return;
                final NativeVoiceEngine.EngineState st;
                try {
                    st = eng.pollState();
                } catch (Throwable t) {
                    return;
                }
                if (st == null) return;
                if (st.connected) {
                    if (st.tokenHex != null && !st.tokenHex.isEmpty()) {
                        String savedTok = prefs.getTokenHex();
                        if (!st.tokenHex.equals(savedTok)) {
                            prefs.setTokenHex(st.tokenHex);
                        }
                    }
                    voiceAuthInFlight = false;
                    voiceTokenRejectedThisSession = false;
                    voiceDiagStatus = "Connected";
                    if (!voiceShopSyncedForSession) {
                        voiceShopSyncedForSession = true;
                        try { eng.requestShopSync(); } catch (Throwable ignored) {}
                    }
                    // Auto-start playback (+ mic if granted) as soon as connected so players
                    // without mic permission still hear Chisa & nearby players.
                    if (!audioRunning && !paused && !destroyed) {
                        ui.post(new Runnable() {
                            @Override public void run() {
                                if (!destroyed && !paused && !audioRunning && lastState != null && lastState.connected) {
                                    startAudioLoops();
                                }
                            }
                        });
                    }
                } else if (st.lastError != null && !st.lastError.isEmpty() && isBadTokenError(st.lastError)) {
                    final int rejectGen = voiceAuthGen.get();
                    voiceAuthInFlight = false;
                    voiceShopSyncedForSession = false;
                    try { eng.disconnect(); } catch (Throwable ignored) {}
                    triggerCleanRepairAsync(rejectGen, "Saved token expired — re-pairing...");
                }
                long nowMs = System.currentTimeMillis();
                if (inMultiplayerSession && (nowMs - lastBadgeSyncMs) >= 15000L && mapOverlay != null) {
                    lastBadgeSyncMs = nowMs;
                    mapOverlay.triggerBadgeSyncAsync();
                }
                final NativeVoiceEngine.EngineState prev = lastState;
                lastState = st;
                final boolean hasNewShopToast = st.shopResult != null && !st.shopResult.isEmpty()
                        && !st.shopResult.equals(lastShopResultShown);
                final boolean orbChanged = prev == null
                        || prev.connected != st.connected
                        || prev.speakers.size() != st.speakers.size();
                if (!panelOpen && !orbChanged && !hasNewShopToast) {
                    return;
                }
                ui.post(new Runnable() {
                    @Override
                    public void run() {
                        if (destroyed || activity.isFinishing() || activity.isDestroyed()) return;
                        if (orbChanged || panelOpen) {
                            updateOrbStatus(st);
                        }
                        if (hasNewShopToast) {
                            lastShopResultShown = st.shopResult;
                            Toast.makeText(activity, st.shopResult, Toast.LENGTH_SHORT).show();
                        }
                        if (panelOpen && panelCard != null && !isEditTextFocused()) {
                            updateOpenPanelInPlace(st);
                        }
                    }
                });
            }
        });
    }

    private boolean isEditTextFocused() {
        if (panelCard == null) return false;
        View focused = panelCard.findFocus();
        return focused instanceof EditText;
    }

    /**
     * Mounts the draggable 46dp Freedom SMP Orb in an app-owned TYPE_APPLICATION_PANEL
     * sub-window anchored to HorizonActivity's DecorView window token.
     * Renders ON TOP of NativeActivity's Vulkan/EGL surface without SYSTEM_ALERT_WINDOW.
     */
    public void ensureAttached() {
        View decor = activity.getWindow() != null ? activity.getWindow().getDecorView() : null;
        Runnable attachTask = new Runnable() {
            @Override
            public void run() {
                if (destroyed || paused || activity.isFinishing() || activity.isDestroyed()) return;
                if (!isOrbEnabledPref(activity) || orbHiddenUntilResume) {
                    detachOrbWindow();
                    return;
                }
                View d = activity.getWindow() != null ? activity.getWindow().getDecorView() : null;
                IBinder token = d != null ? d.getWindowToken() : null;
                if (token == null || wm == null) return;
                if (orbContainer == null) {
                    buildOrbView();
                }
                if (orbParams == null) {
                    DisplayMetrics dm = activity.getResources().getDisplayMetrics();
                    orbParams = new WindowManager.LayoutParams(
                            dp(42),
                            dp(42),
                            WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                                    | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                                    | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
                            PixelFormat.TRANSLUCENT);
                    orbParams.gravity = Gravity.TOP | Gravity.START;
                    orbParams.x = Math.max(dp(8), dm.widthPixels - dp(48));
                    // Dock cleanly below top profile bar / status icons so zero overlap on Launcher or game.
                    orbParams.y = dp(66);
                }
                orbParams.token = token;
                if (!orbAttached) {
                    try {
                        wm.addView(orbContainer, orbParams);
                        orbAttached = true;
                        orbContainer.setVisibility(View.VISIBLE);
                        scheduleOrbDim();
                    } catch (Throwable ignored) {
                        orbAttached = false;
                    }
                } else {
                    orbContainer.setVisibility(View.VISIBLE);
                }
            }
        };
        if (decor != null) {
            decor.post(attachTask);
        } else {
            ui.post(attachTask);
        }
    }

    private void detachOrbWindow() {
        // Phase 4: hide the already-attached view instead of remove/add churn.
        if (dev.horizon.android.HorizonActivity.phase4Flag("FREEDOM_UI_ZERO_BLOCK", true)
                && orbAttached && orbContainer != null) {
            orbContainer.setVisibility(View.GONE);
            return;
        }
        hardDetachOrbWindow();
    }

    private void hardDetachOrbWindow() {
        if (orbAttached && orbContainer != null && wm != null) {
            try {
                wm.removeViewImmediate(orbContainer);
            } catch (Throwable ignored) {}
        }
        orbAttached = false;
    }

    private void hardDetachPanelWindow() {
        if (panelAttached && panelScrim != null && wm != null) {
            try {
                wm.removeViewImmediate(panelScrim);
            } catch (Throwable ignored) {}
        }
        panelAttached = false;
    }

    public void onShaderReverted() {
        activeShader = "";
        activePreset = FreedomGraphicsProbe.getSavedPreset(activity, activePreset);
        if (panelOpen && activeTab == 4) {
            renderGraphicsTab();
        }
    }

    public void onSkinPicked(Uri uri) {
        if (uri == null || destroyed) return;
        FreedomSkinsTab.handlePickedSkinUri(activity, uri, currentUsername, hubExec, ui);
        if (panelOpen && activeTab == 3) {
            lastTabRenderSig = "";
            refreshActiveTab(lastState);
        }
    }

    public void setMasterHudHidden(boolean hidden) {
        masterHudHidden = hidden;
        if (hidden) {
            closePanelImmediate();
            if (orbContainer != null) orbContainer.setVisibility(View.GONE);
            if (mapOverlay != null) mapOverlay.setMasterHidden(true);
            try { callbacks.onSetNameplateHud(false); } catch (Throwable ignored) {}
            try { callbacks.onToggleFps(false); } catch (Throwable ignored) {}
            showRestoreCornerPill();
        } else {
            hideRestoreCornerPill();
            if (orbContainer != null && isOrbEnabledPref(activity)) {
                orbContainer.setVisibility(View.VISIBLE);
                wakeOrb();
            }
            if (mapOverlay != null) mapOverlay.setMasterHidden(false);
            try { callbacks.onSetNameplateHud(nameplateHudEnabled); } catch (Throwable ignored) {}
            try { callbacks.onToggleFps(fpsEnabled); } catch (Throwable ignored) {}
        }
    }

    private void showRestoreCornerPill() {
        if (destroyed || activity.isFinishing() || activity.isDestroyed() || wm == null) return;
        if (restoreCornerPill == null) {
            TextView tv = new TextView(activity);
            tv.setText("HUD");
            tv.setTextColor(StarkHudKit.COL_GOLD_BRIGHT);
            tv.setTextSize(8.5f);
            tv.setTypeface(Typeface.DEFAULT_BOLD);
            tv.setGravity(Gravity.CENTER);
            tv.setAlpha(0.45f);
            tv.setBackground(StarkHudKit.pillBg(activity, 0xCC05080F, StarkHudKit.COL_GOLD, 5f));
            tv.setOnClickListener(new View.OnClickListener() {
                @Override public void onClick(View v) { setMasterHudHidden(false); }
            });
            restoreCornerPill = tv;
        }
        if (restoreCornerParams == null) {
            restoreCornerParams = new WindowManager.LayoutParams(
                    dp(26), dp(26),
                    WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                    PixelFormat.TRANSLUCENT);
            restoreCornerParams.gravity = Gravity.TOP | Gravity.END;
            restoreCornerParams.x = dp(6);
            restoreCornerParams.y = dp(6);
        }
        View decor = activity.getWindow() != null ? activity.getWindow().getDecorView() : null;
        IBinder token = decor != null ? decor.getWindowToken() : null;
        if (token == null) return;
        restoreCornerParams.token = token;
        if (!restoreCornerAttached) {
            try {
                wm.addView(restoreCornerPill, restoreCornerParams);
                restoreCornerAttached = true;
            } catch (Throwable ignored) {}
        } else {
            restoreCornerPill.setVisibility(View.VISIBLE);
        }
    }

    private void hideRestoreCornerPill() {
        if (restoreCornerPill != null && restoreCornerAttached) {
            restoreCornerPill.setVisibility(View.GONE);
        }
    }

    public void onPause() {
        paused = true;
        stopAudioLoops();
        closeMiniDock();
        closePanelImmediate();
        // Avoid synchronous removeViewImmediate binder stalls during rapid Android 11 bg transitions.
        detachOrbWindow();
        hideRestoreCornerPill();
        if (mapOverlay != null) mapOverlay.onPause();
    }

    public void onResume() {
        paused = false;
        orbHiddenUntilResume = false;
        ensureAttached();
        if (masterHudHidden) {
            showRestoreCornerPill();
        } else if (orbContainer != null && isOrbEnabledPref(activity)) {
            wakeOrb();
        }
        if (inMultiplayerSession && (hasMicPermission() || (lastState != null && lastState.connected))) {
            startAudioLoops();
        }
        if (mapOverlay != null) mapOverlay.onResume();
    }

    public void onDestroy() {
        destroyed = true;
        paused = true;
        try { FreedomGlassKit.dismissToastNow(); } catch (Throwable ignored) {}
        ui.removeCallbacks(pollScheduleTask);
        ui.removeCallbacks(dimOrbTask);
        stopAudioLoops();
        closePanelImmediate();
        detachOrbWindow();
        if (dev.horizon.android.HorizonActivity.phase4Flag("FREEDOM_UI_ZERO_BLOCK", true)) {
            hardDetachPanelWindow();
            hardDetachOrbWindow();
        }
        if (restoreCornerAttached && restoreCornerPill != null && wm != null) {
            try { wm.removeViewImmediate(restoreCornerPill); } catch (Throwable ignored) {}
            restoreCornerAttached = false;
        }
        if (mapOverlay != null) mapOverlay.onDestroy();
        extVoice.disconnect();
        final NativeVoiceEngine eng = voice;
        voice = null;
        if (eng != null) {
            try {
                voiceExec.execute(new Runnable() {
                    @Override public void run() {
                        try { eng.disconnect(); } catch (Throwable ignored) {}
                        try { eng.close(); } catch (Throwable ignored) {}
                    }
                });
            } catch (Throwable ignored) {}
        }
        try { voiceExec.shutdown(); } catch (Throwable ignored) {}
        try { audioControlExec.shutdown(); } catch (Throwable ignored) {}
        try { hubExec.shutdown(); } catch (Throwable ignored) {}
    }

    private String resolveVoiceHost(String overrideHost) {
        if (overrideHost != null && !overrideHost.trim().isEmpty()) return overrideHost.trim();
        String saved = prefs.getHost();
        if (saved != null && !saved.trim().isEmpty()) return saved.trim();
        return DEFAULT_VOICE_HOST;
    }

    private int resolveVoicePort(int overridePort) {
        if (overridePort > 0) return overridePort;
        int saved = prefs.getPort();
        if (saved > 0) return saved;
        return DEFAULT_VOICE_PORT;
    }

    public void onMicPermissionGranted() {
        userMutedThisSession = false;
        micMuted = false;
        if (!paused) {
            ensureVoiceAndStartAudio();
        }
    }

    private void ensureVoiceAndStartAudio() {
        runVoiceTask(new Runnable() {
            @Override public void run() {
                if (destroyed || paused) return;
                if (voice == null) initVoiceEngineOffUi();
                if (voice == null) return;
                ui.post(new Runnable() {
                    @Override public void run() {
                        if (!destroyed && !paused && hasMicPermission()) {
                            startAudioLoops();
                        }
                        if (!destroyed && panelOpen) refreshActiveTab(lastState);
                        if (!destroyed) updateOrbStatus(lastState);
                    }
                });
            }
        });
    }

    private String resolveCurrentServerKey() {
        if (serverSession.isJoined() && !serverSession.getServerId().isEmpty() && !"none".equals(serverSession.getServerId())) {
            return serverSession.getServerId();
        }
        try {
            String raw = dev.horizon.android.HorizonActivity.getActiveServerJson();
            if (raw != null && raw.length() > 5) {
                org.json.JSONObject o = new org.json.JSONObject(raw);
                String addr = o.optString("address", "").trim();
                if (!addr.isEmpty()) {
                    return FreedomServerSession.isFreedomSmpAddress(addr)
                            ? "freedom_smp" : FreedomServerSession.computeExternalServerId(addr);
                }
            }
        } catch (Throwable ignored) {}
        try {
            String addr = android.system.Os.getenv("FREEDOM_REMOTE_SERVER_ADDR");
            if (addr != null && !addr.trim().isEmpty()) {
                return FreedomServerSession.isFreedomSmpAddress(addr)
                        ? "freedom_smp" : FreedomServerSession.computeExternalServerId(addr);
            }
        } catch (Throwable ignored) {}
        return "freedom_smp";
    }

    private static boolean isBadTokenError(String err) {
        if (err == null || err.isEmpty()) return false;
        String e = err.toLowerCase(Locale.ROOT);
        return e.contains("saved voice link")
                || e.contains("bad token")
                || e.contains("invalid token")
                || e.contains("invalid saved token")
                || e.contains("pair again")
                || e.contains("pair with /voice");
    }

    private void triggerCleanRepairAsync(final int gen, final String statusMsg) {
        if (voiceAuthGen.get() != gen) return;
        prefs.setTokenHex("");
        voiceTokenRejectedThisSession = true;
        voiceAuthInFlight = false;
        voiceShopSyncedForSession = false;
        voiceDiagStatus = statusMsg;
        ui.post(new Runnable() {
            @Override
            public void run() {
                if (destroyed || activity.isFinishing() || !inMultiplayerSession || voiceAuthGen.get() != gen) return;
                if (!repairVoiceCmdSentThisSession) {
                    repairVoiceCmdSentThisSession = true;
                    quietVoiceCmdSentThisSession = true;
                    try {
                        if (activity instanceof dev.horizon.android.HorizonActivity) {
                            ((dev.horizon.android.HorizonActivity) activity).nativeRequestVoiceCommand();
                        }
                    } catch (Throwable ignored) {}
                }
                if (panelOpen && activeTab == 2) refreshActiveTab(lastState);
            }
        });
    }

    private void retryVoiceTokenIfIdle() {
        if (destroyed || !inMultiplayerSession || voiceAuthInFlight || voiceAuthReceivedThisSession || voiceTokenRejectedThisSession) {
            return;
        }
        long now = System.currentTimeMillis();
        if (now - lastVoiceConnectAttemptMs < 5000L) return;
        final String token = prefs.getTokenHex();
        final String user = currentUsername;
        if (token.isEmpty() || user.isEmpty()) return;
        final String h = resolveVoiceHost(null);
        final int p = resolveVoicePort(0);
        final int gen = voiceAuthGen.incrementAndGet();
        lastVoiceConnectAttemptMs = now;
        voiceAuthInFlight = true;
        voiceShopSyncedForSession = false;
        runVoiceTask(new Runnable() {
            @Override
            public void run() {
                if (destroyed || !inMultiplayerSession || voiceAuthGen.get() != gen || voiceAuthReceivedThisSession) {
                    return;
                }
                if (voice == null) initVoiceEngineOffUi();
                NativeVoiceEngine eng = voice;
                if (eng == null) {
                    voiceAuthInFlight = false;
                    return;
                }
                String res;
                try {
                    res = eng.connectToken(h, p, user, token);
                } catch (Throwable err) {
                    res = "ERR:" + err.getMessage();
                }
                if (voiceAuthGen.get() != gen) return;
                if (res != null && "OK".equals(res)) {
                    voiceDiagStatus = "Authenticating voice...";
                } else if (isBadTokenError(res)) {
                    triggerCleanRepairAsync(gen, "Saved token invalid — re-pairing...");
                } else {
                    voiceAuthInFlight = false;
                    voiceDiagStatus = "UDP error: " + (res == null ? "no reply" : res);
                }
            }
        });
    }

    private void teardownServerIsolation() {
        inMultiplayerSession = false;
        voiceAuthGen.incrementAndGet();
        voiceAuthInFlight = false;
        voiceShopSyncedForSession = false;
        voiceTokenRejectedThisSession = false;
        repairVoiceCmdSentThisSession = false;
        retry7sVoiceCmdSentThisSession = false;
        pendingVoiceAuth = null;
        lastVoiceServerKey = "";
        lastVoiceUsername = "";
        voiceAuthReceivedThisSession = false;
        quietVoiceCmdSentThisSession = false;
        extVoice.disconnect();
        serverSession.leaveServer();
        FreedomEconomyClient.clearCache();
        hubState.incomingTrades.clear();
        hubState.outgoingTrades.clear();
        hubState.economyBalance = 0L;
        if (tabAdminBtn != null) tabAdminBtn.setVisibility(View.GONE);
        if (activeTab == 6) activeTab = 0;
        styleTabs();
    }

    private void startExternalVoiceRoom() {
        final String roomId = serverSession.getServerId();
        final String user = currentUsername;
        if (roomId.isEmpty() || "freedom_smp".equals(roomId) || "none".equals(roomId) || user.isEmpty()) return;
        int dim = 0;
        float x = 0f, y = 64f, z = 0f;
        if (dev.horizon.android.HorizonActivity.readMapSnapshot(extPosSnapBuf)) {
            dim = (int) (extPosSnapBuf[3] >> 32);
            x = (float) (extPosSnapBuf[0] / 1000.0);
            y = (float) (extPosSnapBuf[1] / 1000.0);
            z = (float) (extPosSnapBuf[2] / 1000.0);
        }
        extVoice.connect(resolveVoiceHost(null), resolveVoicePort(0), roomId, user, dim, x, y, z);
        voiceDiagStatus = "Isolated Voice (" + roomId + ")";
        if (hasMicPermission() && !audioRunning) startAudioLoops();
    }

    public void onServerJoined(final String username) {
        String srvAddr = "";
        String srvName = "";
        try {
            String raw = dev.horizon.android.HorizonActivity.getActiveServerJson();
            if (raw != null && raw.length() > 5) {
                org.json.JSONObject o = new org.json.JSONObject(raw);
                srvAddr = o.optString("address", "").trim();
                srvName = o.optString("name", "").trim();
            }
        } catch (Throwable ignored) {}
        if (srvAddr.isEmpty()) {
            try {
                String env = android.system.Os.getenv("FREEDOM_REMOTE_SERVER_ADDR");
                if (env != null) srvAddr = env.trim();
            } catch (Throwable ignored) {}
        }
        if (srvAddr.isEmpty()) srvAddr = "stalling-indication.tun.ply.gg:39519";

        final String nextServerKey = FreedomServerSession.isFreedomSmpAddress(srvAddr)
                ? "freedom_smp" : FreedomServerSession.computeExternalServerId(srvAddr);
        final String nextUser = (username != null && !username.isEmpty()) ? username : currentUsername;
        final boolean alreadyConnectedSameSession = inMultiplayerSession
                && lastState != null && lastState.connected
                && nextServerKey.equals(lastVoiceServerKey)
                && !nextUser.isEmpty() && nextUser.equalsIgnoreCase(lastVoiceUsername);

        inMultiplayerSession = true;
        if (!userMutedThisSession) {
            micMuted = false;
        }
        if (alreadyConnectedSameSession) {
            // Preserve live connected session for the exact same server + username.
            if (!audioRunning && !paused && !destroyed) startAudioLoops();
            return;
        }

        // Preserve any fresh voice_auth received just before onServerJoined (TTL 15s).
        PendingVoiceAuth earlyAuth = pendingVoiceAuth;
        long nowJoinMs = System.currentTimeMillis();
        boolean hasFreshPendingAuth = earlyAuth != null
                && (nowJoinMs - earlyAuth.tsMs) <= PENDING_VOICE_AUTH_TTL_MS
                && earlyAuth.code != null && !earlyAuth.code.isEmpty();
        pendingVoiceAuth = null;

        voiceAuthReceivedThisSession = false;
        quietVoiceCmdSentThisSession = false;
        retry7sVoiceCmdSentThisSession = false;
        voiceAuthInFlight = false;
        voiceShopSyncedForSession = false;
        voiceTokenRejectedThisSession = false;
        repairVoiceCmdSentThisSession = false;
        lastVoiceServerKey = nextServerKey;
        lastVoiceUsername = nextUser;
        final int joinGen = voiceAuthGen.incrementAndGet();

        // Strict per-server isolation: tear down previous server state before entering new server.
        extVoice.disconnect();
        FreedomEconomyClient.clearCache();
        hubState.incomingTrades.clear();
        hubState.outgoingTrades.clear();
        hubState.economyBalance = 0L;
        hubState.catalogFetchFailed = false;
        hubState.lastCatalogAutoFetchMs = 0L;
        serverSession.enterServer(srvAddr, srvName);
        if (tabAdminBtn != null) tabAdminBtn.setVisibility(View.GONE);
        styleTabs();

        voiceDiagStatus = "Connecting UDP (" + resolveVoiceHost(null) + ":" + resolveVoicePort(0) + ")...";
        if (username != null && !username.isEmpty()) {
            currentUsername = username;
            prefs.setUsername(username);
            if (mapOverlay != null) {
                mapOverlay.setUsername(username);
                mapOverlay.setServerKey(serverSession.getServerId());
            }
        }

        // External server (Mode B/C): never touch Freedom SMP native voice token or shop API.
        if (serverSession.getMode() != FreedomServerSession.Mode.FREEDOM_SMP) {
            final NativeVoiceEngine oldNative = voice;
            if (oldNative != null) {
                runVoiceTask(new Runnable() {
                    @Override public void run() {
                        try { oldNative.disconnect(); } catch (Throwable ignored) {}
                    }
                });
            }
            FreedomBridgeClient.sendHello();
            voiceDiagStatus = "Isolated room: " + serverSession.getServerId();
            ui.postDelayed(new Runnable() {
                @Override public void run() {
                    if (destroyed || !inMultiplayerSession) return;
                    if (serverSession.getMode() != FreedomServerSession.Mode.FREEDOM_SMP) {
                        if (serverSession.isFeatureUnlocked("voice_3d")) {
                            startExternalVoiceRoom();
                        }
                        if (panelOpen) {
                            lastTabRenderSig = "";
                            refreshActiveTab(lastState);
                        }
                    }
                }
            }, 1500L);
            ui.removeCallbacks(pollScheduleTask);
            ui.postDelayed(pollScheduleTask, panelOpen ? POLL_OPEN_MS : POLL_CLOSED_MS);
            return;
        }
        // Do NOT trigger a system permission dialog inside NativeActivity (it pauses/kills the game).
        // FreedomLauncherActivity requests RECORD_AUDIO upfront; without it, playback still runs!
        if (!hasMicPermission()) {
            ui.post(new Runnable() {
                @Override public void run() {
                    if (!destroyed && !activity.isFinishing()) {
                        try {
                            Toast.makeText(activity,
                                    "Receive-only voice active — enable Mic in Voice tab to talk.",
                                    Toast.LENGTH_SHORT).show();
                        } catch (Throwable ignored) {}
                    }
                }
            });
        }
        // Consume any voice_auth packet that arrived before onServerJoined immediately!
        if (hasFreshPendingAuth) {
            onAutoVoiceAuth(earlyAuth.username, earlyAuth.code, earlyAuth.host, earlyAuth.port);
            return;
        }
        final String token = prefs.getTokenHex();
        final String user = currentUsername;
        final String h = resolveVoiceHost(null);
        final int p = resolveVoicePort(0);
        if (!token.isEmpty() && !user.isEmpty()) {
            voiceAuthInFlight = true;
            lastVoiceConnectAttemptMs = System.currentTimeMillis();
        }
        runVoiceTask(new Runnable() {
            @Override
            public void run() {
                if (destroyed || !inMultiplayerSession || voiceAuthGen.get() != joinGen || voiceAuthReceivedThisSession) {
                    return;
                }
                if (voice == null) initVoiceEngineOffUi();
                NativeVoiceEngine eng = voice;
                if (eng == null) {
                    voiceAuthInFlight = false;
                    return;
                }
                if (!token.isEmpty() && !user.isEmpty() && !voiceTokenRejectedThisSession) {
                    String res;
                    try {
                        res = eng.connectToken(h, p, user, token);
                    } catch (Throwable err) {
                        res = "ERR:" + err.getMessage();
                    }
                    if (voiceAuthGen.get() != joinGen) return;
                    if (res != null && "OK".equals(res)) {
                        voiceDiagStatus = "Authenticating voice...";
                    } else if (isBadTokenError(res)) {
                        triggerCleanRepairAsync(joinGen, "Saved token invalid — re-pairing...");
                    } else {
                        voiceAuthInFlight = false;
                        voiceDiagStatus = "UDP error: " + (res == null ? "no reply" : res);
                    }
                }
                ui.post(new Runnable() {
                    @Override public void run() {
                        if (!destroyed && !paused && !activity.isFinishing()) {
                            startAudioLoops();
                            pollVoiceAsync();
                        }
                    }
                });
            }
        });
        // Zero-Fail Auto-Pair step 1 (t=2.5s): quietly send /voice once if not connected & no auth arrived.
        ui.postDelayed(new Runnable() {
            @Override
            public void run() {
                if (destroyed || activity.isFinishing() || !inMultiplayerSession || voiceAuthGen.get() != joinGen) return;
                boolean connectedNow = (lastState != null && lastState.connected);
                if (!connectedNow && !voiceAuthReceivedThisSession && !quietVoiceCmdSentThisSession) {
                    quietVoiceCmdSentThisSession = true;
                    voiceDiagStatus = "Pairing via /voice...";
                    try {
                        if (activity instanceof dev.horizon.android.HorizonActivity) {
                            ((dev.horizon.android.HorizonActivity) activity).nativeRequestVoiceCommand();
                        }
                    } catch (Throwable ignored) {}
                    if (panelOpen && activeTab == 2) refreshActiveTab(lastState);
                }
            }
        }, 2500L);
        // Zero-Fail Auto-Pair step 2 (t=7.0s): retry /voice once more if still disconnected.
        ui.postDelayed(new Runnable() {
            @Override
            public void run() {
                if (destroyed || activity.isFinishing() || !inMultiplayerSession || voiceAuthGen.get() != joinGen) return;
                boolean connectedNow = (lastState != null && lastState.connected);
                if (!connectedNow && !voiceAuthReceivedThisSession && !retry7sVoiceCmdSentThisSession) {
                    retry7sVoiceCmdSentThisSession = true;
                    voiceDiagStatus = "Retrying /voice pairing...";
                    try {
                        if (activity instanceof dev.horizon.android.HorizonActivity) {
                            ((dev.horizon.android.HorizonActivity) activity).nativeRequestVoiceCommand();
                        }
                    } catch (Throwable ignored) {}
                    if (panelOpen && activeTab == 2) refreshActiveTab(lastState);
                }
            }
        }, 7000L);
        if (FreedomPinStore.isEnabled(activity)) {
            final String pin = FreedomPinStore.loadPin(activity);
            if (!pin.isEmpty()) {
                ui.postDelayed(new Runnable() {
                    @Override
                    public void run() {
                        callbacks.onSubmitPinNow(pin);
                    }
                }, 1500);
            }
        }
    }

    public void onAutoVoiceAuth(final String username, final String code, final String host, final int port) {
        if (code == null || code.trim().isEmpty()) return;
        // Persist any valid non-empty host/port immediately so cold launches always have a valid fallback.
        if (host != null && !host.trim().isEmpty()) prefs.setHost(host.trim());
        if (port > 0) prefs.setPort(port);

        // If voice_auth arrives before onServerJoined, queue it (TTL 15s) instead of losing it!
        if (!inMultiplayerSession) {
            pendingVoiceAuth = new PendingVoiceAuth(username, code.trim(), host, port, System.currentTimeMillis());
            if (username != null && !username.isEmpty()) {
                currentUsername = username;
                prefs.setUsername(username);
            }
            return;
        }
        // Skip redundant re-pairing if already connected cleanly for the same username.
        if (lastState != null && lastState.connected && !voiceTokenRejectedThisSession
                && (username == null || username.isEmpty() || username.equalsIgnoreCase(currentUsername))) {
            return;
        }

        pendingVoiceAuth = null;
        voiceAuthReceivedThisSession = true;
        voiceShopSyncedForSession = false;
        voiceAuthInFlight = true;
        voiceTokenRejectedThisSession = false;
        lastVoiceConnectAttemptMs = System.currentTimeMillis();
        final int pairGen = voiceAuthGen.incrementAndGet();
        if (!userMutedThisSession) {
            micMuted = false;
        }
        if (username != null && !username.isEmpty()) {
            currentUsername = username;
            prefs.setUsername(username);
            if (mapOverlay != null) {
                mapOverlay.setUsername(username);
                mapOverlay.setServerKey(resolveCurrentServerKey());
            }
        }
        final String user = currentUsername;
        final String h = resolveVoiceHost(host);
        final int p = resolveVoicePort(port);
        final String cleanCode = code.trim();
        voiceDiagStatus = "Pairing with " + h + ":" + p + "...";
        final long[] retryDelaysMs = {0L, 1500L, 3500L};
        runVoiceTask(new Runnable() {
            @Override
            public void run() {
                if (destroyed || !inMultiplayerSession || voiceAuthGen.get() != pairGen) return;
                if (voice == null) initVoiceEngineOffUi();
                NativeVoiceEngine eng = voice;
                if (eng == null) {
                    voiceAuthInFlight = false;
                    return;
                }
                String res = null;
                for (int attempt = 0; attempt < retryDelaysMs.length; attempt++) {
                    if (destroyed || !inMultiplayerSession || voiceAuthGen.get() != pairGen) return;
                    long delay = retryDelaysMs[attempt];
                    if (delay > 0L) {
                        voiceDiagStatus = "Retrying pair (" + (attempt + 1) + "/" + retryDelaysMs.length + ")...";
                        try { Thread.sleep(delay); } catch (InterruptedException ie) { return; }
                    }
                    if (destroyed || !inMultiplayerSession || voiceAuthGen.get() != pairGen) return;
                    try {
                        res = eng.pair(h, p, user, cleanCode);
                    } catch (Throwable err) {
                        res = "ERR:" + err.getMessage();
                    }
                    if (res != null && ("OK".equals(res) || res.startsWith("OK:"))) {
                        break;
                    }
                }
                if (voiceAuthGen.get() != pairGen) return;
                if (res != null && ("OK".equals(res) || res.startsWith("OK:"))) {
                    String tok = res.startsWith("OK:") ? res.substring(3).trim() : "";
                    if (!tok.isEmpty()) prefs.setTokenHex(tok);
                    voiceDiagStatus = "Confirming voice link...";
                    ui.post(new Runnable() {
                        @Override
                        public void run() {
                            if (destroyed || activity.isFinishing()) return;
                            try {
                                FreedomGlassKit.showToast(activity, "3D Voice & Shop connected!", FreedomGlassKit.EMERALD);
                            } catch (Throwable ignored) {}
                            startAudioLoops();
                            pollVoiceAsync();
                            ui.removeCallbacks(pollScheduleTask);
                            ui.postDelayed(pollScheduleTask, 250L);
                        }
                    });
                } else {
                    voiceAuthInFlight = false;
                    final String errMsg = (res == null || res.isEmpty()) ? "UDP timeout / no reply" : res;
                    voiceDiagStatus = "Pair failed (" + errMsg + ")";
                    ui.post(new Runnable() {
                        @Override public void run() {
                            if (!destroyed && panelOpen && activeTab == 2) refreshActiveTab(lastState);
                        }
                    });
                }
            }
        });
    }

    private void initVoiceEngineOffUi() {
        if (voice != null || destroyed) return;
        try {
            NativeVoiceEngine eng = new NativeVoiceEngine();
            eng.setRange(prefs.getRange());
            eng.setNoiseGate(prefs.getNoiseGate());
            eng.setNoiseCancel(noiseCancel);
            eng.setTeam(prefs.getTeamMode(), prefs.getTeamName());
            voice = eng;
        } catch (Throwable t) {
            voice = null;
        }
    }

    private void applyNoiseCancelLive() {
        if (!noiseCancel) extNoiseCanceller.reset();
        NoiseSuppressor ns = activeNoiseSuppressor;
        if (ns != null) {
            try { ns.setEnabled(noiseCancel); } catch (Throwable ignored) {}
        }
        final boolean on = noiseCancel;
        runVoiceTask(new Runnable() {
            @Override public void run() {
                NativeVoiceEngine eng = voice;
                if (eng != null) eng.setNoiseCancel(on);
            }
        });
    }

    private boolean hasMicPermission() {
        return activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED;
    }

    private void ensureMicPermission() {
        if (!hasMicPermission()) {
            try {
                activity.requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, REQ_RECORD_AUDIO);
            } catch (Throwable ignored) {}
        }
    }

    private void requestMicOrOpenSettings() {
        if (hasMicPermission()) {
            onMicPermissionGranted();
            return;
        }
        boolean canAsk = true;
        try {
            if (micPermRequested && !activity.shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)) {
                canAsk = false;
            }
        } catch (Throwable ignored) {}
        micPermRequested = true;
        if (canAsk) {
            ensureMicPermission();
        } else {
            try {
                Intent i = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                        Uri.fromParts("package", activity.getPackageName(), null));
                i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                activity.startActivity(i);
                Toast.makeText(activity, "Enable Microphone permission in App Settings", Toast.LENGTH_LONG).show();
            } catch (Throwable ignored) {
                ensureMicPermission();
            }
        }
    }

    private void startAudioLoops() {
        if (destroyed || paused) return;
        final int gen = audioGeneration.incrementAndGet();
        try {
            audioControlExec.execute(new Runnable() {
                @Override public void run() {
                    if (destroyed || paused || audioGeneration.get() != gen) return;
                    if (voice == null) initVoiceEngineOffUi();
                    // External-relay voice is pure Java, so it still works if the native
                    // voice engine failed to load; only block when neither path is usable.
                    if ((voice == null && !extVoice.isConnected()) || audioGeneration.get() != gen) return;
                    // Guarantee previous AudioRecord/AudioTrack are fully stopped and released
                    // BEFORE opening new ones (prevents MediaTek double-open HAL crash).
                    stopAndReleaseActiveAudioSync();
                    if (destroyed || paused || audioGeneration.get() != gen) return;
                    audioRunning = true;
                    spawnAudioThreads(gen);
                }
            });
        } catch (Throwable t) {
            android.util.Log.w("FreedomVoice", "startAudioLoops enqueue failed: " + t.getMessage());
        }
    }

    private void stopAndReleaseActiveAudioSync() {
        audioRunning = false;
        selfSpeaking = false;
        Thread mt = micThread;
        Thread pt = playThread;
        micThread = null;
        playThread = null;
        AudioRecord rec = activeRec;
        activeRec = null;
        AudioTrack track = activeTrack;
        activeTrack = null;
        if (mt != null) mt.interrupt();
        if (pt != null) pt.interrupt();
        if (rec != null) {
            try { rec.stop(); } catch (Throwable ignored) {}
            try { rec.release(); } catch (Throwable ignored) {}
        }
        if (track != null) {
            try { track.stop(); } catch (Throwable ignored) {}
            try { track.release(); } catch (Throwable ignored) {}
        }
        if (mt != null && mt != Thread.currentThread()) {
            try { mt.join(350L); } catch (Throwable ignored) {}
        }
        if (pt != null && pt != Thread.currentThread()) {
            try { pt.join(350L); } catch (Throwable ignored) {}
        }
    }

    private static short softClipPcm(int sample) {
        if (sample > 30000) {
            int over = sample - 30000;
            sample = 30000 + (over * 2767) / (over + 4096);
        } else if (sample < -30000) {
            int over = -sample - 30000;
            sample = -(30000 + (over * 2767) / (over + 4096));
        }
        return (short) Math.max(-32767, Math.min(32767, sample));
    }

    private static final int[] MIC_AUDIO_SOURCES = {
            MediaRecorder.AudioSource.VOICE_COMMUNICATION,
            MediaRecorder.AudioSource.MIC,
            MediaRecorder.AudioSource.DEFAULT
    };

    private AudioRecord openSafeAudioRecordFrom(int minBuf, int startIndex) {
        int bufSize = Math.max(minBuf * 2, FRAME_SAMPLES * 8);
        for (int idx = startIndex; idx < MIC_AUDIO_SOURCES.length; idx++) {
            int src = MIC_AUDIO_SOURCES[idx];
            AudioRecord candidate = null;
            try {
                candidate = new AudioRecord(
                        src,
                        SAMPLE_RATE,
                        AudioFormat.CHANNEL_IN_MONO,
                        AudioFormat.ENCODING_PCM_16BIT,
                        bufSize);
                if (candidate.getState() == AudioRecord.STATE_INITIALIZED) {
                    lastOpenedMicSourceIdx = idx;
                    return candidate;
                }
                android.util.Log.w("FreedomVoice", "AudioRecord source=" + src + " not initialized (state=" + candidate.getState() + ")");
                candidate.release();
            } catch (Throwable err) {
                android.util.Log.w("FreedomVoice", "AudioRecord source=" + src + " failed: " + err.getMessage());
                if (candidate != null) {
                    try { candidate.release(); } catch (Throwable ignored) {}
                }
            }
        }
        return null;
    }

    private volatile int lastOpenedMicSourceIdx = 0;

    private void spawnAudioThreads(final int gen) {
        if (hasMicPermission()) {
            Thread mt = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_MORE_FAVORABLE);
                    } catch (Throwable ignored) {}
                    int minBuf = AudioRecord.getMinBufferSize(
                            SAMPLE_RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
                    if (minBuf <= 0) {
                        android.util.Log.w("FreedomVoice", "AudioRecord.getMinBufferSize failed: " + minBuf);
                        return;
                    }
                    int srcIdx = 0;
                    while (srcIdx < MIC_AUDIO_SOURCES.length && audioRunning && audioGeneration.get() == gen && !Thread.currentThread().isInterrupted()) {
                        AudioRecord rec = openSafeAudioRecordFrom(minBuf, srcIdx);
                        if (rec == null || audioGeneration.get() != gen) {
                            if (rec != null) { try { rec.release(); } catch (Throwable ignored) {} }
                            return;
                        }
                        srcIdx = lastOpenedMicSourceIdx;
                        activeRec = rec;
                        AcousticEchoCanceler aec = null;
                        NoiseSuppressor ns = null;
                        AutomaticGainControl agc = null;
                        boolean retryNextSource = false;
                        try {
                            int sessionId = rec.getAudioSessionId();
                            try {
                                if (AcousticEchoCanceler.isAvailable()) {
                                    aec = AcousticEchoCanceler.create(sessionId);
                                    if (aec != null) {
                                        aec.setEnabled(true);
                                        android.util.Log.i("FreedomVoice", "Hardware AcousticEchoCanceler enabled");
                                    }
                                }
                            } catch (Throwable ignored) {}
                            try {
                                if (NoiseSuppressor.isAvailable()) {
                                    ns = NoiseSuppressor.create(sessionId);
                                    if (ns != null) {
                                        ns.setEnabled(noiseCancel);
                                        android.util.Log.i("FreedomVoice", "Hardware NoiseSuppressor attached (enabled=" + noiseCancel + ")");
                                    }
                                    activeNoiseSuppressor = ns;
                                }
                            } catch (Throwable ignored) {}
                            try {
                                if (AutomaticGainControl.isAvailable()) {
                                    agc = AutomaticGainControl.create(sessionId);
                                    if (agc != null) agc.setEnabled(true);
                                }
                            } catch (Throwable ignored) {}
                            rec.startRecording();
                            if (rec.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING) {
                                android.util.Log.w("FreedomVoice", "AudioRecord source=" + MIC_AUDIO_SOURCES[srcIdx] + " failed to enter RECORDING state");
                                retryNextSource = (srcIdx + 1 < MIC_AUDIO_SOURCES.length);
                            } else {
                                short[] buf = new short[FRAME_SAMPLES];
                                long lastUiMeterMs = 0L;
                                int consecutiveErrors = 0;
                                int zeroFrames = 0;
                                while (audioRunning && audioGeneration.get() == gen && !Thread.currentThread().isInterrupted()) {
                                    int n = rec.read(buf, 0, FRAME_SAMPLES);
                                    if (n <= 0) {
                                        consecutiveErrors++;
                                        android.util.Log.w("FreedomVoice", "AudioRecord.read err=" + n + " (" + consecutiveErrors + "/5)");
                                        if (consecutiveErrors >= 5) {
                                            retryNextSource = (srcIdx + 1 < MIC_AUDIO_SOURCES.length);
                                            break;
                                        }
                                        try { Thread.sleep(25L); } catch (InterruptedException ie) { break; }
                                        continue;
                                    }
                                    consecutiveErrors = 0;
                                    NativeVoiceEngine eng = voice;
                                    if (n == FRAME_SAMPLES && (eng != null || extVoice.isConnected())) {
                                        boolean rawTx = !micMuted && !deafened && (!pttMode || pttHeld);
                                        if (rawTx) {
                                            boolean allZero = true;
                                            for (int i = 0; i < n; i++) {
                                                if (buf[i] != 0) { allZero = false; break; }
                                            }
                                            if (allZero) {
                                                zeroFrames++;
                                                if (zeroFrames >= 100 && srcIdx + 1 < MIC_AUDIO_SOURCES.length) {
                                                    android.util.Log.w("FreedomVoice", "AudioRecord source=" + MIC_AUDIO_SOURCES[srcIdx] + " produced 2s all-zero PCM; falling back");
                                                    retryNextSource = true;
                                                    break;
                                                }
                                            } else {
                                                zeroFrames = 0;
                                            }
                                        } else {
                                            zeroFrames = 0;
                                        }
                                        float gain = Math.max(0f, Math.min(1.5f, micVolumePct / 100.0f));
                                        double sumSq = 0.0;
                                        if (rawTx) {
                                            if (extVoice.isConnected() && noiseCancel) {
                                                extNoiseCanceller.processFrame(buf);
                                            }
                                            for (int i = 0; i < n; i++) {
                                                short g = softClipPcm(Math.round(buf[i] * gain));
                                                buf[i] = g;
                                                if ((i & 3) == 0) {
                                                    double v = g;
                                                    sumSq += v * v;
                                                }
                                            }
                                        }
                                        double rms = rawTx ? Math.sqrt(sumSq / (n / 4.0)) : 0.0;
                                        int pct = rawTx ? (int) Math.min(100, Math.round((rms / 3200.0) * 100.0)) : 0;
                                        long nowMs = System.currentTimeMillis();
                                        double gateThreshold = (noiseGatePct / 100.0) * 3200.0;
                                        float spkRms = remotePlaybackRms;
                                        boolean ducking = (spkRms > 120f) && !isHeadsetConnected();
                                        double effectiveThreshold = ducking
                                                ? (gateThreshold + spkRms * 0.45)
                                                : gateThreshold;
                                        if (ducking && rawTx && rms < effectiveThreshold) {
                                            for (int i = 0; i < n; i++) {
                                                buf[i] = (short) (buf[i] / 3);
                                            }
                                        }
                                        boolean gateOpen = (noiseGatePct <= 0 && !ducking) || (rms >= effectiveThreshold);
                                        if (rawTx && gateOpen) {
                                            noiseGateHangoverUntilMs = nowMs + 180L;
                                        }
                                        boolean tx = rawTx && (gateOpen || nowMs < noiseGateHangoverUntilMs || (pttMode && pttHeld));
                                        micRmsPercent = tx ? pct : 0;
                                        selfSpeaking = tx && (rms > Math.max(280.0, effectiveThreshold));
                                        try {
                                            if (extVoice.isConnected()) {
                                                if (tx) extVoice.sendPcmFrame(buf, currentRange);
                                            } else if (eng != null) {
                                                eng.pushMicPcm(buf, tx, tx);
                                            }
                                        } catch (Throwable ignored) {}
                                        if (panelOpen && activeTab == 2 && "voice".equals(hubState.voiceSubTab) && (nowMs - lastUiMeterMs) >= 110L) {
                                            lastUiMeterMs = nowMs;
                                            pendingMeterPct = micRmsPercent;
                                            ui.post(meterUpdateTask);
                                        }
                                    }
                                }
                            }
                        } catch (Throwable t) {
                            android.util.Log.w("FreedomVoice", "micThread stopped: " + t.getMessage());
                            retryNextSource = (srcIdx + 1 < MIC_AUDIO_SOURCES.length);
                        } finally {
                            selfSpeaking = false;
                            micRmsPercent = 0;
                            if (activeNoiseSuppressor == ns) activeNoiseSuppressor = null;
                            if (aec != null) { try { aec.release(); } catch (Throwable ignored) {} }
                            if (ns != null) { try { ns.release(); } catch (Throwable ignored) {} }
                            if (agc != null) { try { agc.release(); } catch (Throwable ignored) {} }
                            if (activeRec == rec) activeRec = null;
                            try { rec.stop(); } catch (Throwable ignored) {}
                            try { rec.release(); } catch (Throwable ignored) {}
                        }
                        if (retryNextSource && audioRunning && audioGeneration.get() == gen) {
                            srcIdx++;
                            continue;
                        }
                        break;
                    }
                }
            }, "freedom-voice-mic");
            mt.setDaemon(true);
            micThread = mt;
            mt.start();
        } else {
            micThread = null;
            android.util.Log.i("FreedomVoice", "Mic permission not granted — running receive-only audio playback");
        }

        Thread pt = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_MORE_FAVORABLE);
                } catch (Throwable ignored) {}
                int minBuf = AudioTrack.getMinBufferSize(
                        SAMPLE_RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT);
                if (minBuf <= 0) {
                    android.util.Log.w("FreedomVoice", "AudioTrack.getMinBufferSize failed: " + minBuf);
                    return;
                }
                AudioTrack track = null;
                try {
                    // USAGE_GAME keeps Android out of MediaTek VoIP call-routing mode
                    // so Horizon's game audio stays clean and FPS never drops.
                    track = new AudioTrack.Builder()
                            .setAudioAttributes(new AudioAttributes.Builder()
                                    .setUsage(AudioAttributes.USAGE_GAME)
                                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                                    .build())
                            .setAudioFormat(new AudioFormat.Builder()
                                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                                    .setSampleRate(SAMPLE_RATE)
                                    .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                                    .build())
                            .setBufferSizeInBytes(Math.max(minBuf * 2, FRAME_SAMPLES * 24))
                            .setTransferMode(AudioTrack.MODE_STREAM)
                            .build();
                    if (track.getState() != AudioTrack.STATE_INITIALIZED) {
                        android.util.Log.w("FreedomVoice", "AudioTrack not initialized (state=" + track.getState() + ")");
                        return;
                    }
                    if (audioGeneration.get() != gen) return;
                    activeTrack = track;
                    track.play();
                    short[] stereo = new short[FRAME_SAMPLES * 2];
                    int consecutiveErrors = 0;
                    while (audioRunning && audioGeneration.get() == gen && !Thread.currentThread().isInterrupted()) {
                        NativeVoiceEngine eng = voice;
                        if (extVoice.isConnected() && !deafened) {
                            if (extVoice.pollMixedStereo(extStereoBuf)) {
                                double sumSq = 0.0;
                                for (int i = 0; i < extStereoBuf.length; i++) {
                                    short s = softClipPcm(extStereoBuf[i]);
                                    extStereoBuf[i] = s;
                                    if ((i & 7) == 0) sumSq += (double) s * s;
                                }
                                float frameRms = (float) Math.sqrt(sumSq / (extStereoBuf.length / 8.0));
                                float prevRms = remotePlaybackRms;
                                remotePlaybackRms = frameRms > prevRms ? frameRms : (prevRms * 0.87f);
                                int wrote = track.write(extStereoBuf, 0, extStereoBuf.length);
                                if (wrote <= 0) Thread.sleep(20L);
                            } else {
                                remotePlaybackRms = remotePlaybackRms * 0.87f;
                                Thread.sleep(15L);
                            }
                        } else if (eng != null && !deafened) {
                            try { eng.mixStereoPcm(stereo); } catch (Throwable ignored) {}
                            double sumSq = 0.0;
                            for (int i = 0; i < stereo.length; i++) {
                                short s = softClipPcm(stereo[i]);
                                stereo[i] = s;
                                if ((i & 7) == 0) sumSq += (double) s * s;
                            }
                            float frameRms = (float) Math.sqrt(sumSq / (stereo.length / 8.0));
                            float prevRms = remotePlaybackRms;
                            remotePlaybackRms = frameRms > prevRms ? frameRms : (prevRms * 0.87f);
                            int wrote = track.write(stereo, 0, stereo.length);
                            if (wrote <= 0) {
                                consecutiveErrors++;
                                android.util.Log.w("FreedomVoice", "AudioTrack.write err=" + wrote + " (" + consecutiveErrors + "/5)");
                                if (consecutiveErrors >= 5) break;
                                Thread.sleep(25L);
                                continue;
                            }
                            consecutiveErrors = 0;
                        } else {
                            remotePlaybackRms = 0f;
                            Thread.sleep(20L);
                        }
                    }
                } catch (Throwable t) {
                    android.util.Log.w("FreedomVoice", "playThread stopped: " + t.getMessage());
                } finally {
                    remotePlaybackRms = 0f;
                    if (activeTrack == track) activeTrack = null;
                    if (track != null) {
                        try { track.stop(); } catch (Throwable ignored) {}
                        try { track.release(); } catch (Throwable ignored) {}
                    }
                }
            }
        }, "freedom-voice-play");
        pt.setDaemon(true);
        playThread = pt;
        pt.start();
    }

    private void stopAudioLoops() {
        final int gen = audioGeneration.incrementAndGet();
        audioRunning = false;
        selfSpeaking = false;
        micRmsPercent = 0;
        ui.removeCallbacks(meterUpdateTask);
        try {
            audioControlExec.execute(new Runnable() {
                @Override public void run() {
                    if (audioGeneration.get() >= gen) {
                        stopAndReleaseActiveAudioSync();
                    }
                }
            });
        } catch (Throwable t) {
            Thread mt = micThread;
            Thread pt = playThread;
            if (mt != null) mt.interrupt();
            if (pt != null) pt.interrupt();
        }
    }

    private void buildOrbView() {
        orbContainer = new FrameLayout(activity);
        orbContainer.setClipChildren(false);
        orbContainer.setClipToPadding(false);

        orbIconView = new ImageView(activity);
        sleekOrbDrawable = new FreedomGlassKit.SleekOrbDrawable();
        sleekOrbDrawable.setState(FreedomGlassKit.GOLD_BRIGHT, 0);
        orbIconView.setImageDrawable(sleekOrbDrawable);
        orbIconView.setScaleType(ImageView.ScaleType.FIT_CENTER);

        orbBgDrawable = new GradientDrawable();
        orbBgDrawable.setShape(GradientDrawable.OVAL);
        orbBgDrawable.setColor(0x00000000);
        orbBgDrawable.setStroke(0, 0x00000000);
        orbIconView.setElevation(dp(8));

        FrameLayout.LayoutParams iconLp = new FrameLayout.LayoutParams(dp(36), dp(36));
        iconLp.gravity = Gravity.CENTER;
        orbContainer.addView(orbIconView, iconLp);

        // Red dot badge when muted
        muteDotView = new View(activity);
        GradientDrawable dotBg = new GradientDrawable();
        dotBg.setShape(GradientDrawable.OVAL);
        dotBg.setColor(COL_ROSE);
        dotBg.setStroke(dp(1), 0xFF05080F);
        muteDotView.setBackground(dotBg);
        muteDotView.setVisibility(View.GONE);
        FrameLayout.LayoutParams dotLp = new FrameLayout.LayoutParams(dp(11), dp(11));
        dotLp.gravity = Gravity.TOP | Gravity.END;
        dotLp.topMargin = dp(2);
        dotLp.rightMargin = dp(2);
        orbContainer.addView(muteDotView, dotLp);

        // Cyan/Gold badge dot for incoming Trade / TPA requests (separate from mic mute)
        alertDotView = new View(activity);
        GradientDrawable alertBg = new GradientDrawable();
        alertBg.setShape(GradientDrawable.OVAL);
        alertBg.setColor(COL_CYAN);
        alertBg.setStroke(dp(1), 0xFF05080F);
        alertDotView.setBackground(alertBg);
        alertDotView.setVisibility(View.GONE);
        FrameLayout.LayoutParams alertLp = new FrameLayout.LayoutParams(dp(10), dp(10));
        alertLp.gravity = Gravity.BOTTOM | Gravity.START;
        alertLp.bottomMargin = dp(2);
        alertLp.leftMargin = dp(2);
        orbContainer.addView(alertDotView, alertLp);

        orbContainer.setOnTouchListener(new View.OnTouchListener() {
            private float downRawX, downRawY;
            private int startX, startY;
            private boolean dragged;
            private long lastTapTime = 0;
            private final Runnable singleTapRunnable = new Runnable() {
                @Override public void run() { togglePanel(); }
            };

            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                switch (ev.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        wakeOrb();
                        downRawX = ev.getRawX();
                        downRawY = ev.getRawY();
                        startX = orbParams != null ? orbParams.x : 0;
                        startY = orbParams != null ? orbParams.y : dp(52);
                        dragged = false;
                        v.animate().scaleX(0.92f).scaleY(0.92f).setDuration(80).start();
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        float dx = ev.getRawX() - downRawX;
                        float dy = ev.getRawY() - downRawY;
                        if (Math.abs(dx) > dp(6) || Math.abs(dy) > dp(6)) {
                            dragged = true;
                            ui.removeCallbacks(singleTapRunnable);
                            if (orbParams != null && orbAttached && wm != null) {
                                DisplayMetrics dm = activity.getResources().getDisplayMetrics();
                                orbParams.x = Math.max(0, Math.min(dm.widthPixels - dp(50), Math.round(startX + dx)));
                                orbParams.y = Math.max(dp(8), Math.min(dm.heightPixels - dp(58), Math.round(startY + dy)));
                                ui.removeCallbacks(orbDragApply);
                                ui.post(orbDragApply);
                            }
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        v.animate().scaleX(1f).scaleY(1f).setDuration(120).start();
                        if (dragged) {
                            snapOrbToNearestEdge();
                        } else {
                            long now = System.currentTimeMillis();
                            if (now - lastTapTime < 280) {
                                // Double-tap shortcut: instant Mic Mute/Unmute!
                                ui.removeCallbacks(singleTapRunnable);
                                lastTapTime = 0;
                                micMuted = !micMuted;
                                userMutedThisSession = micMuted;
                                if (!micMuted && hasMicPermission() && !audioRunning) ensureVoiceAndStartAudio();
                                v.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP);
                                // Replace ugly OS Toast on orb double-tap with sleek top-center glass pill!
        FreedomGlassKit.showToast(activity, micMuted ? "Mic Muted" : "Mic Live", micMuted ? FreedomGlassKit.CORAL : FreedomGlassKit.EMERALD);
                                if (muteDotView != null) muteDotView.setVisibility(micMuted ? View.VISIBLE : View.GONE);
                                updateOrbStatus(lastState);
                            } else {
                                lastTapTime = now;
                                ui.postDelayed(singleTapRunnable, 240);
                            }
                        }
                        scheduleOrbDim();
                        return true;
                }
                return false;
            }
        });
    }

    private void snapOrbToNearestEdge() {
        if (orbContainer == null || orbParams == null || !orbAttached || wm == null) return;
        int parentW = activity.getResources().getDisplayMetrics().widthPixels;
        int toX = (orbParams.x + dp(25) < parentW / 2) ? dp(8) : (parentW - dp(58));
        orbParams.x = toX;
        try { wm.updateViewLayout(orbContainer, orbParams); } catch (Throwable ignored) {}
    }

    private void wakeOrb() {
        ui.removeCallbacks(dimOrbTask);
        if (orbContainer != null) {
            orbContainer.setAlpha(1.0f);
        }
    }

    private void scheduleOrbDim() {
        ui.removeCallbacks(dimOrbTask);
        ui.postDelayed(dimOrbTask, 4000);
    }

    private void buildPanelOverlay() {
        panelScrim = new FrameLayout(activity);
        panelScrim.setBackgroundColor(0x70000000);
        panelScrim.setClickable(true);
        panelScrim.setFocusable(false);
        panelScrim.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { closePanelAnimated(); }
        });

        // Clean flat-dark sheet: ONE header, TOP 5-tab bar, FULL-WIDTH content, ONE close button.
        panelCard = new LinearLayout(activity);
        panelCard.setOrientation(LinearLayout.VERTICAL);
        panelCard.setClickable(true);
        panelCard.setBackground(FreedomGlassKit.sheetBg(activity));
        panelCard.setElevation(dp(16));

        // Clean single header
        LinearLayout topBar = new LinearLayout(activity);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);
        topBar.setPadding(dp(16), dp(10), dp(12), dp(8));

        TextView topTitle = new TextView(activity);
        topTitle.setText("Freedom SMP");
        topTitle.setTextColor(FreedomGlassKit.TEXT);
        topTitle.setTextSize(13.5f);
        topTitle.setTypeface(Typeface.DEFAULT_BOLD);
        topTitle.setSingleLine(true);
        topTitle.setEllipsize(android.text.TextUtils.TruncateAt.END);
        topBar.addView(topTitle, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        topCoinsView = new TextView(activity);
        topCoinsView.setText("0c");
        topCoinsView.setTextColor(FreedomGlassKit.GOLD_BRIGHT);
        topCoinsView.setTextSize(10.5f);
        topCoinsView.setTypeface(Typeface.DEFAULT_BOLD);
        topCoinsView.setPadding(dp(9), dp(4), dp(9), dp(4));
        topCoinsView.setBackground(FreedomGlassKit.pillBg(activity, 0xFF1F2633, FreedomGlassKit.RIM_SUBTLE));
        LinearLayout.LayoutParams tcLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        tcLp.rightMargin = dp(6);
        topBar.addView(topCoinsView, tcLp);

        topPingView = new TextView(activity);
        topPingView.setText("--ms");
        topPingView.setTextColor(FreedomGlassKit.TEXT_SEC);
        topPingView.setTextSize(10.2f);
        topPingView.setTypeface(Typeface.DEFAULT_BOLD);
        topPingView.setPadding(dp(9), dp(4), dp(9), dp(4));
        topPingView.setBackground(FreedomGlassKit.pillBg(activity, 0xFF1F2633, FreedomGlassKit.RIM_SUBTLE));
        topPingView.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (!hasMicPermission()) {
                    requestMicOrOpenSettings();
                    return;
                }
                micMuted = !micMuted;
                userMutedThisSession = micMuted;
                if (!micMuted && !audioRunning) ensureVoiceAndStartAudio();
                updateOrbStatus(lastState);
                FreedomGlassKit.showToast(activity, micMuted ? "Mic Muted" : "Mic Live",
                        micMuted ? FreedomGlassKit.CORAL : FreedomGlassKit.EMERALD);
                if (panelOpen && (activeTab == 0 || activeTab == 2)) {
                    lastTabRenderSig = "";
                    refreshActiveTab(lastState);
                }
            }
        });
        LinearLayout.LayoutParams tpLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        tpLp.rightMargin = dp(8);
        topBar.addView(topPingView, tpLp);

        // Keep refs null (FPS/Head toggles live cleanly in Settings -> Display & Home quick tiles).
        topFpsToggleBtn = null;
        topHeadToggleBtn = null;
        mapToggleBtn = null;
        masterHudBtn = null;
        footerStatusView = null;
        footerMicBtn = null;
        headerStatusView = null;

        TextView topCloseBtn = new TextView(activity);
        topCloseBtn.setText("✕");
        topCloseBtn.setGravity(Gravity.CENTER);
        topCloseBtn.setTextColor(FreedomGlassKit.TEXT);
        topCloseBtn.setTextSize(12.5f);
        topCloseBtn.setTypeface(Typeface.DEFAULT_BOLD);
        topCloseBtn.setBackground(FreedomGlassKit.pillBg(activity, 0xFF162235, FreedomGlassKit.RIM_SUBTLE));
        topCloseBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { closePanelAnimated(); }
        });
        topBar.addView(topCloseBtn, new LinearLayout.LayoutParams(dp(30), dp(30)));
        panelCard.addView(topBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        // Clean horizontal 5-tab top navigation bar (gives 100% width to content!)
        LinearLayout navWrap = new LinearLayout(activity);
        navWrap.setOrientation(LinearLayout.HORIZONTAL);
        navWrap.setPadding(dp(12), dp(2), dp(12), dp(8));

        LinearLayout navBar = new LinearLayout(activity);
        navBar.setOrientation(LinearLayout.HORIZONTAL);
        navBar.setPadding(dp(3), dp(3), dp(3), dp(3));
        navBar.setBackground(FreedomGlassKit.segmentContainerBg(activity));

        tabPlayBtn = makeTabButton("Play", 0);
        tabShopBtn = makeTabButton("Shop", 1);
        tabVoiceBtn = makeTabButton("Voice", 2);
        tabSkinsBtn = makeTabButton("Map", 3);
        tabGfxBtn = makeTabButton("Gfx", 4);
        tabCtrlBtn = makeTabButton("Controls", 5);
        tabAdminBtn = makeTabButton("Admin", 6);
        tabAdminBtn.setVisibility(serverSession.isAdmin() ? View.VISIBLE : View.GONE);
        navBar.addView(tabPlayBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 0.9f));
        navBar.addView(tabShopBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 0.95f));
        navBar.addView(tabVoiceBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 0.95f));
        navBar.addView(tabSkinsBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 0.85f));
        navBar.addView(tabGfxBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 0.8f));
        navBar.addView(tabCtrlBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.15f));
        navBar.addView(tabAdminBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 0.9f));
        navWrap.addView(navBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        panelCard.addView(navWrap, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        View topDiv = new View(activity);
        topDiv.setBackgroundColor(FreedomGlassKit.RIM_SUBTLE);
        panelCard.addView(topDiv, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(1)));

        // Full-width scrollable content area
        ScrollView scroller = new ScrollView(activity);
        scroller.setFillViewport(true);
        contentContainer = new LinearLayout(activity);
        contentContainer.setOrientation(LinearLayout.VERTICAL);
        contentContainer.setPadding(dp(14), dp(10), dp(14), dp(14));
        scroller.addView(contentContainer);
        panelCard.addView(scroller, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));

        int screenW = activity.getResources().getDisplayMetrics().widthPixels;
        int screenH = activity.getResources().getDisplayMetrics().heightPixels;
        int cardW = Math.min(dp(660), Math.max(dp(340), (int) (screenW * 0.88f)));
        int cardH = Math.min(dp(360), Math.max(dp(260), (int) (screenH * 0.86f)));
        FrameLayout.LayoutParams cardLp = new FrameLayout.LayoutParams(cardW, cardH);
        cardLp.gravity = Gravity.CENTER;
        panelScrim.addView(panelCard, cardLp);
        styleTabs();
    }

    private void updateFooterMicBtn() {
        if (footerMicBtn == null) return;
        int state = !hasMicPermission() ? 0 : (micMuted ? 1 : 2);
        if (state == lastFooterMicState && footerMicBg != null) return;
        lastFooterMicState = state;
        if (footerMicBg == null) {
            footerMicBg = new GradientDrawable();
            footerMicBg.setCornerRadius(dp(8));
            footerMicBtn.setBackground(footerMicBg);
        }
        if (state == 0) {
            footerMicBtn.setBackground(StarkHudKit.pillBg(activity, StarkHudKit.COL_ORANGE, StarkHudKit.COL_GOLD, 4f));
            footerMicBtn.setText("Allow Mic");
            footerMicBtn.setTextColor(0xFFFFFFFF);
        } else if (state == 1) {
            footerMicBtn.setBackground(StarkHudKit.pillBg(activity, StarkHudKit.COL_GOLD, StarkHudKit.COL_GOLD_BRIGHT, 4f));
            footerMicBtn.setText("Mic: MUTED");
            footerMicBtn.setTextColor(0xFF05080F);
        } else {
            footerMicBtn.setBackground(StarkHudKit.pillBg(activity, StarkHudKit.COL_EMERALD, StarkHudKit.COL_CYAN, 4f));
            footerMicBtn.setText("Mic: LIVE");
            footerMicBtn.setTextColor(0xFF05080F);
        }
    }

    private TextView makeTabButton(String label, final int idx) {
        TextView tv = new TextView(activity);
        tv.setText(label);
        tv.setGravity(Gravity.CENTER);
        tv.setSingleLine(true);
        tv.setTextSize(10.6f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setPadding(dp(6), dp(7), dp(6), dp(7));
        tv.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (idx == 1 && !serverSession.isFeatureUnlocked("shop")) {
                    FreedomLockDialog.show(activity, "Smart Shop, Trade & Pay",
                            serverSession.getMode() == FreedomServerSession.Mode.BRIDGE_PLUGIN);
                    return;
                }
                activeTab = idx;
                lastTabRenderSig = "";
                styleTabs();
                if (idx == 2 && !hasMicPermission() && !micPermRequested) {
                    micPermRequested = true;
                    ensureMicPermission();
                } else if (serverSession.getMode() == FreedomServerSession.Mode.FREEDOM_SMP && (idx == 0 || idx == 1 || idx == 2)) {
                    FreedomHubTabs.refreshEconomyDataAsync(
                            activity, currentUsername, hubState, hubExec, ui, hubHost, false);
                } else if (serverSession.getMode() == FreedomServerSession.Mode.BRIDGE_PLUGIN && idx == 1) {
                    FreedomBridgeClient.sendHello();
                }
                refreshActiveTab(lastState);
                pollVoiceAsync();
            }
        });
        return tv;
    }

    private void updateMapToggleStyle() {
        if (mapToggleBtn == null) return;
        boolean on = mapOverlay != null && mapOverlay.isVisible();
        mapToggleBtn.setText(on ? "Map: ON" : "Map");
        StarkHudKit.setIconLabel(mapToggleBtn, StarkHudKit.Icon.MAP,
                on ? StarkHudKit.COL_DARK_TEXT : StarkHudKit.COL_CYAN, 12, 5);
        mapToggleBtn.setBackground(StarkHudKit.pillBg(
                activity, on ? StarkHudKit.COL_CYAN : 0xFF0F1724, on ? StarkHudKit.COL_GOLD : StarkHudKit.COL_BORDER, 5f));
        mapToggleBtn.setTextColor(on ? StarkHudKit.COL_DARK_TEXT : StarkHudKit.COL_TEXT);
    }

    private void styleTabs() {
        if (tabShopBtn != null) {
            boolean shopLocked = !serverSession.isFeatureUnlocked("shop");
            int inc = hubState.incomingTrades.size();
            tabShopBtn.setText(shopLocked ? "Shop 🔒" : (inc > 0 ? ("Shop (" + inc + ")") : "Shop"));
        }
        if (tabAdminBtn != null) {
            tabAdminBtn.setVisibility(serverSession.isAdmin() ? View.VISIBLE : View.GONE);
        }
        TextView[] arr = {tabPlayBtn, tabShopBtn, tabVoiceBtn, tabSkinsBtn, tabGfxBtn, tabCtrlBtn, tabAdminBtn};
        for (int i = 0; i < arr.length; i++) {
            if (arr[i] == null) continue;
            boolean sel = (i == activeTab);
            arr[i].setBackground(sel
                    ? FreedomGlassKit.roundRect(activity, FreedomGlassKit.GOLD, 0, 0f, 8f)
                    : null);
            arr[i].setTextColor(sel ? FreedomGlassKit.DARK_INK : FreedomGlassKit.TEXT_SEC);
        }
        updateMapToggleStyle();
    }

    public void openTabDirectly(int idx) {
        closeMiniDock();
        activeTab = Math.max(0, Math.min(6, idx));
        lastTabRenderSig = "";
        styleTabs();
        if (!panelOpen) openPanelAnimated();
        else refreshActiveTab(lastState);
    }

    private void toggleMiniDock() {
        if (panelOpen) {
            closePanelAnimated();
            return;
        }
        if (miniDockOpen) {
            closeMiniDock();
        } else {
            openMiniDock();
        }
    }

    private void openMiniDock() {
        if (destroyed || paused || wm == null || activity.isFinishing() || activity.isDestroyed()) return;
        View decor = activity.getWindow() != null ? activity.getWindow().getDecorView() : null;
        IBinder token = decor != null ? decor.getWindowToken() : null;
        if (token == null) return;
        if (miniDockView == null) {
            LinearLayout dock = new LinearLayout(activity);
            dock.setOrientation(LinearLayout.VERTICAL);
            dock.setPadding(dp(4), dp(5), dp(4), dp(5));
            dock.setBackground(FreedomGlassKit.roundRect(activity, 0xE20A0E17, FreedomGlassKit.RIM_SHEET, 1f, 14f));
            dock.setElevation(dp(10));

            // 1. Mic Live / Mute
            dock.addView(makeDockIconBtn(
                    micMuted ? StarkHudKit.Icon.MIC_OFF : StarkHudKit.Icon.MIC,
                    micMuted ? StarkHudKit.COL_CRIMSON : StarkHudKit.COL_EMERALD,
                    new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            if (!hasMicPermission()) {
                                requestMicOrOpenSettings();
                            } else {
                                micMuted = !micMuted;
                                userMutedThisSession = micMuted;
                                if (!micMuted && !audioRunning) ensureVoiceAndStartAudio();
                                updateOrbStatus(lastState);
                                FreedomGlassKit.showToast(activity, micMuted ? "Mic Muted" : "Mic Live", micMuted ? FreedomGlassKit.CORAL : FreedomGlassKit.EMERALD);
                            }
                            closeMiniDock();
                        }
                    }), fullLp(1));
            // 2. Corner Map Toggle
            dock.addView(makeDockIconBtn(StarkHudKit.Icon.MAP, StarkHudKit.COL_CYAN, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    if (mapOverlay != null) mapOverlay.toggle();
                    updateMapToggleStyle();
                    closeMiniDock();
                }
            }), fullLp(3));
            // 3. Quick TPA (Play & TPA tab)
            dock.addView(makeDockIconBtn(StarkHudKit.Icon.TPA, StarkHudKit.COL_GOLD_BRIGHT, new View.OnClickListener() {
                @Override public void onClick(View v) { openTabDirectly(0); }
            }), fullLp(3));
            // 4. Controller Preset Quick-Switch (opens unified Controller tab directly)
            dock.addView(makeDockIconBtn(StarkHudKit.Icon.CONTROLS, StarkHudKit.COL_GOLD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    closeMiniDock();
                    openTabDirectly(5);
                }
            }), fullLp(3));
            // 5. Open Full 5-Tab Command Hub
            dock.addView(makeDockIconBtn(StarkHudKit.Icon.MENU, StarkHudKit.COL_TEXT, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    closeMiniDock();
                    openPanelAnimated();
                }
            }), fullLp(3));
            miniDockView = dock;
        }
        if (miniDockParams == null) {
            miniDockParams = new WindowManager.LayoutParams(
                    dp(42),
                    WindowManager.LayoutParams.WRAP_CONTENT,
                    WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                    PixelFormat.TRANSLUCENT);
            miniDockParams.gravity = Gravity.TOP | Gravity.START;
        }
        DisplayMetrics dm = activity.getResources().getDisplayMetrics();
        int ox = orbParams != null ? orbParams.x : (dm.widthPixels - dp(50));
        int oy = orbParams != null ? orbParams.y : dp(62);
        miniDockParams.x = Math.max(dp(4), Math.min(dm.widthPixels - dp(46), ox));
        miniDockParams.y = Math.max(dp(108), Math.min(dm.heightPixels - dp(210), oy + dp(46)));
        miniDockParams.token = token;
        if (!miniDockAttached) {
            try {
                wm.addView(miniDockView, miniDockParams);
                miniDockAttached = true;
                miniDockOpen = true;
            } catch (Throwable ignored) {}
        } else {
            miniDockView.setVisibility(View.VISIBLE);
            try { wm.updateViewLayout(miniDockView, miniDockParams); } catch (Throwable ignored) {}
            miniDockOpen = true;
        }
    }

    private void closeMiniDock() {
        miniDockOpen = false;
        if (miniDockView != null && miniDockAttached) {
            miniDockView.setVisibility(View.GONE);
        }
    }

    private ImageView makeDockIconBtn(StarkHudKit.Icon icon, int color, View.OnClickListener click) {
        ImageView iv = new ImageView(activity);
        StarkHudKit.StarkIconDrawable d = new StarkHudKit.StarkIconDrawable(icon, color);
        iv.setImageDrawable(d);
        iv.setPadding(dp(7), dp(7), dp(7), dp(7));
        iv.setBackground(FreedomGlassKit.roundRect(activity, 0xB8141B2B, FreedomGlassKit.RIM_SUBTLE, 0.6f, 10f));
        iv.setMinimumHeight(dp(32));
        iv.setOnClickListener(click);
        return iv;
    }

    private void togglePanel() {
        if (panelOpen) {
            closePanelAnimated();
        } else {
            openPanelAnimated();
        }
    }

    private void setPanelFocusable(boolean focusable) {
        if (panelParams == null || !panelAttached || panelScrim == null || wm == null) return;
        if (panelFocusable == focusable) return;
        panelFocusable = focusable;
        if (focusable) {
            panelParams.flags &= ~WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
            panelParams.softInputMode = WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE;
        } else {
            panelParams.flags |= WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
        }
        try { wm.updateViewLayout(panelScrim, panelParams); } catch (Throwable ignored) {}
    }

    private void openPanelAnimated() {
        if (panelOpen || destroyed || paused || activity.isFinishing() || activity.isDestroyed()) return;
        View decor = activity.getWindow() != null ? activity.getWindow().getDecorView() : null;
        IBinder token = decor != null ? decor.getWindowToken() : null;
        if (token == null || wm == null) return;
        if (panelScrim == null) buildPanelOverlay();
        try {
            if (panelParams == null) {
                panelParams = new WindowManager.LayoutParams(
                        WindowManager.LayoutParams.MATCH_PARENT,
                        WindowManager.LayoutParams.MATCH_PARENT,
                        WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                        WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                                | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
                        PixelFormat.TRANSLUCENT);
                panelParams.gravity = Gravity.CENTER;
            }
            panelParams.flags = WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                    | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN;
            panelFocusable = false;
            panelParams.token = token;
            final int seq = ++panelAnimSeq;
            panelScrim.animate().cancel();
            panelCard.animate().cancel();
            panelScrim.setAlpha(0f);
            panelScrim.setClickable(true);
            panelCard.setScaleX(0.92f);
            panelCard.setScaleY(0.92f);
            panelCard.setAlpha(0f);
            if (!panelAttached) {
                wm.addView(panelScrim, panelParams);
                panelAttached = true;
            } else {
                panelScrim.setVisibility(View.VISIBLE);
            }
            panelOpen = true;
            lastTabRenderSig = "";
            if (mapOverlay != null) mapOverlay.setOverlaySuppressed(true);
            wakeOrb();
            updateOrbStatus(lastState);
            updateFooterMicBtn();
            updateMapToggleStyle();
            // Start the reveal before content rebuild so the panel stays visible even if a
            // tab renderer throws.
            panelScrim.animate().alpha(1f).setDuration(190)
                    .setInterpolator(new DecelerateInterpolator()).start();
            panelCard.animate().alpha(1f).scaleX(1f).scaleY(1f)
                    .setDuration(230).setInterpolator(new OvershootInterpolator(1.08f)).start();
            refreshActiveTab(lastState);

            if (activeTab == 2 && !hasMicPermission() && !micPermRequested) {
                micPermRequested = true;
                ensureMicPermission();
            }
            if (inMultiplayerSession && (lastState == null || !lastState.connected)) {
                retryVoiceTokenIfIdle();
            }
            if (activeTab == 0 || activeTab == 1 || activeTab == 2) {
                FreedomHubTabs.refreshEconomyDataAsync(
                        activity, currentUsername, hubState, hubExec, ui, hubHost, false);
            }
            pollVoiceAsync();

            ui.removeCallbacks(pollScheduleTask);
            ui.postDelayed(pollScheduleTask, POLL_OPEN_MS);
        } catch (Throwable ignored) {}
    }

    private void closePanelAnimated() {
        if (!panelOpen) return;
        panelOpen = false;
        panelFocusable = false;
        if (mapOverlay != null) mapOverlay.setOverlaySuppressed(false);
        scheduleOrbDim();
        if (!panelAttached || panelScrim == null || panelCard == null) {
            closePanelImmediate();
            return;
        }
        final int seq = ++panelAnimSeq;
        panelScrim.setClickable(false);
        panelScrim.animate().cancel();
        panelCard.animate().cancel();
        panelScrim.animate().alpha(0f).setDuration(150)
                .setInterpolator(new DecelerateInterpolator()).start();
        panelCard.animate().alpha(0f).scaleX(0.94f).scaleY(0.94f).setDuration(150)
                .setInterpolator(new DecelerateInterpolator())
                .withEndAction(new Runnable() {
                    @Override public void run() {
                        if (seq != panelAnimSeq) return;
                        closePanelImmediate();
                    }
                }).start();
    }

    private void closePanelImmediate() {
        panelAnimSeq++;
        panelOpen = false;
        panelFocusable = false;
        lastContentTab = -1;
        if (panelScrim != null) {
            panelScrim.animate().cancel();
            panelScrim.setAlpha(1f);
            panelScrim.setClickable(true);
        }
        if (panelCard != null) {
            panelCard.animate().cancel();
            panelCard.setAlpha(1f);
            panelCard.setScaleX(1f);
            panelCard.setScaleY(1f);
        }
        if (mapOverlay != null) mapOverlay.setOverlaySuppressed(false);
        // Phase 4: keep the one attached overlay and hide it (no WindowManager
        // remove/add transaction on every panel toggle).
        if (dev.horizon.android.HorizonActivity.phase4Flag("FREEDOM_UI_ZERO_BLOCK", true)
                && panelAttached && panelScrim != null) {
            panelScrim.setVisibility(View.GONE);
            return;
        }
        if (panelAttached && panelScrim != null && wm != null) {
            try {
                wm.removeViewImmediate(panelScrim);
            } catch (Throwable ignored) {}
        }
        panelAttached = false;
    }

    /** Evicts map/skin/economy caches cleanly when Android reports memory pressure. */
    public void onTrimMemory(int level) {
        boolean aggressive = level >= android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW
                || level >= android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL
                || level >= android.content.ComponentCallbacks2.TRIM_MEMORY_COMPLETE;
        if (mapOverlay != null) {
            try { mapOverlay.trimMemory(aggressive); } catch (Throwable ignored) {}
        }
        if (aggressive) {
            try { FreedomEconomyClient.clearCache(); } catch (Throwable ignored) {}
            try { FreedomHubTabs.clearIconCache(); } catch (Throwable ignored) {}
        }
    }

    private void updateOrbAlertDot() {
        if (alertDotView == null) return;
        boolean hasAlert = lastIncomingTradeCount > 0 || lastIncomingTpaCount > 0;
        alertDotView.setVisibility(hasAlert ? View.VISIBLE : View.GONE);
    }

    private void updateOrbStatus(NativeVoiceEngine.EngineState st) {
        if (orbBgDrawable == null || st == null) return;
        boolean nearbySpeaking = false;
        for (NativeVoiceEngine.SpeakerInfo sp : st.speakers) {
            if (sp.speaking) { nearbySpeaking = true; break; }
        }
        // Live status ring: green = voice connected, amber = muted, gray = singleplayer/offline
        int ringColor = 0xFF7D8DA3;
        if (micMuted) {
            ringColor = COL_GOLD;
        } else if (selfSpeaking || st.connected) {
            ringColor = nearbySpeaking ? COL_CYAN : COL_EMERALD;
        } else if (inMultiplayerSession) {
            ringColor = COL_GOLD;
        }
        if (sleekOrbDrawable != null) {
            int dot = micMuted ? FreedomGlassKit.CORAL : (st.connected ? FreedomGlassKit.EMERALD : 0);
            sleekOrbDrawable.setState(ringColor, dot);
        }
        if (topCoinsView != null) {
            topCoinsView.setText(hubState.economyBalance + "c");
        }
        if (topPingView != null) {
            topPingView.setText(st.connected ? (st.rttMs + "ms") : "--ms");
            topPingView.setTextColor(st.connected ? StarkHudKit.COL_EMERALD : StarkHudKit.COL_MUTED);
        }
        if (orbBgDrawable != null) {
            orbBgDrawable.setStroke(0, 0);
        }
        if (muteDotView != null) {
            muteDotView.setVisibility(micMuted ? View.VISIBLE : View.GONE);
        }
        if (footerStatusView != null) {
            if (st.connected) {
                footerStatusView.setText("Freedom SMP  •  " + st.rttMs + " ms");
                footerStatusView.setTextColor(COL_EMERALD);
            } else if (inMultiplayerSession) {
                footerStatusView.setText("Freedom SMP  •  " + voiceDiagStatus);
                footerStatusView.setTextColor(COL_GOLD_BRIGHT);
            } else {
                footerStatusView.setText("Freedom SMP  •  Singleplayer");
                footerStatusView.setTextColor(COL_MUTED);
            }
        }
        updateFooterMicBtn();
    }

    private String computeTabRenderSig(int tab, NativeVoiceEngine.EngineState st) {
        if (st == null) return tab + ":null";
        if (tab == 0) {
            return "0:" + st.connected + ":" + hubState.economyBalance + ":" + hubState.onlinePlayers.size() + ":" + hubState.incomingTpa.size();
        } else if (tab == 1) {
            return "1:" + hubState.shopSubTab + ":" + hubState.economyBalance + ":" + hubState.shopCategory + ":" + hubState.shopMode + ":" + hubState.shopQtyMult + ":" + hubState.incomingTrades.size();
        } else if (tab == 2) {
            StringBuilder sb = new StringBuilder();
            sb.append("2:").append(hubState.voiceSubTab).append(':').append(st.connected).append(':').append(inMultiplayerSession)
              .append(':').append(hasMicPermission()).append(':').append(micMuted)
              .append(':').append(deafened).append(':').append(currentRange)
              .append(':').append(st.teamMode).append(':').append(st.teamName)
              .append(':').append(st.onlinePlayers.size()).append(':').append(st.invites.size());
            for (NativeVoiceEngine.OnlinePlayer op : st.onlinePlayers) {
                String k = op.name != null ? op.name.trim().toLowerCase(java.util.Locale.ROOT) : "";
                Boolean ovM = localMutedOverrides.get(k);
                Integer ovV = localVolOverrides.get(k);
                boolean effM = ovM != null ? ovM : op.localMuted;
                int effV = ovV != null ? ovV : op.volumePct;
                sb.append('|').append(k).append(':').append(effM).append(':').append(effV);
            }
            return sb.toString();
        } else if (tab == 3) {
            return "3:" + FreedomSkinsTab.getSelectedSkinId(activity) + ":" + FreedomSkinsTab.getSelectedModel(activity) + ":" + nameplateHudEnabled + ":" + (mapOverlay != null && mapOverlay.isVisible());
        } else if (tab == 5) {
            return "5:" + FreedomControlsManager.getActivePresetId(activity) + ":" + FreedomControlsManager.getUiStateSignature(activity);
        }
        return "4:" + activePreset + ":" + autoFpsTunerEnabled + ":" + perfBoostEnabled + ":" + perfBoostFlags + ":" + visualPolishFlags + ":" + fpsEnabled;
    }

    private void updateOpenPanelInPlace(NativeVoiceEngine.EngineState st) {
        if (contentContainer == null) return;
        NativeVoiceEngine.EngineState safeSt = st != null ? st : new NativeVoiceEngine.EngineState();
        updateOrbStatus(safeSt);
        if (activeTab == 2 && "voice".equals(hubState.voiceSubTab)) {
            updateMicMeterUi(micRmsPercent);
            if (voiceStatusLabel != null) {
                String micBadge = hasMicPermission() ? (micMuted ? " • Mic Muted" : " • Mic: LIVE") : " • Mic Blocked";
                if (safeSt.connected) {
                    voiceStatusLabel.setText("🟢 Connected (" + safeSt.rttMs + "ms)" + micBadge);
                    voiceStatusLabel.setTextColor(COL_EMERALD);
                } else if (!inMultiplayerSession) {
                    voiceStatusLabel.setText("Singleplayer — Join Freedom SMP for 3D Voice");
                    voiceStatusLabel.setTextColor(COL_MUTED);
                } else {
                    voiceStatusLabel.setText("🟡 " + voiceDiagStatus);
                    voiceStatusLabel.setTextColor(COL_GOLD_BRIGHT);
                }
            }
        }
        // Never rebuild Play, Shop/Trade, Skins or Boost tabs on background voice poll ticks
        if (activeTab == 0 || activeTab == 1 || activeTab == 3 || activeTab == 4) return;
        String sig = computeTabRenderSig(activeTab, safeSt);
        if (!sig.equals(lastTabRenderSig)) {
            refreshActiveTab(safeSt);
        }
    }

    private void refreshActiveTab(NativeVoiceEngine.EngineState st) {
        if (contentContainer == null) return;
        NativeVoiceEngine.EngineState safeSt = st != null ? st : new NativeVoiceEngine.EngineState();
        lastTabRenderSig = computeTabRenderSig(activeTab, safeSt);
        if (activeTab == 0) {
            String status = safeSt.connected ? ("Voice " + safeSt.rttMs + "ms") : (inMultiplayerSession ? "Online" : "Singleplayer");
            FreedomHubTabs.renderPlayAndTpaTab(activity, contentContainer, currentUsername, hubState, hubExec, ui, hubHost,
                    new FreedomHubTabs.QuickCmdSender() {
                        @Override public void send(String cmd) {
                            String trimmed = cmd != null ? cmd.trim() : "";
                            if (trimmed.startsWith("/")) trimmed = trimmed.substring(1);
                            String first = trimmed.split("\\s+")[0].toLowerCase(java.util.Locale.ROOT);
                            String arg = trimmed.contains(" ") ? trimmed.substring(trimmed.indexOf(' ') + 1).trim() : "";
                            if (serverSession.getMode() != FreedomServerSession.Mode.FREEDOM_SMP) {
                                boolean known = false;
                                for (String c : FreedomServerSession.ALL_COMMANDS) {
                                    if (c.equals(first)) { known = true; break; }
                                }
                                if (known && !serverSession.isCommandUnlocked(first)) {
                                    FreedomLockDialog.show(activity, "Quick Command /" + first,
                                            serverSession.getMode() == FreedomServerSession.Mode.BRIDGE_PLUGIN);
                                    return;
                                }
                                if (known && serverSession.getMode() == FreedomServerSession.Mode.BRIDGE_PLUGIN) {
                                    FreedomBridgeClient.sendQuickCmd(first, arg);
                                    return;
                                }
                            }
                            try { callbacks.onSendQuickCommand(cmd); } catch (Throwable ignored) {}
                        }
                    }, status);
            // Clean 1-tap quick tools row right inside Home (replaces cluttery sidebar/mini-dock!)
            LinearLayout toolRow = makeRow();
            toolRow.addView(FreedomGlassKit.makeActionTile(
                    activity,
                    micMuted ? StarkHudKit.Icon.MIC_OFF : StarkHudKit.Icon.MIC,
                    micMuted ? "Mic Off" : "Mic On",
                    micMuted ? FreedomGlassKit.CORAL : FreedomGlassKit.EMERALD,
                    !micMuted,
                    new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            if (!hasMicPermission()) { requestMicOrOpenSettings(); return; }
                            micMuted = !micMuted;
                            userMutedThisSession = micMuted;
                            if (!micMuted && !audioRunning) ensureVoiceAndStartAudio();
                            updateOrbStatus(lastState);
                            FreedomGlassKit.showToast(activity, micMuted ? "Mic Muted" : "Mic Live",
                                    micMuted ? FreedomGlassKit.CORAL : FreedomGlassKit.EMERALD);
                            lastTabRenderSig = "";
                            refreshActiveTab(lastState);
                        }
                    }), weightLp(1f));
            boolean mmOn = mapOverlay != null && mapOverlay.isVisible();
            toolRow.addView(FreedomGlassKit.makeActionTile(
                    activity, StarkHudKit.Icon.MAP, mmOn ? "Minimap On" : "Minimap",
                    mmOn ? FreedomGlassKit.ICE : FreedomGlassKit.TEXT_SEC, mmOn,
                    new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            if (mapOverlay != null) mapOverlay.toggle();
                            lastTabRenderSig = "";
                            refreshActiveTab(lastState);
                        }
                    }), weightLp(1f));
            toolRow.addView(FreedomGlassKit.makeActionTile(
                    activity, StarkHudKit.Icon.MAP, "Full Map",
                    FreedomGlassKit.GOLD_BRIGHT, false,
                    new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            closePanelImmediate();
                            if (mapOverlay != null) mapOverlay.openFullscreen();
                        }
                    }), weightLp(1f));
            toolRow.addView(FreedomGlassKit.makeActionTile(
                    activity, StarkHudKit.Icon.EYE_OFF, "Hide HUD",
                    FreedomGlassKit.TEXT_SEC, false,
                    new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            setMasterHudHidden(true);
                        }
                    }), weightLp(1f));
            contentContainer.addView(toolRow, fullLp(6));
        } else if (activeTab == 1) {
            renderShopAndTradeHub();
        } else if (activeTab == 2) {
            renderVoiceAndTeamHub(safeSt);
        } else if (activeTab == 3) {
            renderMapAndSkinsHub();
        } else if (activeTab == 4) {
            renderGraphicsTab();
        } else if (activeTab == 6) {
            FreedomAdminTab.render(activity, contentContainer, serverSession, new Runnable() {
                @Override public void run() {
                    lastTabRenderSig = "";
                    refreshActiveTab(lastState);
                }
            });
        } else {
            contentContainer.removeAllViews();
            FreedomControlsManager.renderUnifiedControllerTab(
                    activity,
                    contentContainer,
                    callbacks.getControlsCallbacks(),
                    new Runnable() {
                        @Override public void run() {
                            lastTabRenderSig = "";
                            refreshActiveTab(lastState);
                        }
                    },
                    new Runnable() {
                        @Override public void run() {
                            closePanelImmediate();
                        }
                    });
        }
        boolean switched = activeTab != lastContentTab;
        lastContentTab = activeTab;
        if (switched && contentContainer != null) {
            contentContainer.setAlpha(0f);
            contentContainer.setTranslationY(dp(10));
            contentContainer.animate().alpha(1f).translationY(0f)
                    .setDuration(230)
                    .setInterpolator(new DecelerateInterpolator())
                    .start();
        }
    }

    private void renderShopAndTradeHub() {
        contentContainer.removeAllViews();
        final LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);
        boolean isTrade = "trade".equals(hubState.shopSubTab);
        int inc = hubState.incomingTrades.size();
        LinearLayout seg = FreedomGlassKit.makeSegmentedBar(
                activity,
                new String[]{"Smart Shop", inc > 0 ? ("Trade (" + inc + ")") : "Trade"},
                isTrade ? 1 : 0,
                new FreedomGlassKit.SegmentCallback() {
                    @Override public void onSelect(int index) {
                        if (index == 1 && !serverSession.isFeatureUnlocked("fair_trade")) {
                            FreedomLockDialog.show(activity, "Fair Trade",
                                    serverSession.getMode() == FreedomServerSession.Mode.BRIDGE_PLUGIN);
                            return;
                        }
                        hubState.shopSubTab = (index == 1) ? "trade" : "shop";
                        lastTabRenderSig = "";
                        renderShopAndTradeHub();
                    }
                });
        contentContainer.addView(seg, fullLp(0));
        contentContainer.addView(body, fullLp(6));
        if (isTrade) {
            FreedomHubTabs.renderTradeTab(activity, body, currentUsername, hubState, hubExec, ui, hubHost);
        } else {
            FreedomHubTabs.renderShopTab(activity, body, currentUsername, hubState, hubExec, ui, hubHost, serverSession);
        }
        FreedomGlassKit.animateIn(body);
    }

    private void renderVoiceAndTeamHub(final NativeVoiceEngine.EngineState st) {
        contentContainer.removeAllViews();
        boolean isTeam = "team".equals(hubState.voiceSubTab);
        LinearLayout seg = FreedomGlassKit.makeSegmentedBar(
                activity,
                new String[]{"3D Voice", "Team & Ping"},
                isTeam ? 1 : 0,
                new FreedomGlassKit.SegmentCallback() {
                    @Override public void onSelect(int index) {
                        hubState.voiceSubTab = (index == 1) ? "team" : "voice";
                        lastTabRenderSig = "";
                        renderVoiceAndTeamHub(st);
                    }
                });
        if (isTeam) {
            renderTeamTab(st);
            FreedomHubTabs.renderOnlinePlayersSection(activity, contentContainer, currentUsername, hubState, hubHost);
        } else {
            renderVoiceTab(st);
        }
        contentContainer.addView(seg, 0, fullLp(0));
        FreedomGlassKit.animateIn(contentContainer);
    }

    private void renderMapAndSkinsHub() {
        contentContainer.removeAllViews();
        LinearLayout quick = makeRow();
        boolean mapOn = mapOverlay != null && mapOverlay.isVisible();
        quick.addView(FreedomGlassKit.makeButton(activity, mapOn ? "Minimap: On" : "Minimap: Off",
                mapOn ? FreedomGlassKit.ICE : 0xFF162235, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (mapOverlay != null) mapOverlay.toggle();
                updateMapToggleStyle();
                lastTabRenderSig = "";
                renderMapAndSkinsHub();
            }
        }), weightLp(1f));
        quick.addView(FreedomGlassKit.makeButton(activity, "Open Full Map",
                FreedomGlassKit.GOLD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                closePanelImmediate();
                if (mapOverlay != null) mapOverlay.openFullscreen();
            }
        }), weightLp(1f));
        quick.addView(FreedomGlassKit.makeButton(activity, nameplateHudEnabled ? "Badges: On" : "Badges: Off",
                nameplateHudEnabled ? FreedomGlassKit.EMERALD : 0xFF162235, new View.OnClickListener() {
            @Override public void onClick(View v) {
                nameplateHudEnabled = !nameplateHudEnabled;
                activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).edit()
                        .putBoolean(KEY_NAMEPLATE_HUD, nameplateHudEnabled).apply();
                try { callbacks.onSetNameplateHud(nameplateHudEnabled); } catch (Throwable ignored) {}
                lastTabRenderSig = "";
                renderMapAndSkinsHub();
            }
        }), weightLp(1f));
        LinearLayout skinsWrap = new LinearLayout(activity);
        skinsWrap.setOrientation(LinearLayout.VERTICAL);
        contentContainer.addView(quick);
        contentContainer.addView(skinsWrap, fullLp(6));
        FreedomSkinsTab.renderSkinsTab(activity, skinsWrap, currentUsername, hubExec, ui, new Runnable() {
            @Override public void run() {
                if (!destroyed && panelOpen && activeTab == 3) {
                    lastTabRenderSig = "";
                    renderMapAndSkinsHub();
                }
            }
        });
    }

    // ==================== TAB 1: VOICE (ULTRA-SIMPLE 1-TAP) ====================
    private void updateMicMeterUi(int pct) {
        if (micMeterLabel == null) return;
        int clamped = Math.min(100, Math.max(0, pct));
        if (micSegmentedMeter != null) {
            micSegmentedMeter.setLevel(micMuted ? 0 : clamped);
        } else if (micMeterFill != null) {
            micMeterFill.setPivotX(0f);
            micMeterFill.setScaleX(Math.max(0.02f, clamped / 100.0f));
        }
        if (hasMicPermission() && (clamped != lastMeterPct || selfSpeaking != lastMeterSpeaking || micMuted != lastMeterMuted)) {
            lastMeterPct = clamped;
            lastMeterSpeaking = selfSpeaking;
            lastMeterMuted = micMuted;
            micMeterLabel.setText(micMuted
                    ? "Mic Input: Muted"
                    : ("Mic Input Level: " + clamped + "%" + (selfSpeaking ? "  •  SPEAKING" : "")));
            micMeterLabel.setTextColor(selfSpeaking ? COL_EMERALD : COL_MUTED);
        }
    }

    private void renderVoiceTab(final NativeVoiceEngine.EngineState st) {
        contentContainer.removeAllViews();

        // Prominent orange Mic permission button if RECORD_AUDIO not granted yet
        if (!hasMicPermission()) {
            Button micPermBtn = makePillBtn("🎙️ Allow Microphone Access", 0xFFFB923C, new View.OnClickListener() {
                @Override public void onClick(View v) { requestMicOrOpenSettings(); }
            });
            micPermBtn.setTextColor(0xFFFFFFFF);
            contentContainer.addView(micPermBtn, fullLp(6));
        }

        // Top status pill: Singleplayer vs Multiplayer live diagnostics + 1-tap Reconnect
        LinearLayout statusRow = makeCardRow();
        String micBadge = hasMicPermission() ? (micMuted ? " • Mic Muted" : " • Mic: LIVE") : " • Mic Blocked";
        String statusStr;
        int statusCol;
        if (extVoice.isConnected()) {
            statusStr = "🟢 Isolated Voice • " + extVoice.getActiveRoom() + " (" + extVoice.getRoster().size() + "p)" + micBadge;
            statusCol = COL_EMERALD;
        } else if (st.connected) {
            statusStr = "🟢 Connected (" + st.rttMs + "ms)" + micBadge;
            statusCol = COL_EMERALD;
        } else if (!inMultiplayerSession) {
            statusStr = "Singleplayer World — Join Freedom SMP to use 3D Voice & Shop";
            statusCol = COL_MUTED;
        } else {
            statusStr = "🟡 " + voiceDiagStatus;
            statusCol = COL_GOLD_BRIGHT;
        }
        TextView stView = makeInfoText(statusStr, statusCol);
        voiceStatusLabel = stView;
        statusRow.addView(stView, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        if (inMultiplayerSession || st.connected) {
            statusRow.addView(makeSmallBtn("↻ Reconnect", COL_CYAN, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    onServerJoined(currentUsername);
                    Toast.makeText(activity, "Reconnecting Voice & Shop...", Toast.LENGTH_SHORT).show();
                }
            }));
        }
        contentContainer.addView(statusRow);

        // Real Live Mic Input Level Bar (computed from AudioRecord RMS amplitude)
        LinearLayout meterCard = makeCardRow();
        meterCard.setOrientation(LinearLayout.VERTICAL);
        TextView mLbl = makeInfoText(
                hasMicPermission()
                        ? (micMuted ? "Mic Input: Muted" : ("Mic Input Level: " + micRmsPercent + "%" + (selfSpeaking ? "  •  SPEAKING" : "")))
                        : "Mic Input: Permission required",
                selfSpeaking ? COL_EMERALD : COL_MUTED);
        mLbl.setTextSize(10.5f);
        micMeterLabel = mLbl;
        meterCard.addView(mLbl);
        StarkHudKit.SegmentedMeterView meter = new StarkHudKit.SegmentedMeterView(activity);
        micSegmentedMeter = meter;
        micMeterFill = null;
        LinearLayout.LayoutParams trackLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(10));
        trackLp.topMargin = dp(4);
        meterCard.addView(meter, trackLp);
        contentContainer.addView(meterCard);
        updateMicMeterUi(micRmsPercent);

        // 1-Tap Voice Mode Switcher: 3D Proximity | Team Only | Mute
        LinearLayout modeBar = makeRow();
        final boolean teamModeActive = (st.teamName != null && !st.teamName.isEmpty() && st.teamMode == 1);
        final boolean proxActive = !micMuted && !teamModeActive;
        modeBar.addView(makePillBtn("🌍 3D Prox", proxActive ? COL_EMERALD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                micMuted = false;
                userMutedThisSession = false;
                prefs.setTeamMode(2);
                if (!audioRunning && hasMicPermission()) ensureVoiceAndStartAudio();
                runVoiceTask(new Runnable() {
                    @Override public void run() {
                        NativeVoiceEngine eng = voice;
                        if (eng != null) eng.setTeam(2, st.teamName != null ? st.teamName : "");
                    }
                });
                updateOrbStatus(lastState);
                refreshActiveTab(lastState);
            }
        }), weightLp(1f));
        modeBar.addView(makePillBtn("🔒 Team Only", (!micMuted && teamModeActive) ? COL_CYAN : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (st.teamName == null || st.teamName.isEmpty()) {
                    Toast.makeText(activity, "Join a Team first in the Team tab", Toast.LENGTH_SHORT).show();
                    return;
                }
                micMuted = false;
                userMutedThisSession = false;
                prefs.setTeamMode(1);
                if (!audioRunning && hasMicPermission()) ensureVoiceAndStartAudio();
                runVoiceTask(new Runnable() {
                    @Override public void run() {
                        NativeVoiceEngine eng = voice;
                        if (eng != null) eng.setTeam(1, st.teamName);
                    }
                });
                updateOrbStatus(lastState);
                refreshActiveTab(lastState);
            }
        }), weightLp(1f));
        modeBar.addView(makePillBtn("🔇 Mute", micMuted ? COL_ROSE : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                micMuted = true;
                userMutedThisSession = true;
                updateOrbStatus(lastState);
                refreshActiveTab(lastState);
            }
        }), weightLp(1f));
        contentContainer.addView(modeBar);

        // Two big side-by-side buttons: Mic ON/Muted | Speaker ON/Deafened
        LinearLayout ctrlRow = makeRow();
        ctrlRow.addView(makePillBtn(micMuted ? "🎙️ Mic: Muted" : (hasMicPermission() ? "🎙️ Mic: LIVE" : "🎙️ Mic: ON"),
                micMuted ? COL_ROSE : COL_EMERALD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (!hasMicPermission()) {
                    requestMicOrOpenSettings();
                    return;
                }
                micMuted = !micMuted;
                userMutedThisSession = micMuted;
                if (!micMuted && !audioRunning) ensureVoiceAndStartAudio();
                refreshActiveTab(lastState);
                updateOrbStatus(lastState);
            }
        }), weightLp(1f));
        ctrlRow.addView(makePillBtn(deafened ? "🔇 Deafened" : "🔊 Speaker: ON",
                deafened ? COL_ROSE : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                final boolean d = !deafened;
                deafened = d;
                runVoiceTask(new Runnable() {
                    @Override public void run() {
                        NativeVoiceEngine eng = voice;
                        if (eng != null) eng.setDeafen(d);
                    }
                });
                refreshActiveTab(lastState);
            }
        }), weightLp(1f));
        contentContainer.addView(ctrlRow);

        // Simple Range Pills: Near 24b | Normal 48b | Far 80b
        contentContainer.addView(makeSectionLabel("VOICE RANGE"));
        LinearLayout rangeRow = makeRow();
        int[] ranges = {24, 48, 80};
        String[] rLabels = {"Near 24b", "Normal 48b", "Far 80b"};
        for (int i = 0; i < ranges.length; i++) {
            final int rVal = ranges[i];
            rangeRow.addView(makePillBtn(rLabels[i], currentRange == rVal ? COL_GOLD : COL_CARD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    currentRange = rVal;
                    prefs.setRange(rVal);
                    runVoiceTask(new Runnable() {
                        @Override public void run() {
                            NativeVoiceEngine eng = voice;
                            if (eng != null) eng.setRange(rVal);
                        }
                    });
                    refreshActiveTab(lastState);
                }
            }), weightLp(1f));
        }
        contentContainer.addView(rangeRow);

        // PTT Toggle + Noise Gate + Mic Volume sliders
        LinearLayout pttAndSliders = makeCardRow();
        pttAndSliders.setOrientation(LinearLayout.VERTICAL);
        LinearLayout pttTop = new LinearLayout(activity);
        pttTop.setOrientation(LinearLayout.HORIZONTAL);
        pttTop.setGravity(Gravity.CENTER_VERTICAL);
        pttTop.addView(makePillBtn(pttMode ? "PTT: ON" : "PTT: OFF (Open Mic)",
                pttMode ? COL_GOLD : COL_CARD, new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        pttMode = !pttMode;
                        Toast.makeText(activity, pttMode ? "Push-To-Talk ON" : "Open Mic ON", Toast.LENGTH_SHORT).show();
                        refreshActiveTab(lastState);
                    }
                }), weightLp(1f));
        pttTop.addView(makePillBtn(noiseCancel ? "Noise Cancel: ON" : "Noise Cancel: OFF",
                noiseCancel ? COL_EMERALD : COL_CARD, new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        noiseCancel = !noiseCancel;
                        activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE)
                                .edit().putBoolean(KEY_NOISE_CANCEL, noiseCancel).apply();
                        applyNoiseCancelLive();
                        Toast.makeText(activity, noiseCancel ? "Noise Cancellation ON" : "Noise Cancellation OFF", Toast.LENGTH_SHORT).show();
                        refreshActiveTab(lastState);
                    }
                }), weightLp(1f));
        pttAndSliders.addView(pttTop);

        LinearLayout vSliders = makeRow();
        LinearLayout ngBox = new LinearLayout(activity);
        ngBox.setOrientation(LinearLayout.VERTICAL);
        final TextView ngLbl = makeInfoText(
                noiseGatePct > 35
                        ? ("Noise Gate: " + noiseGatePct + "%  ⚠ High gate may block your voice")
                        : ("Noise Gate: " + noiseGatePct + "%"),
                noiseGatePct > 35 ? COL_GOLD_BRIGHT : COL_CYAN);
        ngLbl.setTextSize(8.8f);
        SeekBar ngBar = new SeekBar(activity);
        ngBar.setMax(60);
        ngBar.setProgress(noiseGatePct);
        StarkHudKit.styleSeekBar(ngBar, StarkHudKit.COL_CYAN);
        ngBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar s, int p, boolean fromUser) {
                noiseGatePct = Math.max(0, Math.min(60, p));
                if (noiseGatePct > 35) {
                    ngLbl.setText("Noise Gate: " + noiseGatePct + "%  ⚠ High gate may block your voice");
                    ngLbl.setTextColor(COL_GOLD_BRIGHT);
                } else {
                    ngLbl.setText("Noise Gate: " + noiseGatePct + "%");
                    ngLbl.setTextColor(COL_CYAN);
                }
            }
            @Override public void onStartTrackingTouch(SeekBar s) {}
            @Override public void onStopTrackingTouch(SeekBar s) {
                activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE)
                        .edit().putInt(KEY_NOISE_GATE_PCT, noiseGatePct).apply();
            }
        });
        ngBox.addView(ngLbl);
        ngBox.addView(ngBar);
        vSliders.addView(ngBox, weightLp(1f));

        LinearLayout mvBox = new LinearLayout(activity);
        mvBox.setOrientation(LinearLayout.VERTICAL);
        final TextView mvLbl = makeInfoText("Mic Vol: " + micVolumePct + "%", COL_GOLD_BRIGHT);
        mvLbl.setTextSize(8.8f);
        SeekBar mvBar = new SeekBar(activity);
        mvBar.setMax(150);
        mvBar.setProgress(Math.max(0, Math.min(150, micVolumePct)));
        StarkHudKit.styleSeekBar(mvBar, StarkHudKit.COL_GOLD);
        mvBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar s, int p, boolean fromUser) {
                micVolumePct = Math.max(0, Math.min(150, p));
                mvLbl.setText("Mic Vol: " + micVolumePct + "%");
            }
            @Override public void onStartTrackingTouch(SeekBar s) {}
            @Override public void onStopTrackingTouch(SeekBar s) {
                activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE)
                        .edit().putInt(KEY_MIC_VOLUME_PCT, micVolumePct).apply();
            }
        });
        mvBox.addView(mvLbl);
        mvBox.addView(mvBar);
        vSliders.addView(mvBox, weightLp(1f));
        pttAndSliders.addView(vSliders);
        contentContainer.addView(pttAndSliders);

        // If disconnected, show clean 1-box 4-digit /voice code connect row
        if (!st.connected) {
            contentContainer.addView(makeSectionLabel("CONNECT VOICE (RUN /voice IN-GAME)"));
            LinearLayout manRow = makeRow();
            final EditText codeBox = new EditText(activity);
            codeBox.setHint("4-digit /voice code");
            codeBox.setHintTextColor(COL_MUTED);
            codeBox.setTextColor(COL_TEXT);
            codeBox.setTextSize(12);
            codeBox.setInputType(InputType.TYPE_CLASS_NUMBER);
            GradientDrawable eb = new GradientDrawable();
            eb.setColor(COL_CARD);
            eb.setCornerRadius(dp(8));
            eb.setStroke(dp(1), COL_BORDER);
            codeBox.setBackground(eb);
            codeBox.setPadding(dp(8), dp(6), dp(8), dp(6));
            codeBox.setOnTouchListener(new View.OnTouchListener() {
                @Override public boolean onTouch(View v, MotionEvent ev) {
                    if (ev.getActionMasked() == MotionEvent.ACTION_DOWN) setPanelFocusable(true);
                    return false;
                }
            });
            manRow.addView(codeBox, weightLp(1.3f));
            manRow.addView(makePillBtn("Connect Voice", COL_GOLD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    String c = codeBox.getText().toString().trim();
                    if (c.length() >= 4) {
                        onAutoVoiceAuth(currentUsername, c, resolveVoiceHost(null), resolveVoicePort(0));
                    } else {
                        Toast.makeText(activity, "Run /voice in chat & enter 4-digit code", Toast.LENGTH_SHORT).show();
                    }
                }
            }), weightLp(1f));
            contentContainer.addView(manRow);
        }

        // Clean Nearby Players Card (filter out local player's own username)
        String selfName = (currentUsername != null && !currentUsername.isEmpty())
                ? currentUsername
                : (prefs != null ? prefs.getUsername() : "");
        java.util.List<NativeVoiceEngine.OnlinePlayer> otherPlayers = new java.util.ArrayList<NativeVoiceEngine.OnlinePlayer>();
        for (NativeVoiceEngine.OnlinePlayer op : st.onlinePlayers) {
            if (op.name != null && !selfName.isEmpty() && op.name.equalsIgnoreCase(selfName)) {
                continue;
            }
            otherPlayers.add(op);
        }
        contentContainer.addView(makeSectionLabel("NEARBY PLAYERS (" + otherPlayers.size() + ")"));
        if (otherPlayers.isEmpty()) {
            String emptyMsg = st.connected
                    ? "🟢 Connected! Waiting for other players to join voice..."
                    : "Join Freedom SMP to see nearby players in 3D voice.";
            contentContainer.addView(makeInfoText(emptyMsg, st.connected ? COL_EMERALD : COL_MUTED));
        } else {
            for (final NativeVoiceEngine.OnlinePlayer op : otherPlayers) {
                boolean isSpeaking = (op.flags & NativeVoiceEngine.ROSTER_FLAG_SPEAKING) != 0;
                int distM = -1;
                for (NativeVoiceEngine.SpeakerInfo sp : st.speakers) {
                    if (sp.name.equalsIgnoreCase(op.name)) { distM = sp.distance; break; }
                }
                LinearLayout pCard = new LinearLayout(activity);
                pCard.setOrientation(LinearLayout.VERTICAL);
                pCard.setPadding(dp(8), dp(6), dp(8), dp(6));
                GradientDrawable bg = new GradientDrawable();
                bg.setColor(COL_CARD);
                bg.setCornerRadius(dp(10));
                bg.setStroke(dp(1), isSpeaking ? COL_EMERALD : COL_BORDER);
                pCard.setBackground(bg);

                LinearLayout top = makeRow();
                String label = (isSpeaking ? "🟢 " : "• ") + op.name
                        + (distM >= 0 ? (" (" + distM + "b)") : "")
                        + (!op.team.isEmpty() ? (" [" + op.team + "]") : "");
                TextView pName = makeInfoText(label, isSpeaking ? COL_EMERALD : COL_TEXT);
                top.addView(pName, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
                final String peerKey = op.name != null ? op.name.trim().toLowerCase(java.util.Locale.ROOT) : "";
                final Boolean ovMute = localMutedOverrides.get(peerKey);
                final Integer ovVol = localVolOverrides.get(peerKey);
                final boolean effMuted = ovMute != null ? ovMute : op.localMuted;
                final int effVolPct = ovVol != null ? ovVol : Math.max(0, Math.min(200, op.volumePct));
                final Button muteBtn = makeSmallBtn(effMuted ? "Muted" : "Mute", effMuted ? COL_ROSE : COL_BORDER, null);
                muteBtn.setOnClickListener(new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        Boolean curOv = localMutedOverrides.get(peerKey);
                        final boolean nextMute = !(curOv != null ? curOv : op.localMuted);
                        Integer curV = localVolOverrides.get(peerKey);
                        final int curVolPct = curV != null ? curV : Math.max(0, Math.min(200, op.volumePct));
                        final float vol = curVolPct / 100f;
                        localMutedOverrides.put(peerKey, nextMute);
                        lastTabRenderSig = "";
                        // Instant 0 ms optimistic visual feedback
                        muteBtn.setText(nextMute ? "Muted" : "Mute");
                        muteBtn.setBackground(StarkHudKit.pillBg(
                                activity, nextMute ? COL_ROSE : COL_BORDER,
                                nextMute ? COL_ROSE : StarkHudKit.COL_BORDER, 5f));
                        extVoice.setPlayerAudio(op.name, vol, nextMute);
                        runVoiceTask(new Runnable() {
                            @Override public void run() {
                                NativeVoiceEngine eng = voice;
                                if (eng != null) eng.setPlayerAudio(op.name, vol, nextMute);
                            }
                        });
                        pollVoiceAsync();
                    }
                });
                top.addView(muteBtn);
                pCard.addView(top);

                SeekBar volBar = new SeekBar(activity);
                StarkHudKit.styleSeekBar(volBar, StarkHudKit.COL_CYAN);
                volBar.setMax(200);
                volBar.setProgress(effVolPct);
                volBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
                    @Override public void onProgressChanged(SeekBar sb, final int prog, boolean fromUser) {
                        if (fromUser) {
                            Boolean curM = localMutedOverrides.get(peerKey);
                            final boolean effM = curM != null ? curM : op.localMuted;
                            localVolOverrides.put(peerKey, prog);
                            lastTabRenderSig = "";
                            extVoice.setPlayerAudio(op.name, prog / 100f, effM);
                            runVoiceTask(new Runnable() {
                                @Override public void run() {
                                    NativeVoiceEngine eng = voice;
                                    if (eng != null) eng.setPlayerAudio(op.name, prog / 100f, effM);
                                }
                            });
                        }
                    }
                    @Override public void onStartTrackingTouch(SeekBar sb) {}
                    @Override public void onStopTrackingTouch(SeekBar sb) {}
                });
                pCard.addView(volBar, fullLp(2));
                contentContainer.addView(pCard, fullLp(4));
            }
        }
    }

    // ==================== TAB 2: TEAM (SUPER EASY 1-TAP) ====================
    private void renderTeamTab(final NativeVoiceEngine.EngineState st) {
        contentContainer.removeAllViews();
        final boolean inTeam = st.teamName != null && !st.teamName.isEmpty();

        if (!inTeam) {
            contentContainer.addView(makeSectionLabel("CREATE OR JOIN A TEAM"));
            LinearLayout createRow = makeRow();
            final EditText teamBox = new EditText(activity);
            teamBox.setHint("Team Name");
            teamBox.setHintTextColor(COL_MUTED);
            teamBox.setTextColor(COL_TEXT);
            teamBox.setTextSize(12);
            GradientDrawable eb = new GradientDrawable();
            eb.setColor(COL_CARD);
            eb.setCornerRadius(dp(8));
            eb.setStroke(dp(1), COL_BORDER);
            teamBox.setBackground(eb);
            teamBox.setPadding(dp(8), dp(6), dp(8), dp(6));
            teamBox.setOnTouchListener(new View.OnTouchListener() {
                @Override public boolean onTouch(View v, MotionEvent ev) {
                    if (ev.getActionMasked() == MotionEvent.ACTION_DOWN) setPanelFocusable(true);
                    return false;
                }
            });
            createRow.addView(teamBox, weightLp(1.3f));
            createRow.addView(makePillBtn("Create / Join", COL_GOLD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    final String tName = teamBox.getText().toString().trim();
                    if (tName.isEmpty()) {
                        Toast.makeText(activity, "Enter a team name", Toast.LENGTH_SHORT).show();
                        return;
                    }
                    prefs.setTeamName(tName);
                    prefs.setTeamMode(1);
                    runVoiceTask(new Runnable() {
                        @Override public void run() {
                            NativeVoiceEngine eng = voice;
                            if (eng != null) {
                                eng.setTeam(1, tName);
                            }
                        }
                    });
                    pollVoiceAsync();
                }
            }), weightLp(1f));
            contentContainer.addView(createRow);

            // Pending Team Invites
            if (!st.invites.isEmpty()) {
                contentContainer.addView(makeSectionLabel("PENDING INVITES"));
                for (final NativeVoiceEngine.TeamInvite inv : st.invites) {
                    LinearLayout invRow = makeCardRow();
                    invRow.addView(makeInfoText(inv.team + " (from " + inv.from + ")", COL_GOLD_BRIGHT),
                            new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
                    invRow.addView(makeSmallBtn("Accept", COL_EMERALD, new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            runVoiceTask(new Runnable() {
                                @Override public void run() {
                                    NativeVoiceEngine eng = voice;
                                    if (eng != null) eng.respondTeamInvite(true, inv.from, inv.team);
                                }
                            });
                            pollVoiceAsync();
                        }
                    }));
                    invRow.addView(makeSmallBtn("Decline", COL_ROSE, new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            runVoiceTask(new Runnable() {
                                @Override public void run() {
                                    NativeVoiceEngine eng = voice;
                                    if (eng != null) eng.respondTeamInvite(false, inv.from, inv.team);
                                }
                            });
                            pollVoiceAsync();
                        }
                    }));
                    contentContainer.addView(invRow);
                }
            }
        } else {
            // Big Team Name header
            TextView teamHdr = new TextView(activity);
            teamHdr.setText("👥 Team: " + st.teamName);
            teamHdr.setTextColor(COL_GOLD_BRIGHT);
            teamHdr.setTextSize(14);
            teamHdr.setTypeface(Typeface.DEFAULT_BOLD);
            teamHdr.setPadding(dp(4), dp(4), dp(4), dp(6));
            contentContainer.addView(teamHdr);

            // 1-tap toggle: Talk to Team Only vs Everyone
            final boolean teamOnly = (st.teamMode == 1);
            contentContainer.addView(makePillBtn(
                    teamOnly ? "Talk to: 🔒 Team Only (Tap for Everyone)" : "Talk to: 🌍 Everyone (Tap for Team Only)",
                    teamOnly ? COL_CYAN : COL_EMERALD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    final int nextMode = teamOnly ? 2 : 1;
                    prefs.setTeamMode(nextMode);
                    runVoiceTask(new Runnable() {
                        @Override public void run() {
                            NativeVoiceEngine eng = voice;
                            if (eng != null) eng.setTeam(nextMode, st.teamName);
                        }
                    });
                    pollVoiceAsync();
                }
            }), fullLp(4));

            // Teammates list + quick Invite from online players
            contentContainer.addView(makeSectionLabel("TEAMMATES & INVITE"));
            int members = 0;
            for (final NativeVoiceEngine.OnlinePlayer op : st.onlinePlayers) {
                boolean sameTeam = st.teamName.equalsIgnoreCase(op.team);
                LinearLayout row = makeCardRow();
                if (sameTeam) {
                    members++;
                    row.addView(makeInfoText("🟢 " + op.name + " (Teammate)", COL_EMERALD),
                            new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
                } else if (!op.name.equalsIgnoreCase(currentUsername)) {
                    row.addView(makeInfoText("• " + op.name, COL_TEXT),
                            new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
                    row.addView(makeSmallBtn("Invite Player", COL_CYAN, new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            runVoiceTask(new Runnable() {
                                @Override public void run() {
                                    NativeVoiceEngine eng = voice;
                                    if (eng != null) eng.sendTeamInvite(op.name, st.teamName);
                                }
                            });
                            Toast.makeText(activity, "Invited " + op.name + " to " + st.teamName, Toast.LENGTH_SHORT).show();
                        }
                    }));
                } else {
                    continue;
                }
                contentContainer.addView(row);
            }
            if (members == 0 && st.onlinePlayers.isEmpty()) {
                contentContainer.addView(makeInfoText("No other online players to invite yet.", COL_MUTED));
            }

            // Red Leave Team button
            contentContainer.addView(makePillBtn("Leave Team", COL_ROSE, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    prefs.setTeamName("");
                    prefs.setTeamMode(0);
                    runVoiceTask(new Runnable() {
                        @Override public void run() {
                            NativeVoiceEngine eng = voice;
                            if (eng != null) eng.teamManage(NativeVoiceEngine.TEAM_ACT_LEAVE, "");
                        }
                    });
                    pollVoiceAsync();
                }
            }), fullLp(6));
        }
    }

    // ==================== TAB 4: PERF & SHADERS (LANDSCAPE 2-COLUMN) ====================
    private void renderGraphicsTab() {
        contentContainer.removeAllViews();
        final int savedPreset = FreedomGraphicsProbe.getSavedPreset(activity, activePreset);
        if (savedPreset >= FreedomGraphicsProbe.PRESET_VERY_LOW
                && savedPreset <= FreedomGraphicsProbe.PRESET_VANILLA) {
            activePreset = savedPreset;
        }
        LinearLayout seg = FreedomGlassKit.makeSegmentedBar(
                activity,
                new String[]{"Presets", "Shaders", "Display", "Boost"},
                gfxSubTab,
                new FreedomGlassKit.SegmentCallback() {
                    @Override public void onSelect(int index) {
                        gfxSubTab = index;
                        lastTabRenderSig = "";
                        renderGraphicsTab();
                    }
                });
        contentContainer.addView(seg, fullLp(0));
        TextView ramHint = makeInfoText("Low-RAM phones: choose 2 GB Lite / Low, then Shaders > Freedom Native > Fast for real WGSL shaders with shadows off.", COL_MUTED);
        ramHint.setTextSize(9.2f);
        contentContainer.addView(ramHint, fullLp(3));

        if (gfxSubTab == 0) {
        contentContainer.addView(makeSectionLabel("QUALITY PRESETS (LIVE) — 2 GB TO 12 GB+"));

        final String[][] presetCards = {
            {"0", "2 GB Lite", "4 Chunks • 65% Scale • Fast"},
            {"1", "Low", "6 Chunks • 75% Scale • Fast"},
            {"2", "Medium", "8 Chunks • 85% Scale • Fancy Leaves"},
            {"3", "Standard", "8 Chunks • 100% Scale • Freedom Default"},
            {"4", "High / 12 GB+", "12 Chunks • 100% Scale • Fancy"}
        };

        // Clean 2-column grid of compact quality preset tiles.
        for (int i = 0; i < presetCards.length; i += 2) {
            LinearLayout gridRow = makeRow();
            for (int col = 0; col < 2; col++) {
                int idx = i + col;
                if (idx < presetCards.length) {
                    final String[] card = presetCards[idx];
                    final int pid = Integer.parseInt(card[0]);
                    final String title = card[1];
                    final String desc = card[2];
                    final boolean sel = (activePreset == pid);

                    LinearLayout tile = new LinearLayout(activity);
                    tile.setOrientation(LinearLayout.VERTICAL);
                    tile.setPadding(dp(7), dp(5), dp(7), dp(5));
                    tile.setBackground(StarkHudKit.pillBg(
                            activity, sel ? StarkHudKit.COL_PANEL_SEL : StarkHudKit.COL_PANEL,
                            sel ? StarkHudKit.COL_GOLD : StarkHudKit.COL_BORDER, 5f));

                    TextView tTv = makeInfoText((sel ? "✓ " : "") + title, sel ? COL_GOLD_BRIGHT : COL_TEXT);
                    tTv.setTypeface(Typeface.DEFAULT_BOLD);
                    tTv.setTextSize(11.5f);
                    TextView dTv = makeInfoText(desc, COL_MUTED);
                    dTv.setTextSize(9.5f);
                    tile.addView(tTv);
                    tile.addView(dTv);
                    tile.setOnClickListener(new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            activePreset = pid;
                            FreedomGraphicsProbe.savePreset(activity, pid);
                            callbacks.onApplyGraphicsPreset(pid);
                            // Never re-enable shaders when Shaders = OFF.
                            if (activeShader == null || activeShader.isEmpty()) {
                                visualPolishFlags = 0;
                                activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE)
                                        .edit().putInt(KEY_VISUAL_POLISH, 0).apply();
                                try { callbacks.onSetVisualPolish(0); } catch (Throwable ignored) {}
                                shaderRuntimeStatus = "OFF (Vanilla)";
                            }
                            lastTabRenderSig = "";
                            renderGraphicsTab();
                        }
                    });
                    gridRow.addView(tile, weightLp(1f));
                } else {
                    View spacer = new View(activity);
                    gridRow.addView(spacer, weightLp(1f));
                }
            }
            contentContainer.addView(gridRow, fullLp(4));
        }


        contentContainer.addView(makeSectionLabel("3D MODELS QUALITY (.glb AUTO-LOD)"));
        final int curModelsQ = FreedomGraphicsProbe.getModelsQualityPref(activity);
        final String[] mqLabels = {"Auto", "Low", "Med", "High", "Off"};
        LinearLayout mqRow = makeRow();
        for (int qi = 0; qi < mqLabels.length; qi++) {
            final int qVal = qi;
            final boolean qSel = (curModelsQ == qi);
            mqRow.addView(makePillBtn((qSel ? "\u2713 " : "") + mqLabels[qi], qSel ? COL_EMERALD : COL_CARD,
                    new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            FreedomGraphicsProbe.saveModelsQualityPref(activity, qVal);
                            try { dev.horizon.android.HorizonActivity.setModelsQualityFromJava(qVal); } catch (Throwable ignored) {}
                            lastTabRenderSig = "";
                            renderGraphicsTab();
                        }
                    }), weightLp(1f));
        }
        contentContainer.addView(mqRow, fullLp(3));
        TextView glbHint = makeInfoText("Auto picks LOW (<=4 GB / PowerVR / Mali-G52), MED (6-8 GB) or HIGH (12 GB+ / PC). Applies live without restarting.", COL_MUTED);
        glbHint.setTextSize(9.2f);
        contentContainer.addView(glbHint, fullLp(4));

        } else if (gfxSubTab == 1) {
        // Flagship Freedom Native Shader: 1 real TBDR-tuned WGSL shader with 3 Tiers & 3 Styles.
        contentContainer.addView(makeSectionLabel("SHADER STATUS: " + shaderRuntimeStatus));
        final int[] curOpts = readFreedomNativeShaderOptions();
        final int curTier = curOpts[0];
        final int curStyle = curOpts[1];
        final boolean fnActive = "golden_hour.hshader".equals(activeShader);
        final String[] tierNames = {"Fast (Default)", "Balanced", "Ultra"};
        final String[] styleNames = {"Reimagined", "Unbound", "Spooky"};

        LinearLayout hdrRow = makeRow();
        hdrRow.addView(makePillBtn(
                (!fnActive && activeShader.isEmpty()) ? "✓ OFF (Vanilla)" : "OFF (Vanilla)",
                (!fnActive && activeShader.isEmpty()) ? COL_EMERALD : COL_CARD,
                new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        activeShader = "";
                        FreedomGraphicsProbe.saveActiveShader(activity, "");
                        FreedomGraphicsProbe.clearShaderPending(activity);
                        writeFreedomActiveShaderFile("off");
                        visualPolishFlags = 0;
                        activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE)
                                .edit().putInt(KEY_VISUAL_POLISH, 0).apply();
                        try { callbacks.onSetVisualPolish(0); } catch (Throwable ignored) {}
                        shaderRuntimeStatus = "OFF (Vanilla)";
                        callbacks.onApplyShader("off");
                        lastTabRenderSig = "";
                        renderGraphicsTab();
                    }
                }), weightLp(1f));
        hdrRow.addView(makePillBtn(
                fnActive ? "✓ Freedom Native ON" : "Enable Freedom Native",
                fnActive ? COL_CYAN : COL_CARD,
                new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        writeFreedomNativeShaderOptions(curTier, curStyle);
                        writeFreedomActiveShaderFile("golden_hour.hshader");
                        FreedomGraphicsProbe.saveActiveShader(activity, "golden_hour.hshader");
                        visualPolishFlags = 0;
                        activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE)
                                .edit().putInt(KEY_VISUAL_POLISH, 0).apply();
                        try { callbacks.onSetVisualPolish(0); } catch (Throwable ignored) {}
                        activeShader = "golden_hour.hshader";
                        shaderRuntimeStatus = "Freedom Native (" + tierNames[curTier] + " • " + styleNames[curStyle] + ")";
                        callbacks.onApplyShader("golden_hour.hshader");
                        lastTabRenderSig = "";
                        renderGraphicsTab();
                    }
                }), weightLp(1.4f));
        contentContainer.addView(hdrRow, fullLp(4));

        contentContainer.addView(makeSectionLabel("PERFORMANCE TIER (WGSL TBDR)"));
        LinearLayout tierRow = makeRow();
        for (int ti = 0; ti < 3; ti++) {
            final int tVal = ti;
            final boolean sel = fnActive && curTier == ti;
            tierRow.addView(makePillBtn(
                    (sel ? "✓ " : "") + tierNames[ti],
                    sel ? COL_EMERALD : COL_CARD,
                    new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            writeFreedomNativeShaderOptions(tVal, curStyle);
                            writeFreedomActiveShaderFile("golden_hour.hshader");
                            FreedomGraphicsProbe.saveActiveShader(activity, "golden_hour.hshader");
                            visualPolishFlags = 0;
                            try { callbacks.onSetVisualPolish(0); } catch (Throwable ignored) {}
                            activeShader = "golden_hour.hshader";
                            shaderRuntimeStatus = "Freedom Native (" + tierNames[tVal] + " • " + styleNames[curStyle] + ")";
                            callbacks.onApplyShader("golden_hour.hshader");
                            lastTabRenderSig = "";
                            renderGraphicsTab();
                        }
                    }), weightLp(1f));
        }
        contentContainer.addView(tierRow, fullLp(3));

        contentContainer.addView(makeSectionLabel("VISUAL STYLE"));
        LinearLayout styleRow = makeRow();
        for (int si = 0; si < 3; si++) {
            final int sVal = si;
            final boolean sel = fnActive && curStyle == si;
            styleRow.addView(makePillBtn(
                    (sel ? "✓ " : "") + styleNames[si],
                    sel ? COL_CYAN : COL_CARD,
                    new View.OnClickListener() {
                        @Override public void onClick(View v) {
                            writeFreedomNativeShaderOptions(curTier, sVal);
                            writeFreedomActiveShaderFile("golden_hour.hshader");
                            FreedomGraphicsProbe.saveActiveShader(activity, "golden_hour.hshader");
                            visualPolishFlags = 0;
                            try { callbacks.onSetVisualPolish(0); } catch (Throwable ignored) {}
                            activeShader = "golden_hour.hshader";
                            shaderRuntimeStatus = "Freedom Native (" + tierNames[curTier] + " • " + styleNames[sVal] + ")";
                            callbacks.onApplyShader("golden_hour.hshader");
                            lastTabRenderSig = "";
                            renderGraphicsTab();
                        }
                    }), weightLp(1f));
        }
        contentContainer.addView(styleRow, fullLp(3));

        TextView fnHint = makeInfoText(
                "Fast: Shadowless Pro (waving, refraction water, 3D lights, glowing ores, no bloom, ACES) • Balanced: 512px PCF shadows + bloom • Ultra: 1024px shadows + Water mirror.",
                COL_MUTED);
        fnHint.setTextSize(9.2f);
        contentContainer.addView(fnHint, fullLp(4));

        } else if (gfxSubTab == 2) {
        // ---- Display Refresh Rate / FPS Selector (2 rows of 3 for crisp small-screen layout) ----
        final int curHz = FreedomGraphicsProbe.getDisplayHzPref(activity);
        final int maxPanelHz = FreedomGraphicsProbe.getMaxRefreshHz(activity);
        contentContainer.addView(makeSectionLabel(
                "REFRESH RATE / FPS (MAX PANEL: " + maxPanelHz + " HZ)"));
        final int[] hzOptions = {40, 60, 70, 90, 120, FreedomGraphicsProbe.DISPLAY_HZ_AUTO};
        final String[] hzLabels = {"40 Hz", "60 Hz", "70 Hz", "90 Hz", "120 Hz", "Auto"};
        for (int rowStart = 0; rowStart < hzOptions.length; rowStart += 3) {
            LinearLayout hzRow = makeRow();
            for (int col = 0; col < 3 && (rowStart + col) < hzOptions.length; col++) {
                final int hzVal = hzOptions[rowStart + col];
                final String lbl = hzLabels[rowStart + col];
                final boolean sel = (curHz == hzVal);
                final boolean supported = (hzVal == FreedomGraphicsProbe.DISPLAY_HZ_AUTO)
                        || (hzVal == 60)
                        || FreedomGraphicsProbe.isDisplayHzSupported(activity, hzVal);
                Button hzBtn = makePillBtn(lbl, sel ? COL_GOLD : COL_CARD, new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        if (!supported && !sel) {
                            Toast.makeText(activity,
                                    lbl + " is not supported on this display (max " + maxPanelHz + " Hz)",
                                    Toast.LENGTH_SHORT).show();
                            return;
                        }
                        if (hzVal > 0) {
                            saveTargetFpsPref(activity, hzVal);
                            callbacks.onSetTargetFps(hzVal);
                        } else {
                            saveTargetFpsPref(activity, 120);
                            callbacks.onSetTargetFps(120);
                        }
                        callbacks.onSetDisplayHz(hzVal);
                        Toast.makeText(activity,
                                hzVal == 0 ? "Refresh Rate: Auto (System / Uncapped)"
                                        : ("Refresh Rate: " + hzVal + " Hz"),
                                Toast.LENGTH_SHORT).show();
                        lastTabRenderSig = "";
                        renderGraphicsTab();
                    }
                });
                hzBtn.setSingleLine(true);
                hzBtn.setTextSize(10f);
                hzBtn.setPadding(dp(6), dp(6), dp(6), dp(6));
                if (!supported && !sel) {
                    hzBtn.setAlpha(0.4f);
                }
                hzRow.addView(hzBtn, weightLp(1f));
            }
            contentContainer.addView(hzRow, fullLp(rowStart == 0 ? 4 : 3));
        }

        // ---- Resolution Scale Slider (50% - 100%, 5% steps, apply on release) ----
        final int curScale = FreedomGraphicsProbe.getRenderScalePref(activity);
        LinearLayout scaleCard = makeCardRow();
        scaleCard.setOrientation(LinearLayout.VERTICAL);
        LinearLayout scaleHdr = new LinearLayout(activity);
        scaleHdr.setOrientation(LinearLayout.HORIZONTAL);
        scaleHdr.setGravity(Gravity.CENTER_VERTICAL);
        TextView scaleTitle = makeInfoText("Resolution Scale (Offscreen)", COL_TEXT);
        scaleTitle.setTextSize(10.5f);
        scaleTitle.setTypeface(Typeface.DEFAULT_BOLD);
        final TextView scaleValTv = makeInfoText(curScale + "%", COL_GOLD_BRIGHT);
        scaleValTv.setTextSize(10.5f);
        scaleValTv.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        scaleHdr.addView(scaleTitle, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        scaleHdr.addView(scaleValTv);
        scaleCard.addView(scaleHdr);

        final int[] lastSentScale = {curScale};
        SeekBar scaleBar = new SeekBar(activity);
        StarkHudKit.styleSeekBar(scaleBar, StarkHudKit.COL_GOLD);
        scaleBar.setMax(10); // 50 + (0..10) * 5 = 50%..100%
        scaleBar.setProgress(Math.max(0, Math.min(10, (curScale - 50) / 5)));
        scaleBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar sb, int progress, boolean fromUser) {
                scaleValTv.setText((50 + progress * 5) + "%");
            }
            @Override public void onStartTrackingTouch(SeekBar sb) {}
            @Override public void onStopTrackingTouch(SeekBar sb) {
                int pct = 50 + sb.getProgress() * 5;
                if (pct != lastSentScale[0]) {
                    lastSentScale[0] = pct;
                    callbacks.onSetRenderScale(pct);
                }
            }
        });
        scaleCard.addView(scaleBar, fullLp(2));
        contentContainer.addView(scaleCard, fullLp(4));

        // ---- Render Distance Slider (2 - 16 chunks, apply on release) ----
        final int curRd = FreedomGraphicsProbe.getRenderDistancePref(activity);
        LinearLayout rdCard = makeCardRow();
        rdCard.setOrientation(LinearLayout.VERTICAL);
        LinearLayout rdHdr = new LinearLayout(activity);
        rdHdr.setOrientation(LinearLayout.HORIZONTAL);
        rdHdr.setGravity(Gravity.CENTER_VERTICAL);
        TextView rdTitle = makeInfoText("Render Distance", COL_TEXT);
        rdTitle.setTextSize(10.5f);
        rdTitle.setTypeface(Typeface.DEFAULT_BOLD);
        final TextView rdValTv = makeInfoText(curRd + " chunks", COL_CYAN);
        rdValTv.setTextSize(10.5f);
        rdValTv.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        rdHdr.addView(rdTitle, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        rdHdr.addView(rdValTv);
        rdCard.addView(rdHdr);

        final int[] lastSentRd = {curRd};
        SeekBar rdBar = new SeekBar(activity);
        StarkHudKit.styleSeekBar(rdBar, StarkHudKit.COL_CYAN);
        rdBar.setMax(14); // 2 + (0..14) = 2..16 chunks
        rdBar.setProgress(Math.max(0, Math.min(14, curRd - 2)));
        rdBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar sb, int progress, boolean fromUser) {
                rdValTv.setText((2 + progress) + " chunks");
            }
            @Override public void onStartTrackingTouch(SeekBar sb) {}
            @Override public void onStopTrackingTouch(SeekBar sb) {
                int chunks = 2 + sb.getProgress();
                if (chunks != lastSentRd[0]) {
                    lastSentRd[0] = chunks;
                    callbacks.onSetRenderDistance(chunks);
                }
            }
        });
        rdCard.addView(rdBar, fullLp(2));
        contentContainer.addView(rdCard, fullLp(4));

        // Target FPS Pacing Row (cycles all TARGET_FPS_OPTIONS incl. 40 & 70) + FPS HUD Toggle
        LinearLayout fpsRow = makeRow();
        final int curCap = getTargetFpsPref(activity);
        int curIdx = 0;
        for (int i = 0; i < TARGET_FPS_OPTIONS.length; i++) {
            if (TARGET_FPS_OPTIONS[i] == curCap) { curIdx = i; break; }
        }
        final int nextCap = TARGET_FPS_OPTIONS[(curIdx + 1) % TARGET_FPS_OPTIONS.length];
        String capLabel = (curHz == FreedomGraphicsProbe.DISPLAY_HZ_AUTO && curCap == 120)
                ? "FPS Cap: Auto"
                : ("FPS Cap: " + curCap + " FPS");
        fpsRow.addView(makePillBtn(capLabel, COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                saveTargetFpsPref(activity, nextCap);
                callbacks.onSetTargetFps(nextCap);
                Toast.makeText(activity, "Target FPS locked to " + nextCap + " FPS (Fifo)", Toast.LENGTH_SHORT).show();
                lastTabRenderSig = "";
                renderGraphicsTab();
            }
        }), weightLp(1f));
        fpsRow.addView(makePillBtn(fpsEnabled ? "FPS HUD: ON" : "FPS HUD: OFF",
                fpsEnabled ? COL_EMERALD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                fpsEnabled = !fpsEnabled;
                callbacks.onToggleFps(fpsEnabled);
                lastTabRenderSig = "";
                renderGraphicsTab();
            }
        }), weightLp(1f));
        final boolean coordsOn = activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE)
                .getBoolean(KEY_SHOW_COORDS, true);
        fpsRow.addView(makePillBtn(coordsOn ? "XYZ HUD: ON" : "XYZ HUD: OFF",
                coordsOn ? COL_EMERALD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                boolean next = !coordsOn;
                activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE)
                        .edit().putBoolean(KEY_SHOW_COORDS, next).apply();
                callbacks.onToggleShowCoordinates(next);
                lastTabRenderSig = "";
                renderGraphicsTab();
            }
        }), weightLp(1f));
        contentContainer.addView(fpsRow, fullLp(4));

        // Graphics Backend Selector (Auto / Vulkan / OpenGL ES) & Reset to Safe Defaults
        contentContainer.addView(makeSectionLabel("GRAPHICS BACKEND & RECOVERY"));
        LinearLayout backendRow = new LinearLayout(activity);
        backendRow.setOrientation(LinearLayout.HORIZONTAL);
        final String curBackend = FreedomGraphicsProbe.getBackendOverride(activity);
        String backendLabel = "vulkan".equals(curBackend) ? "API: Vulkan"
                : ("gles".equals(curBackend) ? "API: OpenGL ES" : "API: Auto");
        backendRow.addView(makePillBtn(backendLabel, COL_CYAN, new View.OnClickListener() {
            @Override public void onClick(View v) {
                String next = "auto".equals(curBackend) ? "vulkan"
                        : ("vulkan".equals(curBackend) ? "gles" : "auto");
                FreedomGraphicsProbe.setBackendOverride(activity, next);
                String lbl = "vulkan".equals(next) ? "Vulkan" : ("gles".equals(next) ? "OpenGL ES" : "Auto");
                Toast.makeText(activity, "Graphics API set to " + lbl + " (applies on next launch)", Toast.LENGTH_LONG).show();
                lastTabRenderSig = "";
                renderGraphicsTab();
            }
        }), weightLp(1f));
        backendRow.addView(makePillBtn("Reset Safe Defaults", COL_ROSE, new View.OnClickListener() {
            @Override public void onClick(View v) {
                FreedomGraphicsProbe.resetToSafeDefaults(activity);
                perfBoostEnabled = false;
                perfBoostFlags = PERF_FLAGS_ALL;
                savePerfBoostPref(activity, false, PERF_FLAGS_ALL);
                autoFpsTunerEnabled = false;
                saveAutoFpsTunerPref(activity, false);
                saveTargetFpsPref(activity, 60);
                callbacks.onApplyShader("");
                activeShader = "";
                activePreset = FreedomGraphicsProbe.PRESET_LOW;
                callbacks.onApplyGraphicsPreset(FreedomGraphicsProbe.PRESET_LOW);
                callbacks.onSetPerformanceBoost(false, PERF_FLAGS_ALL);
                callbacks.onSetAutoFpsTuner(autoFpsTunerEnabled);
                callbacks.onSetDisplayHz(60);
                callbacks.onSetTargetFps(60);
                callbacks.onSetRenderScale(60);
                callbacks.onSetRenderDistance(4);
                Toast.makeText(activity, "Reset to Safe Defaults (Low, 4 chunks, 60% scale, 60 Hz)", Toast.LENGTH_LONG).show();
                lastTabRenderSig = "";
                renderGraphicsTab();
            }
        }), weightLp(1f));
        contentContainer.addView(backendRow, fullLp(4));

        // Compatibility Diagnostics Card (Live RSS MB, GPU Backend, Render Scale %, FPS)

        contentContainer.addView(makeSectionLabel("PHASE 4 VISUAL POLISH (<0.5MS)"));
        LinearLayout polishRow = makeRow();
        final int[] pBits = {POLISH_HORIZON_FOG, POLISH_WATER_SHIMMER, POLISH_COLOR_GRADE};
        final String[] pNames = {"Freedom Fog", "Water Shimmer", "Color Grade"};
        for (int i = 0; i < 3; i++) {
            final int bit = pBits[i];
            final boolean on = (visualPolishFlags & bit) != 0;
            polishRow.addView(makePillBtn((on ? "✓ " : "") + pNames[i], on ? COL_CYAN : COL_CARD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    visualPolishFlags ^= bit;
                    activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE).edit()
                            .putInt(KEY_VISUAL_POLISH, visualPolishFlags).apply();
                    try { callbacks.onSetVisualPolish(visualPolishFlags); } catch (Throwable ignored) {}
                    lastTabRenderSig = "";
                    renderGraphicsTab();
                }
            }), weightLp(1f));
        }
        contentContainer.addView(polishRow);


        } else {
        contentContainer.addView(makeSectionLabel("ENGINE CONTROLS"));
        LinearLayout toggleRow = makeRow();

        final boolean occOn = (perfBoostFlags & PERF_FLAG_CAVE_CULLING) != 0;
        toggleRow.addView(makePillBtn(occOn ? "Occlusion: ON" : "Occlusion: OFF",
                occOn ? COL_EMERALD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (occOn) perfBoostFlags &= ~PERF_FLAG_CAVE_CULLING;
                else perfBoostFlags |= PERF_FLAG_CAVE_CULLING;
                savePerfBoostPref(activity, perfBoostEnabled, perfBoostFlags);
                callbacks.onSetPerformanceBoost(perfBoostEnabled, perfBoostFlags);
                lastTabRenderSig = "";
                renderGraphicsTab();
            }
        }), weightLp(1f));

        toggleRow.addView(makePillBtn(autoFpsTunerEnabled ? "Auto FPS Dist: ON" : "Auto FPS Dist: OFF",
                autoFpsTunerEnabled ? COL_EMERALD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                autoFpsTunerEnabled = !autoFpsTunerEnabled;
                saveAutoFpsTunerPref(activity, autoFpsTunerEnabled);
                callbacks.onSetAutoFpsTuner(autoFpsTunerEnabled);
                Toast.makeText(activity,
                        autoFpsTunerEnabled ? "Auto FPS Distance ON (4-6 chunks)" : "Auto FPS Distance OFF",
                        Toast.LENGTH_SHORT).show();
                lastTabRenderSig = "";
                renderGraphicsTab();
            }
        }), weightLp(1f));

        toggleRow.addView(makePillBtn(perfBoostEnabled ? "Perf Boost: ON" : "Perf Boost: OFF",
                perfBoostEnabled ? COL_GOLD : COL_CARD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                perfBoostEnabled = !perfBoostEnabled;
                savePerfBoostPref(activity, perfBoostEnabled, perfBoostFlags);
                callbacks.onSetPerformanceBoost(perfBoostEnabled, perfBoostFlags);
                Toast.makeText(activity,
                        perfBoostEnabled ? "Performance Boost ON" : "Performance Boost OFF",
                        Toast.LENGTH_SHORT).show();
                lastTabRenderSig = "";
                renderGraphicsTab();
            }
        }), weightLp(1f));

        contentContainer.addView(toggleRow, fullLp(4));

        LinearLayout perfRow = makeRow();
        perfRow.addView(makePillBtn(
                livePerfEnabled ? "Live Perf Profiler: ON" : "Live Perf Profiler: OFF",
                livePerfEnabled ? COL_CYAN : COL_CARD,
                new View.OnClickListener() {
                    @Override public void onClick(View v) {
                        livePerfEnabled = !livePerfEnabled;
                        activity.getSharedPreferences(UI_PREFS, Context.MODE_PRIVATE)
                                .edit().putBoolean(KEY_LIVE_PERF_PROFILER, livePerfEnabled).apply();
                        try { callbacks.onSetPerfProfilerEnabled(livePerfEnabled); } catch (Throwable ignored) {}
                        Toast.makeText(activity,
                                livePerfEnabled ? "Live Perf Profiler ON" : "Live Perf Profiler OFF",
                                Toast.LENGTH_SHORT).show();
                        lastTabRenderSig = "";
                        renderGraphicsTab();
                    }
                }), weightLp(1.2f));
        perfRow.addView(makePillBtn("Send Logs & FPS", COL_GOLD, new View.OnClickListener() {
            @Override public void onClick(View v) {
                String snap = "";
                try { snap = callbacks.getLatestPerfSnapshotJson(); } catch (Throwable ignored) {}
                FreedomCrashReporter.sendManualDiagnosticsAsync(activity, snap);
                Toast.makeText(activity, "Sending FPS & logs to server...", Toast.LENGTH_SHORT).show();
            }
        }), weightLp(1f));
        contentContainer.addView(perfRow, fullLp(4));

        LinearLayout fbRow = makeRow();
        fbRow.addView(makePillBtn("Report Problem", COL_ROSE, new View.OnClickListener() {
            @Override public void onClick(View v) {
                showProblemReportDialog();
            }
        }), weightLp(1f));
        contentContainer.addView(fbRow, fullLp(4));

        String profSummary = "";
        try { profSummary = callbacks.getPerfOverlaySummary(); } catch (Throwable ignored) {}
        if (livePerfEnabled && profSummary != null && !profSummary.isEmpty()) {
            TextView pTv = makeInfoText(profSummary, COL_CYAN);
            pTv.setTextSize(9.2f);
            pTv.setTypeface(Typeface.MONOSPACE);
            contentContainer.addView(pTv, fullLp(2));
        }

        contentContainer.addView(makeSectionLabel("COMPATIBILITY DIAGNOSTICS"));
        LinearLayout diagRow = makeCardRow();
        long rssMb = readLiveRssMb();
        String liveDiag = callbacks.getLiveDiagInfo();
        String safeTag = FreedomGraphicsProbe.isSafeUltraLowMode(activity)
                ? " • SAFE MODE"
                : (FreedomGraphicsProbe.isBudgetDevice(activity) ? " • <=6GB RAM CAP" : "");
        TextView diagTv = makeInfoText(
                "RSS: " + rssMb + " MB • " + liveDiag + safeTag,
                rssMb > 520 ? COL_GOLD : COL_CYAN);
        diagTv.setTextSize(10f);
        diagRow.addView(diagTv, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        diagRow.addView(makeSmallBtn("↻", COL_BORDER, new View.OnClickListener() {
            @Override public void onClick(View v) {
                lastTabRenderSig = "";
                renderGraphicsTab();
            }
        }));
        contentContainer.addView(diagRow);
        }
    }

    // ==================== UI HELPERS ====================

    private LinearLayout makeRow() {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams lp = fullLp(4);
        row.setLayoutParams(lp);
        return row;
    }

    private LinearLayout makeCardRow() {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(7), dp(5), dp(7), dp(5));
        row.setBackground(StarkHudKit.panelBg(activity, StarkHudKit.COL_PANEL, StarkHudKit.COL_BORDER, 5f, false));
        LinearLayout.LayoutParams lp = fullLp(4);
        row.setLayoutParams(lp);
        return row;
    }

    private TextView makeSectionLabel(String text) {
        return StarkHudKit.makeSectionHeader(activity, text, StarkHudKit.COL_GOLD_BRIGHT);
    }

    private TextView makeInfoText(String text, int color) {
        TextView tv = new TextView(activity);
        tv.setText(text);
        tv.setTextColor(color);
        tv.setTextSize(10f);
        tv.setPadding(dp(2), dp(1), dp(2), dp(1));
        return tv;
    }

    private Button makePillBtn(String text, int bgColor, View.OnClickListener click) {
        return StarkHudKit.makeArmorBtn(activity, text, bgColor, click);
    }

    private Button makeSmallBtn(String text, int bgColor, View.OnClickListener click) {
        Button b = StarkHudKit.makeArmorSmallBtn(activity, text, bgColor, click);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.leftMargin = dp(4);
        b.setLayoutParams(lp);
        return b;
    }

    private LinearLayout.LayoutParams weightLp(float w) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, w);
        lp.leftMargin = dp(2);
        lp.rightMargin = dp(2);
        return lp;
    }

    private LinearLayout.LayoutParams fullLp(int topMarginDp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.topMargin = dp(topMarginDp);
        return lp;
    }

    private void showProblemReportDialog() {
        try {
            final String[] categories = {"FPS / Lag", "Crash", "Voice", "Graphics", "Other"};
            android.widget.LinearLayout box = new android.widget.LinearLayout(activity);
            box.setOrientation(android.widget.LinearLayout.VERTICAL);
            int pad = dp(16);
            box.setPadding(pad, dp(10), pad, dp(4));

            final android.widget.Spinner catSpinner = new android.widget.Spinner(activity);
            android.widget.ArrayAdapter<String> adapter = new android.widget.ArrayAdapter<>(
                    activity, android.R.layout.simple_spinner_dropdown_item, categories);
            catSpinner.setAdapter(adapter);
            box.addView(catSpinner, new android.widget.LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

            final android.widget.EditText input = new android.widget.EditText(activity);
            input.setHint("Describe lag, bug, crash, or feedback...");
            input.setMaxLines(4);
            input.setFilters(new android.text.InputFilter[]{new android.text.InputFilter.LengthFilter(500)});
            android.widget.LinearLayout.LayoutParams ilp = new android.widget.LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            ilp.topMargin = dp(10);
            box.addView(input, ilp);

            new android.app.AlertDialog.Builder(activity)
                    .setTitle("Report a Problem")
                    .setMessage("Attaches device specs, live FPS snapshot & latest.log tail.")
                    .setView(box)
                    .setNegativeButton("Cancel", null)
                    .setPositiveButton("Send", new android.content.DialogInterface.OnClickListener() {
                        @Override public void onClick(android.content.DialogInterface d, int w) {
                            String comment = input.getText() != null ? input.getText().toString().trim() : "";
                            if (comment.isEmpty()) {
                                Toast.makeText(activity, "Please enter a short comment", Toast.LENGTH_SHORT).show();
                                return;
                            }
                            int idx = Math.max(0, Math.min(catSpinner.getSelectedItemPosition(), categories.length - 1));
                            String cat = categories[idx];
                            String snap = "";
                            try { snap = callbacks.getLatestPerfSnapshotJson(); } catch (Throwable ignored) {}
                            FreedomCrashReporter.sendUserFeedbackAsync(activity, cat, comment, snap);
                            Toast.makeText(activity, "Report sent with specs & logs!", Toast.LENGTH_SHORT).show();
                        }
                    })
                    .show();
        } catch (Throwable ignored) {}
    }

    private int dp(int v) {
        return Math.round(v * activity.getResources().getDisplayMetrics().density);
    }
}
