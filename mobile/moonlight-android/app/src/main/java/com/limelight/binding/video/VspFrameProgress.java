package com.limelight.binding.video;

import java.util.concurrent.atomic.AtomicLong;

/** A full frame and a presented desktop update both count as progress. */
public final class VspFrameProgress {
    private volatile long received;
    private final AtomicLong presented = new AtomicLong();
    public void received() { ++received; }
    void presented() { presented.incrementAndGet(); }
    public long inputs() { return received; }
    public long outputs() { return presented.get(); }
}
