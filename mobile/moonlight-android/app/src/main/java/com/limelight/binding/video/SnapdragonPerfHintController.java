package com.limelight.binding.video;

import android.content.Context;
import android.os.Build;
import android.os.PerformanceHintManager;
import android.os.Process;

import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;

import java.util.Arrays;

/**
 * Android 12+ (API 31+) ADPF PerformanceHintManager controller tailored to prevent
 * Qualcomm WALT/EAS scheduler demotion of low-CPU-average hardware video decode/render
 * threads onto efficiency cores during active foreground streaming.
 * Closes immediately on background detach to guarantee zero background power overhead.
 */
public final class SnapdragonPerfHintController {
    private static final long MIN_REPORT_INTERVAL_NS = 4_000_000L;
    private static final long MIN_TARGET_DURATION_NS = 1_600_000L;
    private static final long HEADROOM_ABOVE_MIN_NS = 1_200_000L;

    private final Object lock = new Object();
    @Nullable
    private final Context context;

    private volatile int inputTid = -1;
    private volatile int renderTid = -1;
    private volatile int choreographerTid = -1;
    private volatile boolean suspended = false;
    private volatile long streamPeriodNs = 16_666_667L;

    private PerformanceHintManager.Session session;
    private int[] activeTids = new int[0];
    private long currentTargetNs = 0L;
    private long preferredRateNs = MIN_REPORT_INTERVAL_NS;
    private long lastReportTimeNs = 0L;
    private long lastTargetAdjustNs = 0L;
    private long minObservedWorkNs = Long.MAX_VALUE;

    public SnapdragonPerfHintController(@Nullable Context context) {
        this.context = context != null ? context.getApplicationContext() : null;
    }

    public void configureFrameRate(int fps) {
        int safeFps = Math.max(24, Math.min(240, fps > 0 ? fps : 60));
        this.streamPeriodNs = 1_000_000_000L / safeFps;
    }

    public void registerInputThread() {
        int tid = Process.myTid();
        if (tid > 0 && tid != inputTid) {
            inputTid = tid;
            rebuildSessionIfNeeded();
        }
    }

    public void registerRenderThread() {
        int tid = Process.myTid();
        if (tid > 0 && tid != renderTid) {
            renderTid = tid;
            rebuildSessionIfNeeded();
        }
    }

    public void registerChoreographerThread() {
        int tid = Process.myTid();
        if (tid > 0 && tid != choreographerTid) {
            choreographerTid = tid;
            rebuildSessionIfNeeded();
        }
    }

    public void reportDecodeWorkDuration(long actualDurationNs) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || suspended) {
            return;
        }
        if (actualDurationNs <= 50_000L || actualDurationNs > 100_000_000L) {
            return;
        }
        long nowNs = System.nanoTime();
        synchronized (lock) {
            if (suspended || session == null) {
                return;
            }
            if (minObservedWorkNs == Long.MAX_VALUE || actualDurationNs < minObservedWorkNs) {
                minObservedWorkNs = actualDurationNs;
            } else {
                // Slow exponential upward relaxation prevents locking onto a single idle P-frame minimum
                minObservedWorkNs += (actualDurationNs - minObservedWorkNs) / 64L;
            }
            if (nowNs - lastReportTimeNs < preferredRateNs) {
                return;
            }
            lastReportTimeNs = nowNs;
            try {
                if (minObservedWorkNs < Long.MAX_VALUE && nowNs - lastTargetAdjustNs > 2_000_000_000L) {
                    lastTargetAdjustNs = nowNs;
                    long desiredTarget = computeTargetDurationNs(streamPeriodNs, minObservedWorkNs);
                    if (Math.abs(desiredTarget - currentTargetNs) > 400_000L) {
                        session.updateTargetWorkDuration(desiredTarget);
                        currentTargetNs = desiredTarget;
                    }
                }
                session.reportActualWorkDuration(actualDurationNs);
            } catch (IllegalStateException | SecurityException staleErr) {
                LimeLog.warnRateLimited(LogSubsystem.ADPF, "ADPF_SESSION_STALE",
                        "Closing stale ADPF hint session after thread or lifecycle change", staleErr);
                try {
                    session.close();
                } catch (Throwable ignored) {
                }
                session = null;
                activeTids = new int[0];
                currentTargetNs = 0L;
            } catch (Throwable t) {
                LimeLog.warnRateLimited(LogSubsystem.ADPF, "ADPF_REPORT_ERR",
                        "ADPF work duration report failed", t);
            }
        }
    }

    public void suspendForBackground() {
        suspended = true;
        closeSessionInternal();
    }

    public void resumeForForeground() {
        synchronized (lock) {
            minObservedWorkNs = Long.MAX_VALUE;
            lastReportTimeNs = 0L;
        }
        suspended = false;
        rebuildSessionIfNeeded();
    }

    public void shutdown() {
        suspended = true;
        inputTid = -1;
        renderTid = -1;
        choreographerTid = -1;
        closeSessionInternal();
    }

    private void closeSessionInternal() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            return;
        }
        synchronized (lock) {
            if (session != null) {
                try {
                    session.close();
                } catch (Throwable ignored) {
                }
                session = null;
                activeTids = new int[0];
                currentTargetNs = 0L;
            }
        }
    }

    private void rebuildSessionIfNeeded() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || suspended || context == null) {
            return;
        }
        int[] candidate = collectUniqueValidTids(inputTid, renderTid, choreographerTid);
        if (candidate.length == 0) {
            return;
        }
        synchronized (lock) {
            if (suspended) {
                return;
            }
            if (session != null && Arrays.equals(activeTids, candidate)) {
                return;
            }
            if (session != null) {
                try {
                    session.close();
                } catch (Throwable ignored) {
                }
                session = null;
            }
            try {
                PerformanceHintManager phm = context.getSystemService(PerformanceHintManager.class);
                if (phm == null) {
                    return;
                }
                long rate = phm.getPreferredUpdateRateNanos();
                if (rate <= 0L) {
                    return;
                }
                preferredRateNs = Math.max(MIN_REPORT_INTERVAL_NS, rate);
                long initialTarget = computeTargetDurationNs(streamPeriodNs, minObservedWorkNs);
                PerformanceHintManager.Session created = phm.createHintSession(candidate, initialTarget);
                if (created != null) {
                    session = created;
                    activeTids = candidate;
                    currentTargetNs = initialTarget;
                    lastReportTimeNs = 0L;
                    lastTargetAdjustNs = System.nanoTime();
                }
            } catch (Throwable t) {
                LimeLog.warnRateLimited(LogSubsystem.ADPF, "ADPF_SESSION_CREATE_FAIL",
                        "Unable to create ADPF PerformanceHintManager session", t);
                session = null;
                activeTids = new int[0];
            }
        }
    }

    static long computeTargetDurationNs(long periodNs, long minWorkNs) {
        long safePeriod = Math.max(4_000_000L, periodNs);
        long base = safePeriod / 3L;
        if (minWorkNs > 0L && minWorkNs < Long.MAX_VALUE) {
            base = Math.max(base, minWorkNs + HEADROOM_ABOVE_MIN_NS);
        }
        long maxAllowed = (safePeriod * 3L) / 4L;
        return Math.max(MIN_TARGET_DURATION_NS, Math.min(maxAllowed, base));
    }

    private static int[] collectUniqueValidTids(int t1, int t2, int t3) {
        int[] tmp = new int[3];
        int count = 0;
        for (int t : new int[]{t1, t2, t3}) {
            if (t <= 0) {
                continue;
            }
            boolean dup = false;
            for (int i = 0; i < count; i++) {
                if (tmp[i] == t) {
                    dup = true;
                    break;
                }
            }
            if (!dup) {
                tmp[count++] = t;
            }
        }
        return Arrays.copyOf(tmp, count);
    }
}
