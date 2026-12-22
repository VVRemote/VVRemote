package com.limelight.vibe;

/** Bounds-checked, per-session scratch state. Offsets count bytes, excluding padding. */
public final class VibeDesktopUpdate {
    public static final int MAX_RECTS = 16;
    public static final int MAX_MOVES = 8;
    public static final int MAX_PIXELS = 16384;
    // An expanded movement strip including its outer header must fit the
    // existing JNI scratch buffer. Ordinary rectangles retain their old cap.
    public static final int MAX_MOVE_BYTES = 256 * 1024 - 12;
    public final int[][] rects = new int[MAX_RECTS][6];
    public final int[][] moves = new int[MAX_MOVES][8];
    public int count;
    public int moveCount;
    public int pixelOffset;
    boolean detail;

    private static int word(byte[] data, int i) { return (data[i] & 255) | (data[i + 1] & 255) << 8; }

    private static boolean box(byte[] data, int offset, int[] rect, int maxPixels) {
        for (int j = 0; j < 6; ++j) rect[j] = word(data, offset + 2 * j);
        final int w = rect[0], h = rect[1];
        return w > 0 && h > 0 && w <= 4096 && h <= 4096 && w * h <= maxPixels && rect[2] < rect[4]
                && rect[3] < rect[5];
    }

    static boolean single(byte[] data, int length, int[] rect) {
        return length >= 16 && length <= data.length && rect.length >= 6 && box(data, 0, rect, MAX_PIXELS)
                && length == 12 + 4 * rect[0] * rect[1];
    }

    public boolean parse(byte[] data, int length) {
        if (length < 16 || length > 12 + MAX_MOVE_BYTES || length > data.length) return false;
        detail = false;
        moveCount = 0;
        if (word(data, 0) != 0) {
            count = 1;
            pixelOffset = 12;
            return single(data, length, rects[0]);
        }
        count = word(data, 2);
        moveCount = word(data, 4);
        detail = word(data, 6) == 1;
        final int declared = word(data, 8) | (word(data, 10) << 16);
        int limit = moveCount == 0 ? 4 * MAX_PIXELS : MAX_MOVE_BYTES;
        if (length - 12 > limit || (detail && moveCount != 0)) return false;
        if (count > MAX_RECTS || moveCount > MAX_MOVES || count + moveCount == 0 || declared != length - 12
                || word(data, 6) > 1)
            return false;
        pixelOffset = 12 + 12 * count + 16 * moveCount;
        if (pixelOffset > length) return false;
        int size = pixelOffset;
        for (int i = 0; i < count; ++i) {
            if (!box(data, 12 + 12 * i, rects[i], limit / 4)) return false;
            size += rects[i][0] * rects[i][1] * 4;
            if (size > length) return false;
        }
        for (int i = 0; i < moveCount; ++i) {
            final int[] m = moves[i];
            for (int j = 0; j < 8; ++j) m[j] = word(data, 12 + 12 * count + 16 * i + 2 * j);
            for (int j = 0; j < 2; ++j) {
                int from = m[j + 2] - m[j], to = m[j + 6] - m[j + 4];
                if (from <= 0 || to <= 0 || Math.abs(from - to) > 1) return false;
            }
        }
        return size == length;
    }
}
