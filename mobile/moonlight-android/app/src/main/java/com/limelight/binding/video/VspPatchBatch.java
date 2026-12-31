package com.limelight.binding.video;

import com.limelight.vibe.VibeDesktopUpdate;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.FloatBuffer;

/** One upload phase followed by one draw. Native pixel rectangles only:
 * scaled patches keep the separate, edge-clamped linear sampling path. */
final class VspPatchBatch {
    static final int EDGE = 512;
    private static final int MAX = VibeDesktopUpdate.MAX_RECTS;
    final int[] x = new int[MAX], y = new int[MAX];
    final FloatBuffer vertices = ByteBuffer.allocateDirect(MAX * 6 * 4 * 4)
            .order(ByteOrder.nativeOrder()).asFloatBuffer();

    static int scale(int u, int extent) {
        return (int) (((long) u * extent + 32767) / 65535);
    }

    boolean prepare(VibeDesktopUpdate layout, int width, int height) {
        vertices.clear();
        int col = 0, row = 0, line = 0;
        for (int i = 0; i < layout.count; ++i) {
            int[] r = layout.rects[i];
            int w = r[0], h = r[1];
            if (w > EDGE || h > EDGE || width <= 0 || height <= 0) return false;
            int left = scale(r[2], width), top = scale(r[3], height);
            if (scale(r[4], width) - left != w || scale(r[5], height) - top != h) return false;
            if (col + w > EDGE) {
                row += line;
                line = col = 0;
            }
            if (row + h > EDGE) return false;
            x[i] = col;
            y[i] = row;
            float l = (float) left / width, t = (float) top / height;
            float right = (float) (left + w) / width, bottom = (float) (top + h) / height;
            float u = (float) col / EDGE, v = (float) row / EDGE;
            float u1 = (float) (col + w) / EDGE, v1 = (float) (row + h) / EDGE;
            point(l, t, u, v);
            point(right, t, u1, v);
            point(l, bottom, u, v1);
            point(l, bottom, u, v1);
            point(right, t, u1, v);
            point(right, bottom, u1, v1);
            line = Math.max(line, h);
            col += w;
        }
        vertices.flip();
        return layout.count > 0;
    }

    private void point(float x, float y, float u, float v) {
        vertices.put(x).put(y).put(u).put(v);
    }
}
