package org.freedomsmp.client;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ColorFilter;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.ClipDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.LayerDrawable;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;

/**
 * Lightweight, zero-allocation pure-vector HUD & Command Hub visual kit for
 * Freedom SMP Launcher (Freedom Edition).
 *
 * Uses pure Canvas/Path drawables (no heavy blur, no bitmap caches, no stock
 * Android boxes) so it renders razor-sharp on both 720p and 1080p screens with
 * zero FPS drop.
 */
public final class StarkHudKit {
    // Exact Freedom Edition Tactical Palette
    public static final int COL_BG = 0xE6070910;
    public static final int COL_BG_SOLID = 0xFF070910;
    public static final int COL_PANEL = 0xEE0E1422;
    public static final int COL_PANEL_ALT = 0xF0141D30;
    public static final int COL_PANEL_SEL = 0xF218253E;
    public static final int COL_BORDER = 0xFF23324D;
    public static final int COL_GOLD = 0xFFF59E0B;
    public static final int COL_GOLD_BRIGHT = 0xFFFBBF24;
    public static final int COL_CRIMSON = 0xFFDC2626;
    public static final int COL_ROSE = 0xFFF43F5E;
    public static final int COL_CYAN = 0xFF38BDF8;
    public static final int COL_EMERALD = 0xFF10B981;
    public static final int COL_ORANGE = 0xFFEA580C;
    public static final int COL_TEXT = 0xFFF8FAFC;
    public static final int COL_MUTED = 0xFF94A3B8;
    public static final int COL_DARK_TEXT = 0xFF070910;

    public enum Icon {
        PLAY, SHOP, MIC, MIC_OFF, MAP, SKIN, BOLT,
        EYE, EYE_OFF, CLOSE, CONTROLS, TPA, TEAM,
        REFRESH, HOME, STAR, PIN, BACK, LOCK, GLOBE,
        SPEAKER, SPEAKER_OFF, UPLOAD, CHECK, WARN,
        SHIELD, CROSSHAIR, SWORD, WRENCH, PLUS, MINUS,
        MENU, LAYERS, CUBE
    }

    private StarkHudKit() {}

    public static int dp(Context ctx, float v) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, v, ctx.getResources().getDisplayMetrics()));
    }

    public static int withAlpha(int color, int alpha) {
        return (color & 0x00FFFFFF) | ((Math.max(0, Math.min(255, alpha))) << 24);
    }

    // -------------------------------------------------------------------------
    // 1. 45-degree Chamfered Obsidian Armor Panel
    // -------------------------------------------------------------------------
    public static final class ChamferDrawable extends Drawable {
        private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint tickPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint accentPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path path = new Path();
        private float cutPx;
        private int fillColor;
        private int strokeColor;
        private float strokePx;
        private int tickColor;
        private boolean topDualAccent;
        private int leftStripColor;
        private float leftStripPx;

        public ChamferDrawable(
                int fillColor,
                int strokeColor,
                float strokePx,
                float cutPx,
                int tickColor,
                boolean topDualAccent) {
            this.fillColor = fillColor;
            this.strokeColor = strokeColor;
            this.strokePx = strokePx;
            this.cutPx = cutPx;
            this.tickColor = tickColor;
            this.topDualAccent = topDualAccent;

            fillPaint.setStyle(Paint.Style.FILL);
            fillPaint.setColor(fillColor);
            strokePaint.setStyle(Paint.Style.STROKE);
            strokePaint.setColor(strokeColor);
            strokePaint.setStrokeWidth(Math.max(1f, strokePx));
            tickPaint.setStyle(Paint.Style.STROKE);
            tickPaint.setColor(tickColor);
            tickPaint.setStrokeWidth(Math.max(1.5f, strokePx * 1.4f));
            accentPaint.setStyle(Paint.Style.FILL);
        }

        public ChamferDrawable setLeftStrip(int color, float widthPx) {
            this.leftStripColor = color;
            this.leftStripPx = widthPx;
            invalidateSelf();
            return this;
        }

        public ChamferDrawable setColors(int fill, int stroke, int tick) {
            this.fillColor = fill;
            this.strokeColor = stroke;
            this.tickColor = tick;
            fillPaint.setColor(fill);
            strokePaint.setColor(stroke);
            tickPaint.setColor(tick);
            invalidateSelf();
            return this;
        }

        public int getFillColor() { return fillColor; }
        public int getStrokeColor() { return strokeColor; }

        @Override
        protected void onBoundsChange(Rect b) {
            super.onBoundsChange(b);
            rebuildPath(b);
        }

        private void rebuildPath(Rect b) {
            float half = strokePx * 0.5f;
            float l = b.left + half;
            float t = b.top + half;
            float r = b.right - half;
            float bt = b.bottom - half;
            float w = Math.max(0f, r - l);
            float h = Math.max(0f, bt - t);
            float c = Math.max(0f, Math.min(cutPx, Math.min(w, h) * 0.35f));

            path.reset();
            path.moveTo(l + c, t);
            path.lineTo(r - c, t);
            path.lineTo(r, t + c);
            path.lineTo(r, bt - c);
            path.lineTo(r - c, bt);
            path.lineTo(l + c, bt);
            path.lineTo(l, bt - c);
            path.lineTo(l, t + c);
            path.close();
        }

        @Override
        public void draw(Canvas canvas) {
            Rect b = getBounds();
            if (b.isEmpty()) return;
            if (path.isEmpty()) rebuildPath(b);

            canvas.drawPath(path, fillPaint);

            // Optional Crimson + Gold dual top rim for Command Hub / cards
            if (topDualAccent && b.width() > 20) {
                float c = Math.min(cutPx, Math.min(b.width(), b.height()) * 0.35f);
                float barL = b.left + c;
                float barR = b.right - c;
                float mid = barL + (barR - barL) * 0.62f;
                accentPaint.setColor(COL_GOLD);
                canvas.drawRect(barL, b.top + strokePx, mid, b.top + strokePx + Math.max(1.5f, strokePx * 1.1f), accentPaint);
                accentPaint.setColor(COL_CRIMSON);
                canvas.drawRect(mid, b.top + strokePx, barR, b.top + strokePx + Math.max(1.5f, strokePx * 1.1f), accentPaint);
            }

            // Optional glowing left edge strip for active tab/card
            if (leftStripColor != 0 && leftStripPx > 0f) {
                float c = Math.min(cutPx, Math.min(b.width(), b.height()) * 0.35f);
                accentPaint.setColor(leftStripColor);
                canvas.drawRect(b.left + strokePx, b.top + c + 1f,
                        b.left + strokePx + leftStripPx, b.bottom - c - 1f, accentPaint);
            }

            canvas.drawPath(path, strokePaint);

            // Corner diagonal armor ticks
            if ((tickColor >>> 24) > 0 && cutPx >= 3f) {
                float half = strokePx * 0.5f;
                float l = b.left + half;
                float t = b.top + half;
                float r = b.right - half;
                float bt = b.bottom - half;
                float c = Math.max(0f, Math.min(cutPx, Math.min(r - l, bt - t) * 0.35f));
                float ext = Math.min(c * 1.4f, 10f);
                // Top-left tick
                canvas.drawLine(l, t + c, l + c, t, tickPaint);
                canvas.drawLine(l + c, t, l + c + ext, t, tickPaint);
                // Bottom-right tick
                canvas.drawLine(r, bt - c, r - c, bt, tickPaint);
                canvas.drawLine(r - c, bt, r - c - ext, bt, tickPaint);
            }
        }

        @Override public void setAlpha(int alpha) {
            fillPaint.setAlpha(alpha);
            strokePaint.setAlpha(alpha);
            tickPaint.setAlpha(alpha);
            invalidateSelf();
        }
        @Override public void setColorFilter(ColorFilter cf) {
            fillPaint.setColorFilter(cf);
            strokePaint.setColorFilter(cf);
            tickPaint.setColorFilter(cf);
            invalidateSelf();
        }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    }

    // -------------------------------------------------------------------------
    // 2. Glowing Arc-Reactor Orb Drawable (top-right Floating Dock anchor)
    // -------------------------------------------------------------------------
    public static final class ArcReactorOrbDrawable extends Drawable {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path triPath = new Path();
        private final RectF arcRect = new RectF();
        private int ringColor = COL_CYAN;
        private int accentColor = COL_GOLD;
        private int statusDotColor = 0; // 0 = hidden
        private boolean alertPulse = false;

        public void setState(int ringColor, int accentColor, int statusDotColor, boolean alertPulse) {
            if (this.ringColor == ringColor && this.accentColor == accentColor
                    && this.statusDotColor == statusDotColor && this.alertPulse == alertPulse) {
                return;
            }
            this.ringColor = ringColor;
            this.accentColor = accentColor;
            this.statusDotColor = statusDotColor;
            this.alertPulse = alertPulse;
            invalidateSelf();
        }

        @Override
        public void draw(Canvas canvas) {
            Rect b = getBounds();
            if (b.isEmpty()) return;
            float cx = b.exactCenterX();
            float cy = b.exactCenterY();
            float radius = Math.min(b.width(), b.height()) * 0.48f;

            // Soft outer halo (zero blur filter)
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(withAlpha(ringColor, alertPulse ? 95 : 52));
            canvas.drawCircle(cx, cy, radius, paint);

            // Dark obsidian housing
            paint.setColor(0xF0070B14);
            canvas.drawCircle(cx, cy, radius * 0.86f, paint);

            // Metallic gold outer bezel
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(Math.max(1.8f, radius * 0.085f));
            paint.setColor(alertPulse ? COL_GOLD_BRIGHT : accentColor);
            canvas.drawCircle(cx, cy, radius * 0.84f, paint);

            // Segmented arc-cyan reactor ring (6 precision ticks)
            float innerR = radius * 0.64f;
            arcRect.set(cx - innerR, cy - innerR, cx + innerR, cy + innerR);
            paint.setStrokeWidth(Math.max(2f, radius * 0.11f));
            paint.setColor(ringColor);
            for (int i = 0; i < 6; i++) {
                canvas.drawArc(arcRect, i * 60f - 18f, 36f, false, paint);
            }

            // Inner glowing cyan core halo
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(withAlpha(ringColor, 72));
            canvas.drawCircle(cx, cy, radius * 0.48f, paint);

            // Inverted Stark-style triangular reactor core
            float tr = radius * 0.36f;
            triPath.reset();
            triPath.moveTo(cx - tr * 0.92f, cy - tr * 0.56f);
            triPath.lineTo(cx + tr * 0.92f, cy - tr * 0.56f);
            triPath.lineTo(cx, cy + tr * 0.98f);
            triPath.close();
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(Math.max(1.6f, radius * 0.07f));
            paint.setColor(0xFFE0F7FF);
            canvas.drawPath(triPath, paint);
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(withAlpha(ringColor, 200));
            canvas.drawPath(triPath, paint);

            // Crisp bright core dot
            paint.setColor(0xFFFFFFFF);
            canvas.drawCircle(cx, cy - tr * 0.05f, radius * 0.11f, paint);

            // Live mic/status dot (bottom-right)
            if (statusDotColor != 0) {
                float dx = cx + radius * 0.64f;
                float dy = cy + radius * 0.64f;
                float dr = radius * 0.22f;
                paint.setColor(0xFF070910);
                canvas.drawCircle(dx, dy, dr * 1.32f, paint);
                paint.setColor(statusDotColor);
                canvas.drawCircle(dx, dy, dr, paint);
            }
        }

        @Override public void setAlpha(int alpha) { paint.setAlpha(alpha); invalidateSelf(); }
        @Override public void setColorFilter(ColorFilter cf) { paint.setColorFilter(cf); invalidateSelf(); }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    }

    // -------------------------------------------------------------------------
    // 3. Crisp Vector Icons (zero OS emoji reliance)
    // -------------------------------------------------------------------------
    public static final class StarkIconDrawable extends Drawable {
        private final Icon icon;
        private int color;
        private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path path = new Path();
        private final RectF rf = new RectF();

        public StarkIconDrawable(Icon icon, int color) {
            this.icon = icon;
            this.color = color;
            p.setColor(color);
            p.setStrokeCap(Paint.Cap.ROUND);
            p.setStrokeJoin(Paint.Join.ROUND);
        }

        public void setColor(int color) {
            this.color = color;
            p.setColor(color);
            invalidateSelf();
        }

        @Override
        public void draw(Canvas c) {
            Rect b = getBounds();
            if (b.isEmpty()) return;
            float s = Math.min(b.width(), b.height());
            float cx = b.exactCenterX();
            float cy = b.exactCenterY();
            float r = s * 0.36f;
            float sw = Math.max(1.6f, s * 0.085f);
            p.setColor(color);
            p.setStrokeWidth(sw);
            p.setStyle(Paint.Style.STROKE);
            path.reset();

            switch (icon) {
                case PLAY:
                    path.moveTo(cx - r * 0.55f, cy - r * 0.8f);
                    path.lineTo(cx + r * 0.85f, cy);
                    path.lineTo(cx - r * 0.55f, cy + r * 0.8f);
                    path.close();
                    p.setStyle(Paint.Style.FILL);
                    c.drawPath(path, p);
                    break;
                case HOME:
                    path.moveTo(cx - r, cy - r * 0.05f);
                    path.lineTo(cx, cy - r * 0.9f);
                    path.lineTo(cx + r, cy - r * 0.05f);
                    c.drawPath(path, p);
                    path.reset();
                    path.moveTo(cx - r * 0.7f, cy - r * 0.1f);
                    path.lineTo(cx - r * 0.7f, cy + r * 0.8f);
                    path.lineTo(cx + r * 0.7f, cy + r * 0.8f);
                    path.lineTo(cx + r * 0.7f, cy - r * 0.1f);
                    c.drawPath(path, p);
                    break;
                case SHOP:
                    path.moveTo(cx - r, cy - r * 0.65f);
                    path.lineTo(cx - r * 0.6f, cy - r * 0.65f);
                    path.lineTo(cx - r * 0.35f, cy + r * 0.35f);
                    path.lineTo(cx + r * 0.75f, cy + r * 0.35f);
                    path.lineTo(cx + r * 0.95f, cy - r * 0.35f);
                    path.lineTo(cx - r * 0.52f, cy - r * 0.35f);
                    c.drawPath(path, p);
                    p.setStyle(Paint.Style.FILL);
                    c.drawCircle(cx - r * 0.25f, cy + r * 0.72f, sw * 0.95f, p);
                    c.drawCircle(cx + r * 0.62f, cy + r * 0.72f, sw * 0.95f, p);
                    break;
                case MIC:
                case MIC_OFF:
                    rf.set(cx - r * 0.36f, cy - r * 0.92f, cx + r * 0.36f, cy + r * 0.15f);
                    c.drawRoundRect(rf, r * 0.36f, r * 0.36f, p);
                    rf.set(cx - r * 0.68f, cy - r * 0.35f, cx + r * 0.68f, cy + r * 0.45f);
                    c.drawArc(rf, 0, 180, false, p);
                    c.drawLine(cx, cy + r * 0.45f, cx, cy + r * 0.88f, p);
                    c.drawLine(cx - r * 0.4f, cy + r * 0.88f, cx + r * 0.4f, cy + r * 0.88f, p);
                    if (icon == Icon.MIC_OFF) {
                        c.drawLine(cx - r * 0.85f, cy - r * 0.85f, cx + r * 0.85f, cy + r * 0.85f, p);
                    }
                    break;
                case MAP:
                    path.moveTo(cx - r * 0.9f, cy - r * 0.55f);
                    path.lineTo(cx - r * 0.3f, cy - r * 0.8f);
                    path.lineTo(cx + r * 0.3f, cy - r * 0.55f);
                    path.lineTo(cx + r * 0.9f, cy - r * 0.8f);
                    path.lineTo(cx + r * 0.9f, cy + r * 0.55f);
                    path.lineTo(cx + r * 0.3f, cy + r * 0.8f);
                    path.lineTo(cx - r * 0.3f, cy + r * 0.55f);
                    path.lineTo(cx - r * 0.9f, cy + r * 0.8f);
                    path.close();
                    c.drawPath(path, p);
                    c.drawLine(cx - r * 0.3f, cy - r * 0.8f, cx - r * 0.3f, cy + r * 0.55f, p);
                    c.drawLine(cx + r * 0.3f, cy - r * 0.55f, cx + r * 0.3f, cy + r * 0.8f, p);
                    break;
                case SKIN:
                    c.drawCircle(cx, cy - r * 0.42f, r * 0.38f, p);
                    rf.set(cx - r * 0.78f, cy + r * 0.1f, cx + r * 0.78f, cy + r * 1.15f);
                    c.drawArc(rf, 195, 150, false, p);
                    break;
                case BOLT:
                    path.moveTo(cx + r * 0.18f, cy - r * 0.95f);
                    path.lineTo(cx - r * 0.65f, cy + r * 0.08f);
                    path.lineTo(cx + r * 0.04f, cy + r * 0.08f);
                    path.lineTo(cx - r * 0.18f, cy + r * 0.95f);
                    path.lineTo(cx + r * 0.65f, cy - r * 0.08f);
                    path.lineTo(cx - r * 0.04f, cy - r * 0.08f);
                    path.close();
                    p.setStyle(Paint.Style.FILL);
                    c.drawPath(path, p);
                    break;
                case EYE:
                case EYE_OFF:
                    path.moveTo(cx - r, cy);
                    path.quadTo(cx, cy - r * 0.85f, cx + r, cy);
                    path.quadTo(cx, cy + r * 0.85f, cx - r, cy);
                    c.drawPath(path, p);
                    c.drawCircle(cx, cy, r * 0.28f, p);
                    if (icon == Icon.EYE_OFF) {
                        c.drawLine(cx - r * 0.85f, cy - r * 0.75f, cx + r * 0.85f, cy + r * 0.75f, p);
                    }
                    break;
                case CLOSE:
                    c.drawLine(cx - r * 0.7f, cy - r * 0.7f, cx + r * 0.7f, cy + r * 0.7f, p);
                    c.drawLine(cx + r * 0.7f, cy - r * 0.7f, cx - r * 0.7f, cy + r * 0.7f, p);
                    break;
                case CONTROLS:
                    rf.set(cx - r * 0.95f, cy - r * 0.5f, cx + r * 0.95f, cy + r * 0.55f);
                    c.drawRoundRect(rf, r * 0.45f, r * 0.45f, p);
                    c.drawLine(cx - r * 0.55f, cy + r * 0.02f, cx - r * 0.15f, cy + r * 0.02f, p);
                    c.drawLine(cx - r * 0.35f, cy - r * 0.18f, cx - r * 0.35f, cy + r * 0.22f, p);
                    p.setStyle(Paint.Style.FILL);
                    c.drawCircle(cx + r * 0.32f, cy - r * 0.1f, sw * 0.7f, p);
                    c.drawCircle(cx + r * 0.55f, cy + r * 0.12f, sw * 0.7f, p);
                    break;
                case TPA:
                    c.drawCircle(cx, cy, r * 0.78f, p);
                    c.drawLine(cx, cy - r * 0.45f, cx, cy + r * 0.45f, p);
                    c.drawLine(cx - r * 0.45f, cy, cx + r * 0.45f, cy, p);
                    break;
                case TEAM:
                    c.drawCircle(cx - r * 0.32f, cy - r * 0.35f, r * 0.3f, p);
                    c.drawCircle(cx + r * 0.42f, cy - r * 0.28f, r * 0.24f, p);
                    rf.set(cx - r * 0.92f, cy + r * 0.12f, cx + r * 0.3f, cy + r * 1.0f);
                    c.drawArc(rf, 195, 150, false, p);
                    rf.set(cx + r * 0.08f, cy + r * 0.16f, cx + r * 0.96f, cy + r * 0.92f);
                    c.drawArc(rf, 220, 120, false, p);
                    break;
                case REFRESH:
                    rf.set(cx - r * 0.78f, cy - r * 0.78f, cx + r * 0.78f, cy + r * 0.78f);
                    c.drawArc(rf, -40, 290, false, p);
                    c.drawLine(cx + r * 0.52f, cy - r * 0.85f, cx + r * 0.62f, cy - r * 0.35f, p);
                    c.drawLine(cx + r * 0.15f, cy - r * 0.42f, cx + r * 0.62f, cy - r * 0.35f, p);
                    break;
                case CHECK:
                    path.moveTo(cx - r * 0.75f, cy + r * 0.05f);
                    path.lineTo(cx - r * 0.2f, cy + r * 0.65f);
                    path.lineTo(cx + r * 0.82f, cy - r * 0.58f);
                    c.drawPath(path, p);
                    break;
                case MENU:
                    c.drawLine(cx - r * 0.75f, cy - r * 0.5f, cx + r * 0.75f, cy - r * 0.5f, p);
                    c.drawLine(cx - r * 0.75f, cy, cx + r * 0.75f, cy, p);
                    c.drawLine(cx - r * 0.75f, cy + r * 0.5f, cx + r * 0.75f, cy + r * 0.5f, p);
                    break;
                case SPEAKER:
                case SPEAKER_OFF:
                    path.moveTo(cx - r * 0.78f, cy - r * 0.28f);
                    path.lineTo(cx - r * 0.35f, cy - r * 0.28f);
                    path.lineTo(cx + r * 0.12f, cy - r * 0.72f);
                    path.lineTo(cx + r * 0.12f, cy + r * 0.72f);
                    path.lineTo(cx - r * 0.35f, cy + r * 0.28f);
                    path.lineTo(cx - r * 0.78f, cy + r * 0.28f);
                    path.close();
                    c.drawPath(path, p);
                    if (icon == Icon.SPEAKER) {
                        rf.set(cx + r * 0.1f, cy - r * 0.45f, cx + r * 0.75f, cy + r * 0.45f);
                        c.drawArc(rf, -50, 100, false, p);
                    } else {
                        c.drawLine(cx + r * 0.35f, cy - r * 0.32f, cx + r * 0.85f, cy + r * 0.32f, p);
                        c.drawLine(cx + r * 0.85f, cy - r * 0.32f, cx + r * 0.35f, cy + r * 0.32f, p);
                    }
                    break;
                case UPLOAD:
                    c.drawLine(cx, cy + r * 0.35f, cx, cy - r * 0.75f, p);
                    c.drawLine(cx - r * 0.45f, cy - r * 0.3f, cx, cy - r * 0.78f, p);
                    c.drawLine(cx + r * 0.45f, cy - r * 0.3f, cx, cy - r * 0.78f, p);
                    path.moveTo(cx - r * 0.82f, cy + r * 0.35f);
                    path.lineTo(cx - r * 0.82f, cy + r * 0.8f);
                    path.lineTo(cx + r * 0.82f, cy + r * 0.8f);
                    path.lineTo(cx + r * 0.82f, cy + r * 0.35f);
                    c.drawPath(path, p);
                    break;
                case SHIELD:
                    path.moveTo(cx, cy - r * 0.9f);
                    path.lineTo(cx + r * 0.78f, cy - r * 0.55f);
                    path.lineTo(cx + r * 0.65f, cy + r * 0.2f);
                    path.lineTo(cx, cy + r * 0.9f);
                    path.lineTo(cx - r * 0.65f, cy + r * 0.2f);
                    path.lineTo(cx - r * 0.78f, cy - r * 0.55f);
                    path.close();
                    c.drawPath(path, p);
                    break;
                case CUBE:
                    path.moveTo(cx, cy - r * 0.88f);
                    path.lineTo(cx + r * 0.82f, cy - r * 0.4f);
                    path.lineTo(cx + r * 0.82f, cy + r * 0.4f);
                    path.lineTo(cx, cy + r * 0.88f);
                    path.lineTo(cx - r * 0.82f, cy + r * 0.4f);
                    path.lineTo(cx - r * 0.82f, cy - r * 0.4f);
                    path.close();
                    c.drawPath(path, p);
                    c.drawLine(cx, cy, cx, cy + r * 0.88f, p);
                    c.drawLine(cx, cy, cx + r * 0.82f, cy - r * 0.4f, p);
                    c.drawLine(cx, cy, cx - r * 0.82f, cy - r * 0.4f, p);
                    break;
                default:
                    c.drawCircle(cx, cy, r * 0.55f, p);
                    break;
            }
        }

        @Override public void setAlpha(int alpha) { p.setAlpha(alpha); invalidateSelf(); }
        @Override public void setColorFilter(ColorFilter cf) { p.setColorFilter(cf); invalidateSelf(); }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    }

    // -------------------------------------------------------------------------
    // 4. Zero-Allocation Segmented Green -> Gold -> Crimson Mic Input Meter
    // -------------------------------------------------------------------------
    public static final class SegmentedMeterView extends View {
        private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
        private int levelPct = 0;
        private int segments = 18;

        public SegmentedMeterView(Context ctx) {
            super(ctx);
            p.setStyle(Paint.Style.FILL);
        }

        public void setLevel(int pct) {
            int clamped = Math.max(0, Math.min(100, pct));
            if (clamped == this.levelPct) return;
            this.levelPct = clamped;
            invalidate();
        }

        @Override
        protected void onDraw(Canvas canvas) {
            int w = getWidth();
            int h = getHeight();
            if (w <= 0 || h <= 0) return;
            float gap = Math.max(2f, w * 0.012f);
            float segW = (w - gap * (segments - 1)) / (float) segments;
            int lit = Math.round((levelPct / 100f) * segments);
            for (int i = 0; i < segments; i++) {
                float x0 = i * (segW + gap);
                if (i < lit) {
                    float frac = i / (float) Math.max(1, segments - 1);
                    if (frac < 0.62f) p.setColor(COL_EMERALD);
                    else if (frac < 0.84f) p.setColor(COL_GOLD);
                    else p.setColor(COL_CRIMSON);
                } else {
                    p.setColor(0xFF1A2538);
                }
                canvas.drawRect(x0, 0f, x0 + segW, h, p);
            }
        }
    }

    // -------------------------------------------------------------------------
    // 5. Custom Cyan/Gold SeekBar styling (zero stock Android look)
    // -------------------------------------------------------------------------
    public static void styleSeekBar(SeekBar sb, int accentColor) {
        Context ctx = sb.getContext();
        int trackH = Math.max(3, dp(ctx, 4));
        ChamferDrawable bgTrack = new ChamferDrawable(0xFF1A2538, 0xFF2B3D5C, dp(ctx, 0.8f), dp(ctx, 1.5f), 0, false);
        ChamferDrawable fillTrack = new ChamferDrawable(accentColor, withAlpha(accentColor, 200), 0, dp(ctx, 1.5f), 0, false);
        LayerDrawable ld = new LayerDrawable(new Drawable[]{
                bgTrack,
                new ClipDrawable(fillTrack, Gravity.START, ClipDrawable.HORIZONTAL)
        });
        ld.setId(0, android.R.id.background);
        ld.setId(1, android.R.id.progress);
        sb.setProgressDrawable(ld);
        sb.setThumb(new DiamondThumbDrawable(accentColor, dp(ctx, 14)));
        sb.setSplitTrack(false);
        sb.setPadding(dp(ctx, 8), dp(ctx, 3), dp(ctx, 8), dp(ctx, 3));
        sb.setMinimumHeight(trackH + dp(ctx, 18));
    }

    private static final class DiamondThumbDrawable extends Drawable {
        private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path path = new Path();
        private final int color;
        private final int size;

        DiamondThumbDrawable(int color, int size) {
            this.color = color;
            this.size = size;
        }

        @Override public int getIntrinsicWidth() { return size; }
        @Override public int getIntrinsicHeight() { return size; }

        @Override
        public void draw(Canvas c) {
            Rect b = getBounds();
            float cx = b.exactCenterX();
            float cy = b.exactCenterY();
            float r = Math.min(b.width(), b.height()) * 0.44f;
            path.reset();
            path.moveTo(cx, cy - r);
            path.lineTo(cx + r, cy);
            path.lineTo(cx, cy + r);
            path.lineTo(cx - r, cy);
            path.close();
            p.setStyle(Paint.Style.FILL);
            p.setColor(0xFF070910);
            c.drawPath(path, p);
            p.setStyle(Paint.Style.STROKE);
            p.setStrokeWidth(Math.max(1.8f, r * 0.3f));
            p.setColor(color);
            c.drawPath(path, p);
            p.setStyle(Paint.Style.FILL);
            p.setColor(Color.WHITE);
            c.drawCircle(cx, cy, r * 0.25f, p);
        }

        @Override public void setAlpha(int alpha) { p.setAlpha(alpha); }
        @Override public void setColorFilter(ColorFilter cf) { p.setColorFilter(cf); }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    }

    // -------------------------------------------------------------------------
    // 6. Reusable Armor Widget Factories
    // -------------------------------------------------------------------------
    public static ChamferDrawable panelBg(Context ctx, int fillColor, int borderColor, float cutDp, boolean topAccent) {
        return new ChamferDrawable(
                fillColor,
                borderColor,
                Math.max(1f, dp(ctx, 1)),
                dp(ctx, cutDp),
                withAlpha(borderColor, 220),
                topAccent);
    }

    public static ChamferDrawable pillBg(Context ctx, int fillColor, int borderColor, float cutDp) {
        return new ChamferDrawable(
                fillColor,
                borderColor,
                Math.max(1f, dp(ctx, 1)),
                dp(ctx, cutDp),
                withAlpha(borderColor, 180),
                false);
    }

    public static boolean isLightColor(int color) {
        int r = (color >> 16) & 0xFF;
        int g = (color >> 8) & 0xFF;
        int b = color & 0xFF;
        return (r * 299 + g * 587 + b * 114) / 1000 > 140;
    }

    public static Button makeArmorBtn(Context ctx, String text, int accentOrBg, View.OnClickListener click) {
        Button b = new Button(ctx);
        b.setAllCaps(false);
        b.setText(text);
        boolean solidAccent = isLightColor(accentOrBg)
                || accentOrBg == COL_CRIMSON || accentOrBg == COL_ORANGE || accentOrBg == COL_ROSE;
        int fill = solidAccent ? accentOrBg : COL_PANEL;
        int stroke = solidAccent ? withAlpha(0xFFFFFFFF, 90) : COL_BORDER;
        int textCol = isLightColor(fill) ? COL_DARK_TEXT : COL_TEXT;
        b.setTextColor(textCol);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.8f);
        b.setTypeface(Typeface.DEFAULT_BOLD);
        b.setMinHeight(0);
        b.setMinimumHeight(0);
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setSingleLine(true);
        b.setPadding(dp(ctx, 7), dp(ctx, 5), dp(ctx, 7), dp(ctx, 5));
        b.setBackground(pillBg(ctx, fill, stroke, 5f));
        b.setOnClickListener(click);
        return b;
    }

    public static Button makeArmorSmallBtn(Context ctx, String text, int accentOrBg, View.OnClickListener click) {
        Button b = makeArmorBtn(ctx, text, accentOrBg, click);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.8f);
        b.setPadding(dp(ctx, 6), dp(ctx, 3.5f), dp(ctx, 6), dp(ctx, 3.5f));
        return b;
    }

    public static void setIconLabel(TextView tv, Icon icon, int iconColor, int sizeDp, int padDp) {
        StarkIconDrawable d = new StarkIconDrawable(icon, iconColor);
        int sz = dp(tv.getContext(), sizeDp);
        d.setBounds(0, 0, sz, sz);
        tv.setCompoundDrawables(d, null, null, null);
        tv.setCompoundDrawablePadding(dp(tv.getContext(), padDp));
    }

    public static LinearLayout makeArmorCard(Context ctx, int borderColor, boolean topAccent) {
        LinearLayout card = new LinearLayout(ctx);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(ctx, 7), dp(ctx, 6), dp(ctx, 7), dp(ctx, 6));
        card.setBackground(panelBg(ctx, COL_PANEL, borderColor, 6f, topAccent));
        return card;
    }

    public static TextView makeSectionHeader(Context ctx, String title, int color) {
        TextView tv = new TextView(ctx);
        tv.setText(title);
        tv.setTextColor(color);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.8f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setLetterSpacing(0.08f);
        tv.setPadding(dp(ctx, 2), dp(ctx, 5), 0, dp(ctx, 2));
        return tv;
    }
}
