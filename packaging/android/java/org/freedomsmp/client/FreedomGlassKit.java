package org.freedomsmp.client;

import android.app.Activity;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.graphics.drawable.ClipDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.LayerDrawable;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;

/**
 * FreedomGlassKit — Modern Obsidian Smoked-Glass Design System (v2.2.0).
 * Inspired by Apple VisionOS dark smoked glass & flagship mobile game UIs:
 * - Calm, breathable dark obsidian surfaces with subtle 1dp translucent white rims
 * - Single disciplined Amber-Gold primary accent (zero competing neon borders)
 * - Clean rounded geometry (18dp sheets, 12dp cards, 10dp buttons, pill capsules)
 * - Smooth capsule SeekBars with crisp circular thumbs
 * - Non-intrusive top-center floating glass Toast pill (never covers the hotbar)
 */
public final class FreedomGlassKit {
    // Calm Obsidian Smoked-Glass Palette (60-30-10 rule)
    public static final int SHEET_BG = 0xEA0A0E17;
    public static final int RAIL_BG = 0xC4070B12;
    public static final int CARD_BG = 0xC8121927;
    public static final int CARD_SEL_BG = 0xE61B2538;
    public static final int INPUT_BG = 0xCC0D1320;
    public static final int SEG_BG = 0xCC0B101B;

    public static final int RIM_SHEET = 0x24FFFFFF;
    public static final int RIM_SUBTLE = 0x16FFFFFF;
    public static final int RIM_ACTIVE = 0xAAFFD166;

    // Disciplined Accent Hierarchy
    public static final int GOLD = 0xFFF5A623;
    public static final int GOLD_BRIGHT = 0xFFFFD166;
    public static final int ICE = 0xFF38BDF8;
    public static final int EMERALD = 0xFF22C55E;
    public static final int CORAL = 0xFFEF4444;
    public static final int TEXT = 0xFFF8FAFC;
    public static final int TEXT_SEC = 0xFF94A3B8;
    public static final int DARK_INK = 0xFF0A0E17;

    private static final Handler UI = new Handler(Looper.getMainLooper());
    private static View activeToastView = null;
    private static WindowManager activeToastWm = null;

    private FreedomGlassKit() {}

    public static int dp(Context ctx, float v) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, v, ctx.getResources().getDisplayMetrics()));
    }

    public static GradientDrawable roundRect(Context ctx, int fill, int stroke, float strokeDp, float radiusDp) {
        GradientDrawable d = new GradientDrawable();
        d.setShape(GradientDrawable.RECTANGLE);
        d.setColor(fill);
        d.setCornerRadius(dp(ctx, radiusDp));
        if (stroke != 0 && strokeDp > 0f) {
            d.setStroke(Math.max(1, dp(ctx, strokeDp)), stroke);
        }
        return d;
    }

    public static GradientDrawable goldGradient(Context ctx, float radiusDp) {
        GradientDrawable d = new GradientDrawable(
                GradientDrawable.Orientation.TL_BR,
                new int[]{0xFFFFC857, 0xFFF59E0B});
        d.setCornerRadius(dp(ctx, radiusDp));
        return d;
    }

    public static GradientDrawable sheetBg(Context ctx) {
        return roundRect(ctx, SHEET_BG, RIM_SHEET, 1f, 18f);
    }

    public static GradientDrawable cardBg(Context ctx, boolean selected) {
        return roundRect(
                ctx,
                selected ? CARD_SEL_BG : CARD_BG,
                selected ? RIM_ACTIVE : RIM_SUBTLE,
                selected ? 1.2f : 0.8f,
                12f);
    }

    public static GradientDrawable pillBg(Context ctx, int fill, int stroke) {
        return roundRect(ctx, fill, stroke, stroke == 0 ? 0f : 0.8f, 999f);
    }

    public static GradientDrawable segmentContainerBg(Context ctx) {
        return roundRect(ctx, SEG_BG, RIM_SUBTLE, 0.8f, 11f);
    }

    public static boolean isLight(int color) {
        int r = (color >> 16) & 0xFF;
        int g = (color >> 8) & 0xFF;
        int b = color & 0xFF;
        return (r * 299 + g * 587 + b * 114) / 1000 > 145;
    }

    public static Button makeButton(Context ctx, String label, int accentOrFill, View.OnClickListener click) {
        Button b = new Button(ctx);
        b.setAllCaps(false);
        b.setText(label);
        b.setSingleLine(true);
        b.setMinHeight(0);
        b.setMinimumHeight(0);
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setTypeface(Typeface.DEFAULT_BOLD);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.8f);
        b.setPadding(dp(ctx, 10), dp(ctx, 6), dp(ctx, 10), dp(ctx, 6));
        b.setStateListAnimator(null);

        if (accentOrFill == GOLD || accentOrFill == GOLD_BRIGHT) {
            b.setBackground(goldGradient(ctx, 10f));
            b.setTextColor(DARK_INK);
        } else if (isLight(accentOrFill) || accentOrFill == CORAL || accentOrFill == 0xFFDC2626 || accentOrFill == 0xFFEA580C) {
            b.setBackground(roundRect(ctx, accentOrFill, 0, 0f, 10f));
            b.setTextColor(isLight(accentOrFill) ? DARK_INK : TEXT);
        } else {
            b.setBackground(roundRect(ctx, 0xCC1A2233, RIM_SUBTLE, 0.8f, 10f));
            b.setTextColor(TEXT);
        }
        if (click != null) b.setOnClickListener(click);
        return b;
    }

    public static Button makeSmallButton(Context ctx, String label, int accentOrFill, View.OnClickListener click) {
        Button b = makeButton(ctx, label, accentOrFill, click);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.8f);
        b.setPadding(dp(ctx, 8), dp(ctx, 4.5f), dp(ctx, 8), dp(ctx, 4.5f));
        return b;
    }

    /** Clean modern segmented control row (Apple / Ore UI style). */
    public static LinearLayout makeSegmentedBar(
            Context ctx, String[] labels, int activeIdx, final SegmentCallback cb) {
        LinearLayout bar = new LinearLayout(ctx);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setPadding(dp(ctx, 3), dp(ctx, 3), dp(ctx, 3), dp(ctx, 3));
        bar.setBackground(segmentContainerBg(ctx));

        for (int i = 0; i < labels.length; i++) {
            final int idx = i;
            boolean sel = (i == activeIdx);
            TextView tv = new TextView(ctx);
            tv.setText(labels[i]);
            tv.setGravity(Gravity.CENTER);
            tv.setSingleLine(true);
            tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.2f);
            tv.setTypeface(Typeface.DEFAULT_BOLD);
            tv.setPadding(dp(ctx, 8), dp(ctx, 5), dp(ctx, 8), dp(ctx, 5));
            tv.setTextColor(sel ? DARK_INK : TEXT_SEC);
            if (sel) {
                tv.setBackground(goldGradient(ctx, 8f));
            }
            tv.setOnClickListener(new View.OnClickListener() {
                @Override public void onClick(View v) {
                    if (cb != null) cb.onSelect(idx);
                }
            });
            bar.addView(tv, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        }
        return bar;
    }

    public interface SegmentCallback {
        void onSelect(int index);
    }

    public static LinearLayout makeCard(Context ctx, boolean selected) {
        LinearLayout card = new LinearLayout(ctx);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(ctx, 9), dp(ctx, 8), dp(ctx, 9), dp(ctx, 8));
        card.setBackground(cardBg(ctx, selected));
        return card;
    }

    public static TextView makeSectionLabel(Context ctx, String label) {
        TextView tv = new TextView(ctx);
        tv.setText(label);
        tv.setTextColor(TEXT_SEC);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.6f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setLetterSpacing(0.06f);
        tv.setPadding(dp(ctx, 2), dp(ctx, 6), dp(ctx, 2), dp(ctx, 3));
        return tv;
    }

    /** Sleek rounded SeekBar with glowing circular thumb (zero stock Android look). */
    public static void styleSeekBar(SeekBar sb, int accentColor) {
        Context ctx = sb.getContext();
        GradientDrawable bgTrack = roundRect(ctx, 0xFF1D273B, 0, 0f, 999f);
        GradientDrawable fillTrack = roundRect(ctx, accentColor, 0, 0f, 999f);
        LayerDrawable ld = new LayerDrawable(new Drawable[]{
                bgTrack,
                new ClipDrawable(fillTrack, Gravity.START, ClipDrawable.HORIZONTAL)
        });
        ld.setId(0, android.R.id.background);
        ld.setId(1, android.R.id.progress);
        sb.setProgressDrawable(ld);

        GradientDrawable thumb = new GradientDrawable();
        thumb.setShape(GradientDrawable.OVAL);
        thumb.setColor(0xFFFFFFFF);
        thumb.setStroke(dp(ctx, 2.5f), accentColor);
        thumb.setSize(dp(ctx, 15), dp(ctx, 15));
        sb.setThumb(thumb);
        sb.setSplitTrack(false);
        sb.setPadding(dp(ctx, 8), dp(ctx, 4), dp(ctx, 8), dp(ctx, 4));
        sb.setMinimumHeight(dp(ctx, 22));
    }

    /** Clean frosted glass Orb drawable with minimal Freedom F mark & live status dot. */
    public static final class SleekOrbDrawable extends Drawable {
        private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
        private int ringColor = GOLD_BRIGHT;
        private int dotColor = 0;

        public void setState(int ringColor, int dotColor) {
            if (this.ringColor == ringColor && this.dotColor == dotColor) return;
            this.ringColor = ringColor;
            this.dotColor = dotColor;
            invalidateSelf();
        }

        @Override
        public void draw(Canvas c) {
            Rect b = getBounds();
            if (b.isEmpty()) return;
            float cx = b.exactCenterX();
            float cy = b.exactCenterY();
            float r = Math.min(b.width(), b.height()) * 0.46f;

            // Dark smoked-glass circle
            p.setStyle(Paint.Style.FILL);
            p.setColor(0xE00A0E17);
            c.drawCircle(cx, cy, r, p);

            // Crisp thin translucent outer rim
            p.setStyle(Paint.Style.STROKE);
            p.setStrokeWidth(Math.max(1.8f, r * 0.095f));
            p.setColor(ringColor);
            c.drawCircle(cx, cy, r * 0.94f, p);

            // Minimal centered geometric "F" / Freedom wing emblem
            p.setColor(GOLD_BRIGHT);
            p.setStyle(Paint.Style.FILL);
            float bar = r * 0.16f;
            c.drawRoundRect(cx - r * 0.34f, cy - r * 0.44f, cx - r * 0.34f + bar, cy + r * 0.44f, bar * 0.4f, bar * 0.4f, p);
            c.drawRoundRect(cx - r * 0.34f, cy - r * 0.44f, cx + r * 0.38f, cy - r * 0.44f + bar, bar * 0.4f, bar * 0.4f, p);
            c.drawRoundRect(cx - r * 0.34f, cy - bar * 0.4f, cx + r * 0.22f, cy + bar * 0.6f, bar * 0.4f, bar * 0.4f, p);

            if (dotColor != 0) {
                float dx = cx + r * 0.68f;
                float dy = cy + r * 0.68f;
                float dr = r * 0.24f;
                p.setColor(0xFF0A0E17);
                c.drawCircle(dx, dy, dr * 1.35f, p);
                p.setColor(dotColor);
                c.drawCircle(dx, dy, dr, p);
            }
        }

        @Override public void setAlpha(int alpha) { p.setAlpha(alpha); invalidateSelf(); }
        @Override public void setColorFilter(ColorFilter cf) { p.setColorFilter(cf); invalidateSelf(); }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    }

    /** Sleek top-center floating glass notification pill (never covers the hotbar). */
    public static void showToast(final Activity activity, final String message, final int dotColor) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed() || message == null || message.isEmpty()) {
            return;
        }
        UI.post(new Runnable() {
            @Override public void run() {
                dismissActiveToast();
                View decor = activity.getWindow() != null ? activity.getWindow().getDecorView() : null;
                IBinder token = decor != null ? decor.getWindowToken() : null;
                final WindowManager wm = (WindowManager) activity.getSystemService(Context.WINDOW_SERVICE);
                if (token == null || wm == null) return;

                LinearLayout pill = new LinearLayout(activity);
                pill.setOrientation(LinearLayout.HORIZONTAL);
                pill.setGravity(Gravity.CENTER_VERTICAL);
                pill.setPadding(dp(activity, 12), dp(activity, 7), dp(activity, 14), dp(activity, 7));
                pill.setBackground(pillBg(activity, 0xEC0B101B, RIM_SHEET));
                pill.setElevation(dp(activity, 12));

                View dot = new View(activity);
                GradientDrawable dbg = new GradientDrawable();
                dbg.setShape(GradientDrawable.OVAL);
                dbg.setColor(dotColor != 0 ? dotColor : GOLD);
                dot.setBackground(dbg);
                LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(dp(activity, 7), dp(activity, 7));
                dlp.rightMargin = dp(activity, 8);
                pill.addView(dot, dlp);

                TextView tv = new TextView(activity);
                tv.setText(message);
                tv.setTextColor(TEXT);
                tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.2f);
                tv.setTypeface(Typeface.DEFAULT_BOLD);
                tv.setSingleLine(true);
                pill.addView(tv);

                WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                        WindowManager.LayoutParams.WRAP_CONTENT,
                        WindowManager.LayoutParams.WRAP_CONTENT,
                        WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                        WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                                | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                                | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                        PixelFormat.TRANSLUCENT);
                lp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
                lp.y = dp(activity, 12);
                lp.token = token;
                try {
                    pill.setAlpha(0f);
                    pill.setTranslationY(-dp(activity, 14));
                    wm.addView(pill, lp);
                    activeToastView = pill;
                    activeToastWm = wm;
                    pill.animate().alpha(1f).translationY(0f).setDuration(180).start();
                    final View ref = pill;
                    UI.postDelayed(new Runnable() {
                        @Override public void run() {
                            if (activeToastView == ref) {
                                ref.animate().alpha(0f).translationY(-dp(activity, 10)).setDuration(200)
                                        .withEndAction(new Runnable() {
                                            @Override public void run() {
                                                if (activeToastView == ref) dismissActiveToast();
                                            }
                                        }).start();
                            }
                        }
                    }, 1800L);
                } catch (Throwable ignored) {}
            }
        });
    }

    private static void dismissActiveToast() {
        if (activeToastView != null && activeToastWm != null) {
            try { activeToastWm.removeViewImmediate(activeToastView); } catch (Throwable ignored) {}
        }
        activeToastView = null;
        activeToastWm = null;
    }
}
