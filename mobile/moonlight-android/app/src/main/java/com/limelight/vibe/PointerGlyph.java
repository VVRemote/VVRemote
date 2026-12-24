package com.limelight.vibe;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;

/** Stock pointers anchored at the actual click point in the local display. */
final class PointerGlyph {
    private static final int INK = 0xff101722;
    private static final int WHITE = 0xffffffff;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path hand = new Path();
    private final Path fingers = new Path();
    private final RectF ring = new RectF();
    private int side;

    static boolean supports(int kind) {
        return kind == VibeProtocolConstants.CURSOR_KIND_HAND ||
                kind == VibeProtocolConstants.CURSOR_KIND_IBEAM ||
                kind == VibeProtocolConstants.CURSOR_KIND_CROSSHAIR ||
                kind == VibeProtocolConstants.CURSOR_KIND_WAIT;
    }

    PointerGlyph() {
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

    boolean resize(int pixels) {
        if (side == pixels) return false;
        side = pixels;
        float r = Math.round(side * .25f);
        ring.set(-r, -r, r, r);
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
        int save = canvas.save();
        canvas.translate(Math.round(x), Math.round(y));
        float unit = side / 32f;
        if (kind == VibeProtocolConstants.CURSOR_KIND_HAND) {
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
