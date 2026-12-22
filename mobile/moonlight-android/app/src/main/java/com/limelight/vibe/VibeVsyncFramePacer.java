package com.limelight.vibe;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.Choreographer;
import android.view.Display;
import android.view.WindowManager;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.util.List;
import java.util.function.Consumer;

/**
 * Monotonic LTPO-aware VSync Presentation Timestamp Pacer driving
 * {@link android.media.MediaCodec#releaseOutputBuffer(int, long)}
 * ({@code AMediaCodec_releaseOutputBufferAtTime}).
 *
 * <ul>
 *   <li>Supports dynamic LTPO panels from {@code 1 Hz} ({@code 1,000,000,000 ns}) up to
 *       {@code 240 Hz} ({@code 4,166,667 ns}) via {@link DisplayManager.DisplayListener}
 *       bound to the dynamically resolved target {@link Display#getDisplayId()}.</li>
 *   <li>Guarantees strict monotonic timestamp progression
 *       ({@code scheduledNs >= lastScheduledPresentNs + MIN_STEP_NS}) even across abrupt
 *       {@code 24 Hz -> 120 Hz} LTPO ramp-ups where {@code maxLeadCeilingNs} shrinks below
 *       a prior 24 Hz burst timestamp.</li>
 *   <li>Enforces {@link #BURST_DROP_OLDEST_THRESHOLD} ({@code 4+} frames) Drop-Oldest queue
 *       shedding so burst network jitter never accumulates multi-frame display lag.</li>
 * </ul>
 */
public final class VibeVsyncFramePacer implements Choreographer.FrameCallback {

    public static final float MIN_SUPPORTED_REFRESH_HZ = 1.0f;
    public static final float MAX_SUPPORTED_REFRESH_HZ = 240.0f;

    public static final long DEFAULT_60HZ_PERIOD_NS = 16_666_667L;
    public static final long MIN_VALID_PERIOD_NS = 4_166_666L;     // 240 Hz upper LTPO bound
    public static final long MAX_VALID_PERIOD_NS = 1_000_000_000L; // 1 Hz lower LTPO bound
    public static final long MIN_STEP_NS = 500_000L;               // 0.5 ms strict monotonic step
    public static final int MAX_LEAD_VSYNC_PERIODS = 2;
    public static final int BURST_DROP_OLDEST_THRESHOLD = 4;

    private static final String EXTRA_DISPLAY_ID = "DisplayID";

    private volatile long vsyncPeriodNs;
    private long lastScheduledPresentNs = 0L;
    private long pacedBurstFramesCount = 0L;
    private long zeroWaitDirectFramesCount = 0L;
    private long droppedBurstFramesCount = 0L;

    @Nullable
    private DisplayManager attachedDisplayManager;
    @Nullable
    private DisplayManager.DisplayListener displayListener;
    private int observedDisplayId = Display.DEFAULT_DISPLAY;

    public VibeVsyncFramePacer(long initialVsyncPeriodNs) {
        this.vsyncPeriodNs = clampPeriodNs(initialVsyncPeriodNs);
    }

    @NonNull
    public static VibeVsyncFramePacer fromContext(@NonNull Context context, int fallbackFpsX100) {
        return fromContext(context, resolveContextDisplayId(context), fallbackFpsX100);
    }

    @NonNull
    public static VibeVsyncFramePacer fromContext(
            @NonNull Context context,
            int targetDisplayId,
            int fallbackFpsX100
    ) {
        float refreshHz = queryDisplayRefreshRateHz(context, targetDisplayId);
        long initialPeriodNs = refreshHz > 0f
                ? periodNsFromRefreshRateHz(refreshHz)
                : periodNsFromFpsX100(fallbackFpsX100);
        VibeVsyncFramePacer pacer = new VibeVsyncFramePacer(initialPeriodNs);
        pacer.attachDisplayListener(context, targetDisplayId);
        return pacer;
    }

    @SuppressWarnings("deprecation")
    public static int resolveContextDisplayId(@NonNull Context context) {
        try {
            DisplayManager dm = (DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE);
            if (context instanceof Activity) {
                Activity activity = (Activity) context;
                Intent intent = activity.getIntent();
                if (intent != null && intent.hasExtra(EXTRA_DISPLAY_ID) && dm != null) {
                    int requestedId = intent.getIntExtra(EXTRA_DISPLAY_ID, Display.DEFAULT_DISPLAY);
                    Display target = dm.getDisplay(requestedId);
                    if (target != null) {
                        return target.getDisplayId();
                    }
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                try {
                    Display ctxDisplay = context.getDisplay();
                    if (ctxDisplay != null) {
                        return ctxDisplay.getDisplayId();
                    }
                } catch (Throwable ignored) {
                }
            }
            WindowManager wm = (context instanceof Activity)
                    ? ((Activity) context).getWindowManager()
                    : (WindowManager) context.getSystemService(Context.WINDOW_SERVICE);
            if (wm != null) {
                Display defaultDisplay = wm.getDefaultDisplay();
                if (defaultDisplay != null) {
                    return defaultDisplay.getDisplayId();
                }
            }
            if (dm != null) {
                Display[] displays = dm.getDisplays();
                if (displays != null && displays.length > 0 && displays[0] != null) {
                    return displays[0].getDisplayId();
                }
            }
        } catch (Throwable ignored) {
        }
        return Display.DEFAULT_DISPLAY;
    }

    @SuppressWarnings("deprecation")
    private static float queryDisplayRefreshRateHz(@NonNull Context context, int preferredDisplayId) {
        try {
            DisplayManager dm = (DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE);
            if (dm != null) {
                Display d = dm.getDisplay(preferredDisplayId);
                if (d != null) {
                    return d.getRefreshRate();
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                try {
                    Display ctxDisplay = context.getDisplay();
                    if (ctxDisplay != null) {
                        return ctxDisplay.getRefreshRate();
                    }
                } catch (Throwable ignored) {
                }
            }
            WindowManager wm = (WindowManager) context.getSystemService(Context.WINDOW_SERVICE);
            if (wm != null) {
                Display display = wm.getDefaultDisplay();
                if (display != null) {
                    return display.getRefreshRate();
                }
            }
        } catch (Throwable ignored) {
        }
        return 0f;
    }

    public static long periodNsFromRefreshRateHz(float refreshHz) {
        if (Float.isNaN(refreshHz) || Float.isInfinite(refreshHz) || refreshHz <= 0f) {
            return DEFAULT_60HZ_PERIOD_NS;
        }
        float clampedHz = Math.max(MIN_SUPPORTED_REFRESH_HZ, Math.min(MAX_SUPPORTED_REFRESH_HZ, refreshHz));
        return clampPeriodNs(Math.round(1_000_000_000.0 / clampedHz));
    }

    public static long periodNsFromFpsX100(int fpsX100) {
        if (fpsX100 <= 0) {
            return DEFAULT_60HZ_PERIOD_NS;
        }
        int minX100 = Math.round(MIN_SUPPORTED_REFRESH_HZ * 100f);
        int maxX100 = Math.round(MAX_SUPPORTED_REFRESH_HZ * 100f);
        if (fpsX100 < minX100 || fpsX100 > maxX100) {
            return DEFAULT_60HZ_PERIOD_NS;
        }
        return clampPeriodNs(Math.round(100_000_000_000.0 / fpsX100));
    }

    private static long clampPeriodNs(long candidateNs) {
        if (candidateNs < MIN_VALID_PERIOD_NS || candidateNs > MAX_VALID_PERIOD_NS) {
            return DEFAULT_60HZ_PERIOD_NS;
        }
        return candidateNs;
    }

    public synchronized void attachDisplayListener(@NonNull Context context, int displayId) {
        release();
        this.observedDisplayId = displayId;
        try {
            final Context appCtx = context.getApplicationContext();
            final DisplayManager dm = (DisplayManager) appCtx.getSystemService(Context.DISPLAY_SERVICE);
            if (dm == null) {
                return;
            }
            DisplayManager.DisplayListener listener = new DisplayManager.DisplayListener() {
                @Override
                public void onDisplayAdded(int id) {
                }

                @Override
                public void onDisplayRemoved(int id) {
                }

                @Override
                public void onDisplayChanged(int id) {
                    if (id != observedDisplayId) {
                        return;
                    }
                    Display d = dm.getDisplay(id);
                    if (d != null) {
                        updateDisplayRefreshRateHz(d.getRefreshRate());
                    }
                }
            };
            if (Build.VERSION.SDK_INT >= 36) {
                // ARR can change the presentation interval without switching mode IDs.
                dm.registerDisplayListener(appCtx.getMainExecutor(),
                        DisplayManager.EVENT_TYPE_DISPLAY_CHANGED | DisplayManager.EVENT_TYPE_DISPLAY_REFRESH_RATE,
                        listener);
            } else {
                dm.registerDisplayListener(listener, new Handler(Looper.getMainLooper()));
            }
            this.attachedDisplayManager = dm;
            this.displayListener = listener;
            // The window vote can take effect between our first read and registration.
            Display current = dm.getDisplay(displayId);
            if (current != null) updateDisplayRefreshRateHz(current.getRefreshRate());
        } catch (Throwable ignored) {
        }
    }

    public synchronized int getObservedDisplayId() {
        return observedDisplayId;
    }

    public synchronized boolean isDisplayListenerAttached() {
        return attachedDisplayManager != null && displayListener != null;
    }

    public synchronized void release() {
        if (attachedDisplayManager != null && displayListener != null) {
            try {
                attachedDisplayManager.unregisterDisplayListener(displayListener);
            } catch (Throwable ignored) {
            }
        }
        attachedDisplayManager = null;
        displayListener = null;
    }

    public synchronized void updateDisplayRefreshRateHz(float refreshHz) {
        this.vsyncPeriodNs = periodNsFromRefreshRateHz(refreshHz);
    }

    public long getVsyncPeriodNs() {
        return vsyncPeriodNs;
    }

    public synchronized void reset() {
        lastScheduledPresentNs = 0L;
    }

    @Override
    public void doFrame(long frameTimeNanos) {
        // Choreographer callback hook kept lightweight for VSync alignment compatibility
    }

    /**
     * Drops oldest frames in {@code readyBatch} whenever {@code readyBatch.size() >= 4}
     * ({@link #BURST_DROP_OLDEST_THRESHOLD}) so at most {@code 3} recent frames remain to be paced.
     *
     * @return number of oldest frames dropped from the head of {@code readyBatch}
     */
    public synchronized <T> int dropOldestFromBurstIfNeeded(
            @NonNull List<T> readyBatch,
            @Nullable Consumer<T> dropReleaseAction
    ) {
        int size = readyBatch.size();
        if (size < BURST_DROP_OLDEST_THRESHOLD) {
            return 0;
        }
        int dropped = 0;
        while (readyBatch.size() >= BURST_DROP_OLDEST_THRESHOLD) {
            T oldest = readyBatch.remove(0);
            dropped++;
            if (dropReleaseAction != null) {
                dropReleaseAction.accept(oldest);
            }
        }
        droppedBurstFramesCount += dropped;
        return dropped;
    }

    public synchronized void recordDroppedBurstFrames(int count) {
        if (count > 0) {
            droppedBurstFramesCount += count;
        }
    }

    /**
     * Computes a strictly monotonic ({@code scheduledNs >= lastScheduledPresentNs + MIN_STEP_NS})
     * {@code System.nanoTime()}-domain presentation timestamp for
     * {@link android.media.MediaCodec#releaseOutputBuffer(int, long)}.
     */
    public long computeReleaseTimestampNs(long nowMonoNs) {
        return computeReleaseTimestampNs(nowMonoNs, false);
    }

    /** Tight scheduling allows direct release sooner and reserves at most
     * one future refresh interval. A prior surface timestamp cannot be undone. */
    public synchronized long computeReleaseTimestampNs(long nowMonoNs, boolean tight) {
        final long period = this.vsyncPeriodNs;
        final long collisionClearanceNs = tight ? period / 2L : (period * 3L) / 4L;
        final long minMonotonicNs = lastScheduledPresentNs > 0L
                ? (lastScheduledPresentNs + MIN_STEP_NS)
                : Long.MIN_VALUE;

        if (lastScheduledPresentNs == 0L || nowMonoNs >= lastScheduledPresentNs + collisionClearanceNs) {
            long scheduledNs = Math.max(nowMonoNs, minMonotonicNs);
            lastScheduledPresentNs = scheduledNs;
            zeroWaitDirectFramesCount++;
            return scheduledNs;
        }

        long scheduledNs = lastScheduledPresentNs + period;
        final long maxLeadCeilingNs = nowMonoNs + period * (tight ? 1 : MAX_LEAD_VSYNC_PERIODS);
        if (scheduledNs > maxLeadCeilingNs) {
            scheduledNs = maxLeadCeilingNs;
        }
        if (scheduledNs < minMonotonicNs) {
            scheduledNs = minMonotonicNs;
        }
        lastScheduledPresentNs = scheduledNs;
        pacedBurstFramesCount++;
        return scheduledNs;
    }

    public synchronized long getPacedBurstFramesCount() {
        return pacedBurstFramesCount;
    }

    public synchronized long getZeroWaitDirectFramesCount() {
        return zeroWaitDirectFramesCount;
    }

    public synchronized long getDroppedBurstFramesCount() {
        return droppedBurstFramesCount;
    }
}
