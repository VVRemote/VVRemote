package com.limelight;

import android.os.Build;
import android.view.Display;
import android.view.Surface;

/** Chooses a display cadence without changing the video stream or panel geometry. */
public final class StreamDisplayRate {
    private final int width, height, currentModeId, target;
    private final boolean nextOnly;
    private float hz;
    private int modeId;

    StreamDisplayRate(int width, int height, int currentModeId, float streamFps, boolean allowReduction) {
        this.width = width;
        this.height = height;
        this.currentModeId = currentModeId;
        this.target = Math.round(streamFps);
        this.nextOnly = allowReduction && target > 0;
    }

    // Compare nominal tiers so 60.000004 is not the next tier above 60.
    // If no tier exceeds the stream rate, keep the fastest available one.
    void consider(int w, int h, int id, float candidate) {
        if (w != width || h != height || !valid(candidate)) return;
        boolean replace = candidate > hz;
        if (nextOnly) {
            int tier = Math.round(candidate), best = Math.round(hz);
            if (best > target && tier != best) replace = tier > target && tier < best;
        }
        if (replace || (candidate == hz && id == currentModeId)) {
            hz = candidate;
            modeId = id;
        }
    }

    float hz() { return hz; }
    int modeId() { return modeId; }

    private static boolean valid(float rate) {
        return rate > 0 && rate < Float.POSITIVE_INFINITY;
    }

    @SuppressWarnings("deprecation")
    static StreamDisplayRate select(Display display, float fps, boolean allowReduction) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            StreamDisplayRate rate = new StreamDisplayRate(0, 0, 0, fps, allowReduction);
            for (float hz : display.getSupportedRefreshRates()) rate.consider(0, 0, 0, hz);
            if (!valid(rate.hz)) rate.consider(0, 0, 0, display.getRefreshRate());
            return rate;
        }
        Display.Mode current = display.getMode();
        int w = current.getPhysicalWidth(), h = current.getPhysicalHeight();
        StreamDisplayRate rate = new StreamDisplayRate(w, h, current.getModeId(), fps, allowReduction);
        rate.consider(w, h, current.getModeId(), current.getRefreshRate());
        for (Display.Mode mode : display.getSupportedModes()) {
            rate.consider(mode.getPhysicalWidth(), mode.getPhysicalHeight(), mode.getModeId(), mode.getRefreshRate());
        }
        if (Build.VERSION.SDK_INT >= 36 && display.hasArrSupport()) {
            // ARR can present several rates in one mode. Pinning a mode ID
            // overrides the window rate preference, so vote in Hz instead.
            for (float hz : display.getSupportedRefreshRates()) {
                rate.consider(w, h, 0, hz);
            }
            rate.modeId = 0;
        }
        return rate;
    }

    /** One immutable request shared by the activity, direct decoder and GL output. */
    public static final class Request {
        public static final Request NONE = new Request(0, false);
        private final float hz;
        private final boolean allowModeSwitch;

        Request(float hz, boolean allowModeSwitch) {
            this.hz = hz;
            this.allowModeSwitch = allowModeSwitch;
        }

        public void apply(Surface surface) {
            request(surface, hz, allowModeSwitch);
        }
    }

    private static void request(Surface surface, float hz, boolean allowModeSwitch) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R || !valid(hz) || surface == null) return;
        try {
            if (!surface.isValid()) return;
            // The interactive output can change at any cadence up to this rate.
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                surface.setFrameRate(hz, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT,
                        allowModeSwitch ? Surface.CHANGE_FRAME_RATE_ALWAYS : Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS);
            } else {
                surface.setFrameRate(hz, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT);
            }
        } catch (RuntimeException ignored) {
            // Surface destruction can race a foreground notification.
        }
    }
}
