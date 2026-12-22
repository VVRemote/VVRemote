package com.limelight.binding.video;

import java.util.concurrent.atomic.AtomicLong;

/** Only sample intervals inside a live one-finger swipe, in the client clock. */
final class SwipeIntervals {
    private static final long ACTIVE_NS = 180_000_000L;
    private volatile long startNs, lastMoveNs;
    private final AtomicLong longestInputUs = new AtomicLong();
    private long receivedNs, submittedNs;

    // UI input thread. Never wait on decoder or presentation locks here.
    void finger(long nowNs) {
        long previous = lastMoveNs;
        if (previous == 0 || nowNs <= previous || nowNs - previous > ACTIVE_NS) {
            startNs = nowNs;
        } else {
            long gapUs = (nowNs - previous) / 1000L;
            long peak = longestInputUs.get();
            while (peak < gapUs && !longestInputUs.compareAndSet(peak, gapUs)) peak = longestInputUs.get();
        }
        lastMoveNs = nowNs;
    }

    void finishWindow(VideoStats stats) {
        stats.swipeInputUs = Math.max(stats.swipeInputUs, longestInputUs.getAndSet(0));
    }

    void reset() {
        finger(0);
        longestInputUs.set(0);
    }

    // Both consumers already hold videoStatsLock.
    void record(VideoStats stats, boolean submit) {
        if (lastMoveNs != 0) record(stats, submit, System.nanoTime());
    }

    void record(VideoStats stats, boolean submit, long nowNs) {
        long move = lastMoveNs;
        if (move == 0 || nowNs < move || nowNs - move > ACTIVE_NS) return;
        long previous = submit ? submittedNs : receivedNs;
        if (submit) submittedNs = nowNs;
        else receivedNs = nowNs;
        if (previous == 0 || previous < startNs || previous >= nowNs) return;
        long gapUs = (nowNs - previous) / 1000L;
        if (submit) stats.swipeSubmitUs = Math.max(stats.swipeSubmitUs, gapUs);
        else stats.swipeReceiveUs = Math.max(stats.swipeReceiveUs, gapUs);
    }
}
