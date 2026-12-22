package com.limelight.binding.video;

/** Pixel-edge mapping shared with the host, tessellated only on a size change. */
public final class VspFixedCenter {
    static final int SEGMENTS = 64;
    static final int POINTS = 2 * SEGMENTS + 2;
    private VspFixedCenter() {}

    static int margin(int logical) { return ((logical * 3 + 20) / 40) * 4; }
    public static int coded(int logical) { return logical - margin(logical); }

    static double expand(int logical, double p) {
        double m = margin(logical), width = coded(logical);
        if (p >= m * .5 && p <= width - m * .5) return p + m * .5;
        boolean first = p < m * .5;
        double k = 2 * (first ? p : width - p) / m;
        double x = m * k * (1.25 - .25 * k * k);
        return first ? x : logical - x;
    }

    static float[] line(int logical) {
        float[] points = new float[2 * POINTS];
        for (int i = 0; i < POINTS; ++i) {
            double edge = (double) Math.min(i, POINTS - 1 - i) * margin(logical) / (2 * SEGMENTS);
            double t = i <= SEGMENTS ? edge : coded(logical) - edge;
            points[2 * i] = (float) (expand(logical, t) / logical);
            points[2 * i + 1] = (float) (t / coded(logical));
        }
        return points;
    }

    static float[] mesh(int width, int height) {
        float[] x = line(width), y = line(height);
        // Degenerate end vertices join rows into a single triangle strip.
        float[] vertices = new float[4 * ((POINTS - 1) * 2 * POINTS + 2 * (POINTS - 2))];
        int at = 0;
        for (int row = 0; row < POINTS - 1; ++row) {
            if (row > 0) at = vertex(vertices, at, x, y, 0, row);
            for (int col = 0; col < POINTS; ++col) {
                at = vertex(vertices, at, x, y, col, row);
                at = vertex(vertices, at, x, y, col, row + 1);
            }
            if (row + 2 < POINTS) at = vertex(vertices, at, x, y, POINTS - 1, row + 1);
        }
        return vertices;
    }

    private static int vertex(float[] out, int at, float[] x, float[] y, int col, int row) {
        out[at++] = x[2 * col];
        out[at++] = y[2 * row];
        out[at++] = x[2 * col + 1];
        out[at++] = y[2 * row + 1];
        return at;
    }
}
