package com.limelight.vibe;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;

/** Two opaque, pixel-aligned silhouettes. Dimensions mirror resize_arrow.h. */
final class ResizeCursor {
    private final Paint ink = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path outline = new Path();
    private final Path core = new Path();
    private int side;
    private boolean diagonal;

    static boolean supports(int kind) {
        return kind >= VibeProtocolConstants.CURSOR_KIND_RESIZE_EW
                && kind <= VibeProtocolConstants.CURSOR_KIND_RESIZE_NESW;
    }

    /** Rebuild only on a DPI or zoom change. Pointer movement only translates the view. */
    boolean resize(int pixels, int kind) {
        int next = Math.max(20, Math.min(512, pixels));
        boolean angled = kind == VibeProtocolConstants.CURSOR_KIND_RESIZE_NWSE
                || kind == VibeProtocolConstants.CURSOR_KIND_RESIZE_NESW;
        if (next == side && angled == diagonal) return false;
        side = next;
        diagonal = angled;
        int border = Math.max(1, Math.round(side / 40f));
        float stem = Math.max(angled ? 1.5f : 1f, Math.round(side / 36f));
        float head = Math.max(stem + 2 * border + 1, Math.round(side * .15f));
        float length = Math.max(head + 3, Math.round(side * .36f));
        build(outline, length, length - head, stem + border);
        build(core, length - 1.414214f * border, length - head + border, stem);
        return true;
    }

    private static void build(Path path, float tip, float shoulder, float shaft) {
        float wing = tip - shoulder;
        path.rewind();
        path.moveTo(-tip, 0);
        path.lineTo(-shoulder, -wing);
        path.lineTo(-shoulder, -shaft);
        path.lineTo(shoulder, -shaft);
        path.lineTo(shoulder, -wing);
        path.lineTo(tip, 0);
        path.lineTo(shoulder, wing);
        path.lineTo(shoulder, shaft);
        path.lineTo(-shoulder, shaft);
        path.lineTo(-shoulder, wing);
        path.close();
    }

    void draw(Canvas canvas, int kind, float x, float y) {
        int saved = canvas.save();
        canvas.translate(Math.round(x), Math.round(y));
        switch (kind) {
            case VibeProtocolConstants.CURSOR_KIND_RESIZE_NS: canvas.rotate(90); break;
            case VibeProtocolConstants.CURSOR_KIND_RESIZE_NWSE: canvas.rotate(45); break;
            case VibeProtocolConstants.CURSOR_KIND_RESIZE_NESW: canvas.rotate(-45); break;
        }
        ink.setColor(0xff101010);
        canvas.drawPath(outline, ink);
        ink.setColor(0xffffffff);
        canvas.drawPath(core, ink);
        canvas.restoreToCount(saved);
    }
}
