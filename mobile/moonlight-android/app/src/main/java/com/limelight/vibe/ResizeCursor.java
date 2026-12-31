package com.limelight.vibe;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;

/** Rasterize the vector in final display pixels, independently of HWUI path AA. */
final class ResizeCursor {
    private final Paint ink = new Paint(Paint.FILTER_BITMAP_FLAG);
    private final Bitmap[] images = new Bitmap[4];
    private int[] colors = new int[0];
    private int side;
    private int active;

    static boolean supports(int kind) {
        return kind >= VibeProtocolConstants.CURSOR_KIND_RESIZE_EW
                && kind <= VibeProtocolConstants.CURSOR_KIND_RESIZE_NESW;
    }

    // Same coverage function as resize_arrow.h. Straight edges stay pixel
    // aligned. Only slants receive a subpixel transition on either side.
    private static final class Shape {
        final float tip, shoulder, shaft;

        Shape(float length, float neck, float radius, boolean diagonal) {
            tip = diagonal ? Math.round(length * .70710678f) : length;
            shoulder = diagonal ? Math.round(neck * 1.41421356f) : neck;
            shaft = diagonal ? Math.round(radius * 1.41421356f) : radius;
        }

        private static float edge(float d) {
            // Across a unit square, x +/- y spans exactly [-1, 1] about its center.
            if (d >= 1f) return 1f;
            if (d <= -1f) return 0;
            float t = 1f - Math.abs(d);
            return d < 0 ? .5f * t * t : 1f - .5f * t * t;
        }

        float coverage(float u, float v, float corner, boolean diagonal) {
            if (!diagonal) return u < shoulder ? (v < shaft ? 1f : 0f) : edge(tip - u - v);
            if (corner >= tip) return 0;
            return edge(Math.max(u - shoulder, shaft - v));
        }
    }

    /** Moving the cursor and switching back to a cached direction cost no raster work. */
    boolean resize(int pixels, int kind) {
        int next = Math.max(20, Math.min(256, pixels));
        int slot = kind - VibeProtocolConstants.CURSOR_KIND_RESIZE_EW;
        if (side == next && active == slot) return false;
        if (side != next) {
            java.util.Arrays.fill(images, null);
            side = next;
        }
        active = slot;
        if (images[slot] != null) return true;
        boolean diagonal = slot >= 2;
        float border = Math.max(1, Math.round(side / 40f));
        // For a one-pixel diagonal border, snap the two ramps to v=2 and v=4.
        // This leaves a solid ink sample at v=3 between their AA transitions.
        float stem = diagonal && border == 1 ? 1.5f : Math.max(1, Math.round(side / 36f));
        float head = Math.max(stem + 2 * border + 1, Math.round(side * .15f));
        float length = Math.max(head + 3, Math.round(side * .36f));
        Shape outer = new Shape(length, length - head, stem + border, diagonal);
        Shape inner = new Shape(length - 1.414214f * border, length - head + border, stem, diagonal);
        if (colors.length < side * side) colors = new int[side * side];
        int at = 0;
        for (int y = 0; y < side; ++y) {
            float dy = y - side / 2 + .5f;
            for (int x = 0; x < side; ++x) {
                float dx = x - side / 2 + .5f;
                float u = Math.abs(diagonal ? (slot == 2 ? dx + dy : dx - dy) : slot == 1 ? dy : dx);
                float v = Math.abs(diagonal ? (slot == 2 ? dx - dy : dx + dy) : slot == 1 ? dx : dy);
                float corner = Math.max(Math.abs(dx), Math.abs(dy));
                float alpha = outer.coverage(u, v, corner, diagonal);
                if (alpha <= 0) {
                    colors[at++] = 0;
                    continue;
                }
                float fill = inner.coverage(u, v, corner, diagonal);
                int gray = 16 + Math.round(239 * Math.min(1f, fill / alpha));
                colors[at++] = (Math.round(alpha * 255) << 24) | (gray * 0x010101);
            }
        }
        Bitmap image = Bitmap.createBitmap(colors, side, side, Bitmap.Config.ARGB_8888);
        image.setDensity(Bitmap.DENSITY_NONE);
        images[slot] = image;
        return true;
    }

    void draw(Canvas canvas, int kind, float x, float y) {
        Bitmap image = images[kind - VibeProtocolConstants.CURSOR_KIND_RESIZE_EW];
        if (image != null) canvas.drawBitmap(image, Math.round(x) - side/2, Math.round(y) - side/2, ink);
    }
}
