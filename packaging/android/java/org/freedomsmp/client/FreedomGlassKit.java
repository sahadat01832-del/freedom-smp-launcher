package org.freedomsmp.client;

import android.app.Activity;
import android.app.Dialog;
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
import android.view.MotionEvent;
import android.view.View;
import android.view.animation.DecelerateInterpolator;
import android.view.animation.OvershootInterpolator;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.TextView;

/**
 * FreedomGlassKit — Freedom Midnight Design System (v2.9.2).
 * Professional, calm dark mobile UI that matches the PC launcher theme:
 * - Deep obsidian surfaces (#05080F / #0B1220 / #0F1724) with soft teal hairlines
 * - Aurora teal primary accent (#2DD4BF / #5EEAD4), emerald live, coral danger
 * - Clear typography and comfortable 30–36dp touch targets
 * - Touch press animations, fade/slide reveal helpers and clean dark sheets
 * - Minimalist ☰ circular menu orb and animated top-center toast pill
 */
public final class FreedomGlassKit {
    // Calm Flat-Dark Palette
    public static final int SHEET_BG = 0xF20B1220;
    public static final int RAIL_BG = 0xFF080D16;
    public static final int CARD_BG = 0xFF0F1724;
    public static final int CARD_SEL_BG = 0xFF172A3C;
    public static final int INPUT_BG = 0xFF060A12;
    public static final int SEG_BG = 0xFF080D16;

    public static final int RIM_SHEET = 0x26FFFFFF;
    public static final int RIM_SUBTLE = 0x18FFFFFF;
    public static final int RIM_ACTIVE = 0xCC2DD4BF;

    // Disciplined Accent Colors
    public static final int GOLD = 0xFF2DD4BF;
    public static final int GOLD_BRIGHT = 0xFF5EEAD4;
    public static final int ICE = 0xFF60A5FA;
    public static final int EMERALD = 0xFF34D399;
    public static final int CORAL = 0xFFF87171;
    public static final int TEXT = 0xFFF8FAFC;
    public static final int TEXT_SEC = 0xFF94A3B8;
    public static final int DARK_INK = 0xFF03110F;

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
                GradientDrawable.Orientation.LEFT_RIGHT,
                new int[]{GOLD_BRIGHT, GOLD});
        d.setShape(GradientDrawable.RECTANGLE);
        d.setCornerRadius(dp(ctx, radiusDp));
        return d;
    }

    /** Smooth fade + rise reveal for cards, sheets and lists. */
    public static void animateIn(View v) {
        if (v == null) return;
        Context ctx = v.getContext();
        v.animate().cancel();
        v.setAlpha(0f);
        v.setTranslationY(dp(ctx, 12));
        v.animate()
                .alpha(1f)
                .translationY(0f)
                .setDuration(230)
                .setInterpolator(new DecelerateInterpolator())
                .start();
    }

    /** Staggered reveal for a small group of child cards (first rows only keeps it light). */
    public static void staggerIn(ViewGroup parent, int maxChildren) {
        if (parent == null) return;
        int n = Math.min(parent.getChildCount(), Math.max(0, maxChildren));
        for (int i = 0; i < n; i++) {
            final View child = parent.getChildAt(i);
            if (child == null) continue;
            child.animate().cancel();
            child.setAlpha(0f);
            child.setTranslationY(dp(child.getContext(), 10));
            child.animate()
                    .alpha(1f)
                    .translationY(0f)
                    .setStartDelay(i * 35L)
                    .setDuration(220)
                    .setInterpolator(new DecelerateInterpolator())
                    .start();
        }
    }

    /** Tactile press animation; returns false so the normal click listener still fires. */
    public static void attachPressAnim(final View v) {
        if (v == null) return;
        v.setOnTouchListener(new View.OnTouchListener() {
            @Override public boolean onTouch(View view, MotionEvent ev) {
                int a = ev.getActionMasked();
                if (a == MotionEvent.ACTION_DOWN) {
                    view.animate().cancel();
                    view.animate().scaleX(0.955f).scaleY(0.955f).setDuration(70).start();
                } else if (a == MotionEvent.ACTION_UP || a == MotionEvent.ACTION_CANCEL) {
                    view.animate().cancel();
                    view.animate().scaleX(1f).scaleY(1f).setDuration(170)
                            .setInterpolator(new OvershootInterpolator(1.8f)).start();
                }
                return false;
            }
        });
    }

    public static GradientDrawable sheetBg(Context ctx) {
        return roundRect(ctx, SHEET_BG, RIM_SHEET, 1f, 16f);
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
        return roundRect(ctx, SEG_BG, RIM_SUBTLE, 0.8f, 10f);
    }

    public static boolean isLight(int color) {
        int r = (color >> 16) & 0xFF;
        int g = (color >> 8) & 0xFF;
        int b = color & 0xFF;
        return (r * 299 + g * 587 + b * 114) / 1000 > 140;
    }

    public static Button makeButton(Context ctx, String label, int accentOrFill, View.OnClickListener click) {
        Button b = new Button(ctx);
        b.setAllCaps(false);
        b.setText(label);
        b.setSingleLine(true);
        b.setMinHeight(0);
        b.setMinimumHeight(dp(ctx, 36));
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setTypeface(Typeface.DEFAULT_BOLD);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.2f);
        b.setLetterSpacing(0.015f);
        b.setPadding(dp(ctx, 13), dp(ctx, 7), dp(ctx, 13), dp(ctx, 7));
        b.setStateListAnimator(null);
        b.setElevation(0f);

        boolean darkSurface = accentOrFill == 0 || (!isLight(accentOrFill) && ((accentOrFill >> 16 & 0xFF) + (accentOrFill >> 8 & 0xFF) + (accentOrFill & 0xFF)) < 210);
        if (accentOrFill == GOLD || accentOrFill == GOLD_BRIGHT) {
            b.setBackground(goldGradient(ctx, 11f));
            b.setTextColor(DARK_INK);
        } else if (darkSurface) {
            b.setBackground(roundRect(ctx, 0xFF162235, RIM_SUBTLE, 0.9f, 11f));
            b.setTextColor(TEXT);
        } else {
            b.setBackground(roundRect(ctx, accentOrFill, 0, 0f, 11f));
            b.setTextColor(isLight(accentOrFill) ? DARK_INK : TEXT);
        }
        attachPressAnim(b);
        if (click != null) b.setOnClickListener(click);
        return b;
    }

    public static Button makeSmallButton(Context ctx, String label, int accentOrFill, View.OnClickListener click) {
        Button b = makeButton(ctx, label, accentOrFill, click);
        b.setMinimumHeight(dp(ctx, 30));
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.2f);
        b.setPadding(dp(ctx, 10), dp(ctx, 5.5f), dp(ctx, 10), dp(ctx, 5.5f));
        return b;
    }

    /** Clean segmented control bar. */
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
            tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.2f);
            tv.setTypeface(Typeface.DEFAULT_BOLD);
            tv.setPadding(dp(ctx, 8), dp(ctx, 6), dp(ctx, 8), dp(ctx, 6));
            tv.setTextColor(sel ? DARK_INK : TEXT_SEC);
            if (sel) {
                tv.setBackground(goldGradient(ctx, 9f));
            }
            attachPressAnim(tv);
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

    /** Clean quick-action tile for Home tab (clear short label, subtle icon tint). */
    public static TextView makeActionTile(
            Context ctx, StarkHudKit.Icon icon, String label, int tintColor, boolean active, View.OnClickListener click) {
        TextView tv = new TextView(ctx);
        tv.setText(label);
        tv.setGravity(Gravity.CENTER);
        tv.setSingleLine(true);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.8f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setPadding(dp(ctx, 6), dp(ctx, 8), dp(ctx, 6), dp(ctx, 8));
        tv.setTextColor(active ? TEXT : TEXT_SEC);
        int bg = active ? CARD_SEL_BG : CARD_BG;
        int stroke = active ? tintColor : RIM_SUBTLE;
        tv.setBackground(roundRect(ctx, bg, stroke, active ? 1.1f : 0.8f, 11f));
        if (icon != null) {
            StarkHudKit.StarkIconDrawable d = new StarkHudKit.StarkIconDrawable(icon, tintColor);
            int sz = dp(ctx, 16);
            d.setBounds(0, 0, sz, sz);
            tv.setCompoundDrawables(null, d, null, null);
            tv.setCompoundDrawablePadding(dp(ctx, 4));
        }
        attachPressAnim(tv);
        if (click != null) tv.setOnClickListener(click);
        return tv;
    }

    public static LinearLayout makeCard(Context ctx, boolean selected) {
        LinearLayout card = new LinearLayout(ctx);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(ctx, 10), dp(ctx, 9), dp(ctx, 10), dp(ctx, 9));
        card.setBackground(cardBg(ctx, selected));
        return card;
    }

    public static TextView makeSectionLabel(Context ctx, String label) {
        TextView tv = new TextView(ctx);
        tv.setText(label);
        tv.setTextColor(TEXT_SEC);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setLetterSpacing(0.04f);
        tv.setPadding(dp(ctx, 2), dp(ctx, 7), dp(ctx, 2), dp(ctx, 4));
        return tv;
    }

    /** Clean rounded SeekBar with circular thumb. */
    public static void styleSeekBar(SeekBar sb, int accentColor) {
        Context ctx = sb.getContext();
        GradientDrawable bgTrack = roundRect(ctx, 0xFF1E2A3D, 0, 0f, 999f);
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
        thumb.setStroke(dp(ctx, 2.2f), accentColor);
        thumb.setSize(dp(ctx, 16), dp(ctx, 16));
        sb.setThumb(thumb);
        sb.setSplitTrack(false);
        sb.setPadding(dp(ctx, 8), dp(ctx, 5), dp(ctx, 8), dp(ctx, 5));
        sb.setMinimumHeight(dp(ctx, 24));
    }

    /** Create a clean dark modal dialog (replaces ugly stock Android gray AlertDialogs). */
    public static Dialog showDarkDialog(
            final Activity activity,
            String title,
            View body,
            String primaryLabel,
            final View.OnClickListener onPrimary,
            String secondaryLabel) {
        final Dialog d = new Dialog(activity);
        d.requestWindowFeature(Window.FEATURE_NO_TITLE);
        LinearLayout root = new LinearLayout(activity);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(activity, 16), dp(activity, 14), dp(activity, 16), dp(activity, 12));
        root.setBackground(sheetBg(activity));

        if (title != null && !title.isEmpty()) {
            TextView tv = new TextView(activity);
            tv.setText(title);
            tv.setTextColor(TEXT);
            tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
            tv.setTypeface(Typeface.DEFAULT_BOLD);
            tv.setPadding(0, 0, 0, dp(activity, 10));
            root.addView(tv);
        }

        if (body != null) {
            root.addView(body, new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        }

        LinearLayout actions = new LinearLayout(activity);
        actions.setOrientation(LinearLayout.HORIZONTAL);
        actions.setGravity(Gravity.END | Gravity.CENTER_VERTICAL);
        actions.setPadding(0, dp(activity, 12), 0, 0);

        Button cancelBtn = makeSmallButton(
                activity,
                secondaryLabel != null ? secondaryLabel : "Close",
                0xFF162235,
                new View.OnClickListener() {
                    @Override public void onClick(View v) { d.dismiss(); }
                });
        actions.addView(cancelBtn);

        if (primaryLabel != null && !primaryLabel.isEmpty()) {
            Button okBtn = makeSmallButton(activity, primaryLabel, GOLD, new View.OnClickListener() {
                @Override public void onClick(View v) {
                    if (onPrimary != null) onPrimary.onClick(v);
                    d.dismiss();
                }
            });
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            lp.leftMargin = dp(activity, 8);
            actions.addView(okBtn, lp);
        }
        root.addView(actions);

        d.setContentView(root);
        Window w = d.getWindow();
        if (w != null) {
            w.setBackgroundDrawableResource(android.R.color.transparent);
            int sw = activity.getResources().getDisplayMetrics().widthPixels;
            w.setLayout(Math.min(dp(activity, 380), (int) (sw * 0.86f)), ViewGroup.LayoutParams.WRAP_CONTENT);
            w.addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
            w.setDimAmount(0.55f);
        }
        d.show();
        return d;
    }

    public interface ItemClick {
        void onPick(int index);
    }

    /** Clean dark selectable list dialog (replaces AlertDialog.setItems). */
    public static Dialog showDarkItemsDialog(
            Activity activity, String title, String[] items, final ItemClick onPick) {
        ScrollView sv = new ScrollView(activity);
        LinearLayout list = new LinearLayout(activity);
        list.setOrientation(LinearLayout.VERTICAL);
        final Dialog[] ref = new Dialog[1];
        for (int i = 0; i < items.length; i++) {
            final int idx = i;
            TextView row = new TextView(activity);
            row.setText(items[i]);
            row.setTextColor(TEXT);
            row.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.2f);
            row.setPadding(dp(activity, 12), dp(activity, 9), dp(activity, 12), dp(activity, 9));
            row.setBackground(cardBg(activity, false));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            if (i > 0) lp.topMargin = dp(activity, 5);
            attachPressAnim(row);
            row.setOnClickListener(new View.OnClickListener() {
                @Override public void onClick(View v) {
                    if (ref[0] != null) ref[0].dismiss();
                    if (onPick != null) onPick.onPick(idx);
                }
            });
            list.addView(row, lp);
        }
        sv.addView(list);
        LinearLayout wrap = new LinearLayout(activity);
        wrap.setOrientation(LinearLayout.VERTICAL);
        int maxH = Math.min(dp(activity, 240), (int) (activity.getResources().getDisplayMetrics().heightPixels * 0.56f));
        wrap.addView(sv, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        if (items.length > 5) {
            wrap.getChildAt(0).setLayoutParams(new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, maxH));
        }
        ref[0] = showDarkDialog(activity, title, wrap, null, null, "Close");
        return ref[0];
    }

    /** Clean translucent circular ☰ Menu button (replaces heavy neon F orb). */
    public static final class SleekOrbDrawable extends Drawable {
        private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
        private int ringColor = 0x44FFFFFF;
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

            // Soft status glow behind the frosted circle
            p.setStyle(Paint.Style.FILL);
            p.setColor((ringColor & 0x00FFFFFF) | 0x26000000);
            c.drawCircle(cx, cy, r * 1.04f, p);

            // Calm frosted dark circle
            p.setColor(0xE60B1220);
            c.drawCircle(cx, cy, r, p);

            // Subtle crisp ring
            p.setStyle(Paint.Style.STROKE);
            p.setStrokeWidth(Math.max(1.6f, r * 0.08f));
            p.setColor(ringColor);
            c.drawCircle(cx, cy, r * 0.94f, p);

            // Minimal centered ☰ menu icon (3 clean rounded bars)
            p.setStyle(Paint.Style.FILL);
            p.setColor(TEXT);
            float halfW = r * 0.40f;
            float barH = Math.max(1.8f, r * 0.12f);
            float gap = r * 0.27f;
            c.drawRoundRect(cx - halfW, cy - gap - barH * 0.5f, cx + halfW, cy - gap + barH * 0.5f, barH, barH, p);
            c.drawRoundRect(cx - halfW, cy - barH * 0.5f, cx + halfW, cy + barH * 0.5f, barH, barH, p);
            c.drawRoundRect(cx - halfW, cy + gap - barH * 0.5f, cx + halfW, cy + gap + barH * 0.5f, barH, barH, p);

            if (dotColor != 0) {
                float dx = cx + r * 0.66f;
                float dy = cy + r * 0.66f;
                float dr = r * 0.22f;
                p.setColor(0xFF0B1220);
                c.drawCircle(dx, dy, dr * 1.4f, p);
                p.setColor(dotColor);
                c.drawCircle(dx, dy, dr, p);
            }
        }

        @Override public void setAlpha(int alpha) { p.setAlpha(alpha); invalidateSelf(); }
        @Override public void setColorFilter(ColorFilter cf) { p.setColorFilter(cf); invalidateSelf(); }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    }

    /** Clean top-center floating notification pill. */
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
                pill.setBackground(pillBg(activity, 0xEE0B1220, RIM_ACTIVE));
                pill.setElevation(dp(activity, 10));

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
                tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.6f);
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
                lp.y = dp(activity, 14);
                lp.token = token;
                try {
                    pill.setAlpha(0f);
                    pill.setTranslationY(-dp(activity, 12));
                    pill.setScaleX(0.94f);
                    pill.setScaleY(0.94f);
                    wm.addView(pill, lp);
                    activeToastView = pill;
                    activeToastWm = wm;
                    pill.animate().alpha(1f).translationY(0f).scaleX(1f).scaleY(1f)
                            .setDuration(180).setInterpolator(new OvershootInterpolator(1.2f)).start();
                    final View ref = pill;
                    UI.postDelayed(new Runnable() {
                        @Override public void run() {
                            if (activeToastView == ref) {
                                ref.animate().alpha(0f).translationY(-dp(activity, 8)).setDuration(180)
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

    /** Force-removes the floating toast so an activity can finish without leaking a window. */
    public static void dismissToastNow() {
        UI.post(new Runnable() {
            @Override public void run() { dismissActiveToast(); }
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
