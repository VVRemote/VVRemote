package com.limelight.vibe;

import android.os.SystemClock;

import androidx.annotation.NonNull;

import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Thread-safe VSP/1 v1.2 cumulative pointer/wheel/button accumulator, normalized {@code 0..65535}
 * absolute pointer dispatcher, 6-bit rolling key-edge generator, {@code vsp.touch.v1}
 * 8-byte-aligned {@code 16 B + 48 B * N} batch dispatcher, and focus-loss / overflow
 * {@code CANCEL_ALL} &amp; {@code FRAME_INPUT_KEY_SYNC (0x1A)} synchronizer.
 */
public final class VibeInputBridge {

    private final Object inputStateLock = new Object();
    private final AtomicInteger inputSeqGen = new AtomicInteger(1);
    private final AtomicInteger touchFrameSeqGen = new AtomicInteger(1);
    private final AtomicInteger keyEdgeGen = new AtomicInteger(1);
    private final AtomicInteger keySyncSeqGen = new AtomicInteger(1);
    private final ThreadPoolExecutor imeExecutor = new ThreadPoolExecutor(
            1, 1, 0L, TimeUnit.MILLISECONDS,
            new LinkedBlockingQueue<>(128),
            r -> {
                Thread t = new Thread(r, "Vsp-ImeSend");
                t.setDaemon(true);
                return t;
            });

    public boolean enqueueImeUtf8Commit(long clientHandle, @NonNull String utf8Text) {
        if (utf8Text.isEmpty() || clientHandle <= 0L || !VibeQuicNativeBridge.isNativeLoaded()) {
            return false;
        }
        try {
            imeExecutor.execute(() -> VibeQuicNativeBridge.nativeSendImeUtf8Commit(clientHandle, utf8Text));
            return true;
        } catch (RejectedExecutionException ignored) {
            return false;
        }
    }

    private int cumulativeMouseX = 0;
    private int cumulativeMouseY = 0;
    private int cumulativeWheelV = 0;
    private int cumulativeWheelH = 0;
    private volatile int lastButtonFlags = 0;

    public int getLastButtonFlags() {
        return lastButtonFlags;
    }

    public void clearButtonFlagsQuietly() {
        synchronized (inputStateLock) {
            this.lastButtonFlags = 0;
        }
    }

    public int getCumulativeMouseX() {
        synchronized (inputStateLock) {
            return cumulativeMouseX;
        }
    }

    public int getCumulativeMouseY() {
        synchronized (inputStateLock) {
            return cumulativeMouseY;
        }
    }

    public boolean dispatchTouchFrame(
            long clientHandle,
            int trackId,
            long clientTsUs,
            int contactCount,
            @NonNull byte[] packedBatch16Plus48N
    ) {
        if (clientHandle <= 0L
                || contactCount <= 0
                || contactCount > VibeProtocolConstants.MAX_TOUCH_CONTACTS_PER_FRAME
                || packedBatch16Plus48N.length < VibeTouchPacketEncoder.batchByteLength(contactCount)) {
            return false;
        }
        int frameSeq = touchFrameSeqGen.getAndIncrement();
        VibeTouchPacketEncoder.packBatchHeaderLe16(
                packedBatch16Plus48N, clientTsUs, frameSeq, trackId, contactCount);
        return VibeQuicNativeBridge.sendTouchFrame(
                clientHandle,
                trackId,
                frameSeq,
                clientTsUs,
                contactCount,
                packedBatch16Plus48N) == 0;
    }

    public boolean sendTouchCancelAllSync(long clientHandle, int trackId) {
        if (clientHandle <= 0L || !VibeQuicNativeBridge.isTouchFrameDispatchAvailable()) {
            return false;
        }
        byte[] packed = VibeTouchPacketEncoder.acquireThreadLocalBatchBuffer(1);
        VibeTouchPacketEncoder.packContactLe48(
                packed, 0, 0,
                VibeProtocolConstants.TOUCH_TOOL_FINGER,
                VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL,
                0.0f, 0.0f, 0.0f, 0, 0, 0, 0, 0.0f, 0.0f);
        return dispatchTouchFrame(clientHandle, trackId, SystemClock.uptimeMillis() * 1000L, 1, packed);
    }

    public boolean sendKeyAllUpSync(long clientHandle, int trackId) {
        if (clientHandle <= 0L) {
            return false;
        }
        return VibeQuicNativeBridge.sendKeyAllUpSync(
                clientHandle, trackId, keySyncSeqGen.getAndIncrement()) == 0;
    }

    public void sendFocusLossCancelAndKeyAllUp(long clientHandle, int trackId) {
        clearButtonFlagsQuietly();
        if (clientHandle <= 0L) {
            return;
        }
        sendTouchCancelAllSync(clientHandle, trackId);
        sendKeyAllUpSync(clientHandle, trackId);
    }

    public boolean dispatchMouseButtonTransition(
            long clientHandle,
            int trackId,
            int mouseButtonIndex,
            boolean down
    ) {
        int bit = VibeMouseButtons.fromPacketIndex(mouseButtonIndex);
        if (bit == 0) return false;
        int nextFlags;
        synchronized (inputStateLock) {
            nextFlags = down ? (this.lastButtonFlags | bit) : (this.lastButtonFlags & ~bit);
        }
        return dispatchPointerKeyAndWheel(clientHandle, trackId, 0, 0, 0, 0, nextFlags, false, 0, false);
    }

    /**
     * Dispatches a normalized {@code [0, 65535]} absolute mouse coordinate snapshot
     * ({@link VibeProtocolConstants#POINTER_MODE_ABSOLUTE_NORM}) without mutating the relative
     * {@code cumulativeMouseX / cumulativeMouseY} accumulators.
     */
    public boolean dispatchAbsoluteMouseNormalized(
            long clientHandle,
            int trackId,
            int normX65535,
            int normY65535
    ) {
        return dispatchAbsoluteMouseNormalized(clientHandle, trackId, normX65535, normY65535, null);
    }

    // A drag edge and its position must travel in the same snapshot. Ordinary
    // absolute motion leaves the held buttons (including other buttons) intact.
    boolean dispatchAbsoluteMouseNormalized(long clientHandle, int trackId, int normX65535,
                                            int normY65535, Boolean leftDown) {
        if (clientHandle <= 0L) {
            return false;
        }
        int clampedX = Math.min(65535, Math.max(0, normX65535));
        int clampedY = Math.min(65535, Math.max(0, normY65535));
        final int seq;
        final int snapWheelV;
        final int snapWheelH;
        final int snapButtons;
        synchronized (inputStateLock) {
            if (leftDown != null) {
                lastButtonFlags = leftDown ? lastButtonFlags | VibeMouseButtons.LEFT
                        : lastButtonFlags & ~VibeMouseButtons.LEFT;
            }
            snapWheelV = this.cumulativeWheelV;
            snapWheelH = this.cumulativeWheelH;
            snapButtons = this.lastButtonFlags;
            seq = inputSeqGen.getAndIncrement();
        }
        return VibeQuicNativeBridge.sendPointerKeyAndWheel(
                clientHandle,
                trackId,
                seq,
                clampedX,
                clampedY,
                VibeProtocolConstants.POINTER_MODE_ABSOLUTE_NORM,
                snapWheelV,
                snapWheelH,
                snapButtons,
                false,
                false,
                0,
                0) == 0;
    }

    public boolean dispatchPointerKeyAndWheel(
            long clientHandle,
            int trackId,
            int dx,
            int dy,
            int wheelV,
            int wheelH,
            int buttonFlags,
            boolean edgeIsDown,
            int vkCode,
            boolean extendedE0
    ) {
        int packedEdgeVk = VibeQuicNativeBridge.packEdgeVkCode(vkCode, extendedE0);
        boolean hasEdge = packedEdgeVk != 0;
        final int seq;
        final int edgeGen;
        final int snapX;
        final int snapY;
        final int snapWheelV;
        final int snapWheelH;
        synchronized (inputStateLock) {
            this.cumulativeMouseX += dx;
            this.cumulativeMouseY += dy;
            this.cumulativeWheelV += wheelV;
            this.cumulativeWheelH += wheelH;
            this.lastButtonFlags = buttonFlags;
            snapX = this.cumulativeMouseX;
            snapY = this.cumulativeMouseY;
            snapWheelV = this.cumulativeWheelV;
            snapWheelH = this.cumulativeWheelH;
            seq = inputSeqGen.getAndIncrement();
            edgeGen = hasEdge ? (keyEdgeGen.getAndIncrement() & 0x3F) : 0;
        }
        if (clientHandle > 0L) {
            return VibeQuicNativeBridge.sendPointerKeyAndWheel(
                    clientHandle,
                    trackId,
                    seq,
                    snapX,
                    snapY,
                    VibeProtocolConstants.POINTER_MODE_CUMULATIVE_REL,
                    snapWheelV,
                    snapWheelH,
                    buttonFlags,
                    hasEdge,
                    hasEdge && edgeIsDown,
                    edgeGen,
                    packedEdgeVk) == 0;
        }
        return false;
    }
}
