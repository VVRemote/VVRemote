package com.limelight.vibe;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;

/** Stock pointers anchored at the actual click point in the local display. */
final class PointerGlyph {
    /**
     * Exact premultiplied-alpha box (downscale) / pixel-centered bilinear (upscale) cursor resampler,
     * eliminating non-mipmapped View RenderNode staircase aliasing when {@code videoScale != 1f}.
     */
    static Bitmap resampleCursorBitmap(Bitmap src, int tw, int th) {
        if (src == null || src.isRecycled()) return null;
        int w = src.getWidth(), h = src.getHeight();
        if (w < 1 || h < 1 || tw < 1 || th < 1 || (w == tw && h == th)) return src;
        int[] in = new int[w * h];
        src.getPixels(in, 0, w, 0, 0, w, h);
        int[] out = new int[tw * th];
        int divX = w >= tw ? w : 256;
        int divY = h >= th ? h : 256;
        long divisor = (long) divX * divY;
        int[] colFirst = new int[tw], colLast = new int[tw], colL = new int[tw], colM = new int[tw], colR = new int[tw];
        for (int x = 0; x < tw; ++x) {
            if (w >= tw) {
                int lo = x * w, hi = lo + w, a = lo / tw, b = (hi - 1) / tw;
                colFirst[x] = a; colLast[x] = b;
                colL[x] = Math.min(hi, (a + 1) * tw) - lo; colM[x] = tw; colR[x] = hi - b * tw;
            } else {
                int c = Math.max(0, (2 * x + 1) * w - tw), a = c / (2 * tw);
                if (a >= w - 1) { colFirst[x] = colLast[x] = w - 1; colL[x] = 256; }
                else { int f = ((c % (2 * tw)) * 256 + tw) / (2 * tw); colFirst[x] = a; colLast[x] = a + 1; colL[x] = 256 - f; colR[x] = f; }
            }
        }
        for (int y = 0; y < th; ++y) {
            int rFirst, rLast, rL, rM = 0, rR = 0;
            if (h >= th) {
                int lo = y * h, hi = lo + h, a = lo / th, b = (hi - 1) / th;
                rFirst = a; rLast = b; rL = Math.min(hi, (a + 1) * th) - lo; rM = th; rR = hi - b * th;
            } else {
                int c = Math.max(0, (2 * y + 1) * h - th), a = c / (2 * th);
                if (a >= h - 1) { rFirst = rLast = h - 1; rL = 256; }
                else { int f = ((c % (2 * th)) * 256 + th) / (2 * th); rFirst = a; rLast = a + 1; rL = 256 - f; rR = f; }
            }
            int rowOff = y * tw;
            for (int x = 0; x < tw; ++x) {
                long red = 0, green = 0, blue = 0, alpha = 0;
                int cf = colFirst[x], cl = colLast[x];
                for (int j = rFirst; j <= rLast; ++j) {
                    long wy = (j == rFirst) ? rL : (j == rLast ? rR : rM);
                    int base = j * w;
                    for (int i = cf; i <= cl; ++i) {
                        int px = in[base + i];
                        int pa = (px >>> 24) & 0xFF;
                        if (pa == 0) continue;
                        long wx = (i == cf) ? colL[x] : (i == cl ? colR[x] : colM[x]);
                        long wa = wy * wx * pa;
                        alpha += wa;
                        red += wa * ((px >>> 16) & 0xFF);
                        green += wa * ((px >>> 8) & 0xFF);
                        blue += wa * (px & 0xFF);
                    }
                }
                int da = (int) ((alpha + divisor / 2) / divisor);
                if (da > 0) {
                    int dr = Math.min(255, (int) ((red + alpha / 2) / alpha));
                    int dg = Math.min(255, (int) ((green + alpha / 2) / alpha));
                    int db = Math.min(255, (int) ((blue + alpha / 2) / alpha));
                    out[rowOff + x] = (da << 24) | (dr << 16) | (dg << 8) | db;
                }
            }
        }
        Bitmap res = Bitmap.createBitmap(out, tw, th, Bitmap.Config.ARGB_8888);
        res.setDensity(Bitmap.DENSITY_NONE);
        res.setHasMipMap(true);
        return res;
    }
    private static final int INK = 0xff101722;
    private static final int WHITE = 0xffffffff;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path arrow = new Path();
    private final Path hand = new Path();
    private final Path fingers = new Path();
    private final RectF ring = new RectF();
    private int side;
    private final Bitmap[] shapes = new Bitmap[3];

    static boolean supports(int kind) {
        return kind == VibeProtocolConstants.CURSOR_KIND_ARROW ||
                kind == VibeProtocolConstants.CURSOR_KIND_HAND ||
                kind == VibeProtocolConstants.CURSOR_KIND_IBEAM ||
                kind == VibeProtocolConstants.CURSOR_KIND_CROSSHAIR ||
                kind == VibeProtocolConstants.CURSOR_KIND_WAIT;
    }

    PointerGlyph() {
        // Coordinates share the desktop's 32 px nominal box. The tip is the origin.
        arrow.moveTo(.65f, 1.1f);
        arrow.lineTo(14.35f, 12.35f);
        arrow.lineTo(8.65f, 12.35f);
        arrow.lineTo(12.05f, 20f);
        arrow.lineTo(8.45f, 21.5f);
        arrow.lineTo(5f, 14f);
        arrow.lineTo(.65f, 18.1f);
        arrow.close();
        // A fingertip at the origin is the hotspot. Draw the entire hand as
        // one contour to avoid seams between the fingers and palm.
        hand.moveTo(-2, 11);
        hand.lineTo(-2, 2);
        hand.cubicTo(-2, -.6f, 2, -.6f, 2, 2);
        hand.lineTo(2, 7);
        hand.cubicTo(2.8f, 5.6f, 5.4f, 5.8f, 5.7f, 7.8f);
        hand.cubicTo(7.2f, 6.5f, 9.2f, 7.4f, 9.4f, 9);
        hand.cubicTo(11.6f, 8, 13, 9.5f, 13, 11.3f);
        hand.lineTo(13, 14);
        hand.cubicTo(13, 17.5f, 11, 19, 10.7f, 22);
        hand.lineTo(-.2f, 22);
        hand.cubicTo(-.7f, 19.7f, -5.5f, 15, -6.9f, 12.3f);
        hand.cubicTo(-8.5f, 9.4f, -5.8f, 8.2f, -3.8f, 10.4f);
        hand.lineTo(-2, 12.2f);
        hand.close();
        fingers.moveTo(2, 7); fingers.lineTo(2, 11.6f);
        fingers.moveTo(5.7f, 7.8f); fingers.lineTo(5.7f, 12);
        fingers.moveTo(9.4f, 9); fingers.lineTo(9.4f, 13);
        paint.setStrokeCap(Paint.Cap.ROUND);
        paint.setStrokeJoin(Paint.Join.ROUND);
    }

    private static int slot(int kind) {
        switch (kind) {
            case VibeProtocolConstants.CURSOR_KIND_ARROW: return 0;
            case VibeProtocolConstants.CURSOR_KIND_HAND: return 1;
            case VibeProtocolConstants.CURSOR_KIND_WAIT: return 2;
            default: return -1;
        }
    }

    private int originX(int slot) { return slot == 0 ? 2 : slot == 1 ? side / 3 : side / 2; }
    private int originY(int slot) { return slot == 0 ? 2 : slot == 1 ? side / 8 : side / 2; }

    // Build the vector once at the final pixel size. The software canvas uses
    // coverage AA even on devices with coarse HWUI path multisampling.
    boolean resize(int pixels, int kind) {
        boolean resized = side != pixels;
        if (resized) {
            side = pixels;
            java.util.Arrays.fill(shapes, null);
            float r = Math.round(side * .25f);
            ring.set(-r, -r, r, r);
        }
        int index = slot(kind);
        if (index < 0 || shapes[index] != null) return resized;
        Bitmap image = Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888);
        image.setDensity(Bitmap.DENSITY_NONE);
        render(new Canvas(image), kind, originX(index), originY(index));
        shapes[index] = image;
        return true;
    }

    private void bars(Canvas canvas, boolean caret, int trim, int color) {
        final int span = Math.round(side * (caret ? .31f : .36f));
        int width = Math.max(1, Math.round(side / 32f));
        int lo = -(width / 2), hi = lo + width;
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(color);
        canvas.drawRect(lo-trim, -span-trim, hi+trim, span+trim, paint);
        if (caret) {
            int cap = Math.round(side * .12f);
            canvas.drawRect(-cap-trim, -span-trim, cap+trim, -span+width+trim, paint);
            canvas.drawRect(-cap-trim, span-width-trim, cap+trim, span+trim, paint);
        } else {
            canvas.drawRect(-span-trim, lo-trim, span+trim, hi+trim, paint);
        }
    }

    void draw(Canvas canvas, int kind, float x, float y) {
        int index = slot(kind);
        if (index >= 0 && shapes[index] != null) {
            canvas.drawBitmap(shapes[index], Math.round(x) - originX(index),
                    Math.round(y) - originY(index), null);
            return;
        }
        render(canvas, kind, x, y);
    }

    private void render(Canvas canvas, int kind, float x, float y) {
        int save = canvas.save();
        canvas.translate(Math.round(x), Math.round(y));
        float unit = side / 32f;
        if (kind == VibeProtocolConstants.CURSOR_KIND_ARROW) {
            canvas.scale(unit, unit);
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(WHITE);
            canvas.drawPath(arrow, paint);
            paint.setStyle(Paint.Style.STROKE);
            paint.setColor(INK);
            paint.setStrokeWidth(Math.max(1.3f, 1f / unit));
            canvas.drawPath(arrow, paint);
        } else if (kind == VibeProtocolConstants.CURSOR_KIND_HAND) {
            canvas.scale(unit, unit);
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(WHITE);
            canvas.drawPath(hand, paint);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(Math.max(1.35f, 1f / unit));
            paint.setColor(INK);
            canvas.drawPath(hand, paint);
            paint.setStrokeWidth(Math.max(1f, .85f / unit));
            canvas.drawPath(fingers, paint);
        } else if (kind == VibeProtocolConstants.CURSOR_KIND_WAIT) {
            paint.setStyle(Paint.Style.STROKE);
            paint.setColor(WHITE);
            paint.setStrokeWidth(5 * unit);
            canvas.drawOval(ring, paint);
            paint.setColor(0xff115aaf);
            paint.setStrokeWidth(3 * unit);
            canvas.drawOval(ring, paint);
            paint.setColor(0xff52cbff);
            canvas.drawArc(ring, -150, 96, false, paint);
        } else {
            final boolean caret = kind == VibeProtocolConstants.CURSOR_KIND_IBEAM;
            bars(canvas, caret, Math.max(1, Math.round(side / 56f)), WHITE);
            bars(canvas, caret, 0, INK);
        }
        canvas.restoreToCount(save);
    }
}
