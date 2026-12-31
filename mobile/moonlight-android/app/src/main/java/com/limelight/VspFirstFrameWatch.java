package com.limelight;

/** One launch only. The first displayed picture ends this watch, even on a static desktop. */
final class VspFirstFrameWatch {
    enum Action { WAIT, START_DECODER, REPAIR, READY, CONNECT_TIMEOUT, FIRST_FRAME_TIMEOUT }
    private static final long TIMEOUT_MS = 6500L;
    private static final long[] REPAIR_MS = {900L, 2300L, 4500L};
    private long deadline;
    private long displayLimit;
    private long handle;
    private long attachedAt = -1L;
    private int repairs;
    private boolean decoderRequested;

    VspFirstFrameWatch(long now) { deadline = now + TIMEOUT_MS; }

    void holdForDecision(long now) {
        deadline = now + TIMEOUT_MS;
        attachedAt = now;
        repairs = 0;
    }

    Action poll(long now, long current, boolean attached, boolean rendered, boolean reconnecting) {
        return poll(now, current, attached, rendered, reconnecting, false);
    }

    Action poll(long now, long current, boolean attached, boolean rendered, boolean reconnecting,
                boolean waitingForDisplay) {
        if (current <= 0) {
            // Reconnect has its own bounded timeout and terminal callback.
            if (reconnecting) return Action.WAIT;
            return now >= deadline ? Action.CONNECT_TIMEOUT : Action.WAIT;
        }
        if (current != handle) {
            handle = current;
            deadline = now + TIMEOUT_MS;
            displayLimit = now + 120_000L;
            attachedAt = -1L;
            repairs = 0;
        }
        if (!decoderRequested) {
            decoderRequested = true;
            return Action.START_DECODER;
        }
        if (rendered) return Action.READY;
        // Only live, session-matched host reports can pause the video timer.
        // A missing decoder, dead link or ordinary black frame cannot do so.
        if (attached && waitingForDisplay && !reconnecting) {
            if (now >= displayLimit) return Action.FIRST_FRAME_TIMEOUT;
            holdForDecision(now);
            return Action.WAIT;
        }
        if (now >= deadline) return Action.FIRST_FRAME_TIMEOUT;
        if (!attached) return Action.WAIT;
        if (attachedAt < 0) attachedAt = now;
        if (repairs < REPAIR_MS.length && now - attachedAt >= REPAIR_MS[repairs]) {
            // A suspended waiter must not replay several expired requests on resume.
            do { repairs++; } while (repairs < REPAIR_MS.length && now - attachedAt >= REPAIR_MS[repairs]);
            return Action.REPAIR;
        }
        return Action.WAIT;
    }
}
