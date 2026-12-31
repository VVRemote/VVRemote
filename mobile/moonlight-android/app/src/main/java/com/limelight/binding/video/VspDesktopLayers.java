package com.limelight.binding.video;

import com.limelight.vibe.VibeDesktopUpdate;

import java.nio.ByteBuffer;
import java.util.Arrays;

/** Keep exactly one pending update. Only the GL thread consumes the active layer. */
final class VspDesktopLayers {
    static final long UNKNOWN = -1;
    private final long[] timestamps = new long[64];
    private final int[] ids = new int[64];
    private int write;
    private long displayed = UNKNOWN;
    private boolean posted;
    private VibeDesktopUpdate scratch = new VibeDesktopUpdate();
    private Packet shown, pending;

    static final class Packet {
        VibeDesktopUpdate layout = new VibeDesktopUpdate();
        ByteBuffer pixels = ByteBuffer.allocateDirect(4 * VibeDesktopUpdate.MAX_PIXELS);
        long base = UNKNOWN;
        long handle;
        int serial;
        private boolean submitted;

        boolean markSubmitted() {
            if (submitted) return false;
            submitted = true;
            return true;
        }
    }

    VspDesktopLayers() { Arrays.fill(timestamps, Long.MIN_VALUE); }

    synchronized void noteInput(long ptsUs, int frame) {
        timestamps[write] = ptsUs;
        ids[write] = frame;
        write = (write + 1) & 63;
    }

    synchronized void reset() {
        Arrays.fill(timestamps, Long.MIN_VALUE);
        displayed = UNKNOWN;
        if (shown != null) shown.base = UNKNOWN;
        if (pending != null) pending.base = UNKNOWN;
    }

    boolean offer(int base, byte[] data, int length) { return offer(0, base, 0, data, length); }

    synchronized boolean offer(long handle, int base, int serial, byte[] data, int length) {
        if (!scratch.parse(data, length)) return false;
        if (pending == null) pending = new Packet();
        VibeDesktopUpdate old = pending.layout;
        pending.layout = scratch;
        scratch = old;
        int size = length - pending.layout.pixelOffset;
        if (size > pending.pixels.capacity()) {
            pending.pixels = ByteBuffer.allocateDirect(VibeDesktopUpdate.MAX_MOVE_BYTES);
        }
        pending.pixels.clear();
        pending.pixels.put(data, pending.layout.pixelOffset, size);
        pending.pixels.flip();
        pending.base = base & 0xffffffffL;
        pending.handle = handle;
        pending.serial = serial;
        pending.submitted = false;
        if (posted) return false;
        posted = true;
        return true;
    }

    synchronized long displayedId() { return displayed; }

    synchronized void video(long ptsUs) {
        displayed = UNKNOWN;
        for (int i = 0; i < 64; ++i) {
            int index = (write - 1 - i) & 63;
            if (timestamps[index] == ptsUs) {
                displayed = ids[index] & 0xffffffffL;
                break;
            }
        }
        if (shown != null && shown.base != displayed) shown.base = UNKNOWN;
        swapIfReady();
    }

    synchronized boolean consume() {
        posted = false;
        return swapIfReady();
    }

    private boolean swapIfReady() {
        if (displayed == UNKNOWN || pending == null || pending.base != displayed) return false;
        Packet old = shown;
        shown = pending;
        pending = old;
        if (pending != null) pending.base = UNKNOWN;
        return true;
    }

    // Pull in a matching update even if its callback is still queued.
    // Leave posted set so that callback can consume any later replacement.
    synchronized Packet forPresentation() {
        swapIfReady();
        return active();
    }

    // Called only by the GL thread. The writer cannot reuse this slot
    // until the next video() or consume() on the same GL thread.
    Packet active() { return shown != null && shown.base != UNKNOWN ? shown : null; }
}
