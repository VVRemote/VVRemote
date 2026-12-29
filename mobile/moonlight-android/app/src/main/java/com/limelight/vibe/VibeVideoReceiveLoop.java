package com.limelight.vibe;

import android.os.Process;
import android.os.SystemClock;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.jni.MoonBridge;

import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Dedicated {@code VSP_PRIMARY_STANDALONE} video receive loop draining reassembled VSP/1 v1.2
 * access units via {@link VibeQuicNativeBridge#popVideoFrameAdaptive} into a
 * {@link FrameSink} (or {@link VideoDecoderRenderer}). DR_OK only means the input was
 * accepted. The native dependency gate confirms LTR marks on PTS-matched decoder output.
 *
 * <p>Never started in {@code NV_PRIMARY_SIDECAR_ENHANCEMENT} mode (where {@code NvConnection} owns
 * {@code MediaCodecDecoderRenderer}), and releases {@code lifecycleLock} strictly before any
 * blocking {@link Thread#join(long)} during stop/teardown.</p>
 */
public final class VibeVideoReceiveLoop {

    public interface FrameSink {
        int onVideoAccessUnit(
                int trackId,
                int frameId,
                int flags,
                int ltrSlot,
                @NonNull byte[] payload,
                int length
        );

        default void onDesktopSubmitted() {}
        default void onIdleStatsTick() {}
        default boolean onDesktopUpdate(long handle, int base, int serial, byte[] payload, int length) { return false; }
    }

    public interface TransportEventsListener {
        default void onTransportStalled(long clientHandle) {}
        default void onTransportRecovered(long clientHandle) {}
        default void onHostDisconnected(long clientHandle) { onTransportLost(clientHandle); }
        default void onDisplayUnavailable(long clientHandle) { onHostDisconnected(clientHandle); }
        default void onHostUpdating(long clientHandle) { onTransportLost(clientHandle); }
        void onTransportLost(long clientHandle);
    }

    /** Invoked on existing receive wakes. No extra polling thread or timer. */
    public interface GamepadFeedback {
        void poll(long handle);
        void suspend(long handle);
    }
    @Nullable volatile GamepadFeedback gamepads;

    public static final int WAIT_VIDEO_LINK_STALLED = 2;
    private static final int IDLE_WAIT_MS = 40;

    private final Object lifecycleLock = new Object();
    private final AtomicBoolean running = new AtomicBoolean(false);

    private volatile long activeClientHandle = 0L;
    @Nullable
    private volatile FrameSink activeSink = null;
    @Nullable
    private volatile TransportEventsListener transportEventsListener = null;
    @Nullable private volatile VibeDesktopPatchOverlay patches;

    public void setTransportEventsListener(@Nullable TransportEventsListener listener) {
        this.transportEventsListener = listener;
    }

    public void setPatchTarget(@Nullable android.view.View target) {
        VibeDesktopPatchOverlay old = patches;
        if (old != null) old.clear();
        patches = target == null ? null : new VibeDesktopPatchOverlay(target);
    }

    public boolean hasPatchTarget() { return patches != null; }
    @Nullable
    private volatile Thread workerThread = null;

    @NonNull
    public static FrameSink wrapDecoderRenderer(@NonNull final VideoDecoderRenderer renderer) {
        return VibeAnnexBFrameSplitter.createDecoderSink(renderer);
    }

    public boolean isRunning() {
        return running.get();
    }

    public boolean start(long clientHandle, @NonNull FrameSink sink) {
        if (clientHandle <= 0L) {
            return false;
        }
        synchronized (lifecycleLock) {
            this.activeClientHandle = clientHandle;
            this.activeSink = sink;
            if (!running.compareAndSet(false, true)) {
                return true;
            }
            Thread t = new Thread(this::runReceiveLoop, "Vsp-VideoReceive");
            t.setDaemon(true);
            this.workerThread = t;
            t.start();
            return true;
        }
    }

    public void stop() {
        stopFor(0L);
    }

    /** A delayed stall check must never stop a newly attached stream. */
    boolean stopFor(long expectedHandle) {
        final Thread toJoin;
        final long stoppedHandle;
        synchronized (lifecycleLock) {
            if (expectedHandle != 0 && (activeClientHandle != expectedHandle || !running.get())) return false;
            running.set(false);
            stoppedHandle = activeClientHandle;
            activeClientHandle = 0L;
            toJoin = workerThread;
            workerThread = null;
            activeSink = null;
        }
        if (gamepads != null && stoppedHandle > 0) gamepads.suspend(stoppedHandle);
        VibeDesktopPatchOverlay overlay = patches;
        if (overlay != null) overlay.clear();
        if (toJoin != null && toJoin != Thread.currentThread()) {
            toJoin.interrupt();
            try {
                toJoin.join(350L);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
        return true;
    }

    /**
     * Drains up to {@code maxFrames} queued frames synchronously on the caller's thread.
     *
     * @return number of frames dispatched to {@code sink}, or
     *         {@link VibeProtocolConstants#ERR_SYMBOL_UNAVAILABLE} if the native pop symbol is absent
     */
    public int drainAvailableFramesOnce(
            long clientHandle,
            @NonNull FrameSink sink,
            @NonNull VibeQuicNativeBridge.AdaptiveVideoFrameBuffer adaptiveBuf,
            @NonNull int[] meta4,
            int maxFrames
    ) {
        if (clientHandle <= 0L || maxFrames <= 0) {
            return 0;
        }
        int drained = 0;
        while (drained < maxFrames) {
            int pulled = VibeQuicNativeBridge.popVideoFrameAdaptive(clientHandle, adaptiveBuf, meta4);
            if (pulled <= 0) {
                if (drained == 0 && (pulled == VibeProtocolConstants.ERR_SYMBOL_UNAVAILABLE
                        || pulled == VibeProtocolConstants.ERR_DISPLAY_UNAVAILABLE
                        || pulled == VibeProtocolConstants.ERR_HOST_DISCONNECTED
                        || pulled == VibeProtocolConstants.ERR_HOST_UPDATING)) {
                    return pulled;
                }
                break;
            }
            int trackId = meta4[VibeQuicNativeBridge.VIDEO_META_IDX_TRACK_ID];
            int frameId = meta4[VibeQuicNativeBridge.VIDEO_META_IDX_FRAME_ID];
            int flags = meta4[VibeQuicNativeBridge.VIDEO_META_IDX_FLAGS];
            int ltrSlot = meta4[VibeQuicNativeBridge.VIDEO_META_IDX_LTR_SLOT];
            VibeDesktopPatchOverlay overlay = patches;
            if (trackId == -1) {
                if (!sink.onDesktopUpdate(clientHandle,frameId,flags,adaptiveBuf.data(),pulled) && overlay != null)
                    overlay.update(clientHandle, frameId, flags, adaptiveBuf.data(), pulled, sink);
                drained++;
                continue;
            }
            int submitRc = sink.onVideoAccessUnit(trackId, frameId, flags, ltrSlot, adaptiveBuf.data(), pulled);
            if (trackId == 0 && submitRc == MoonBridge.DR_NEED_IDR) {
                // A local decoder rejection is invisible to network loss feedback.
                // Native code coalesces duplicate requests and retains a queued IDR.
                VibeQuicNativeBridge.nativeRequestVideoRepair(clientHandle);
            }
            if (trackId == 0 && overlay != null && submitRc == MoonBridge.DR_OK) overlay.video(frameId);
            drained++;
        }
        return drained;
    }

    private void runReceiveLoop() {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY);
        } catch (Throwable ignored) {
        }
        final VibeQuicNativeBridge.AdaptiveVideoFrameBuffer adaptiveBuf =
                new VibeQuicNativeBridge.AdaptiveVideoFrameBuffer();
        final int[] meta4 = new int[VibeQuicNativeBridge.VIDEO_PULL_META_LEN];
        long nextStatsTick = SystemClock.uptimeMillis() + 1000;
        boolean stalledNotified = false;
        int closedReason = 0;
        long lostHandleToNotify = 0L;

        while (workerThread == Thread.currentThread() && running.get() && !Thread.currentThread().isInterrupted()) {
            long handle = this.activeClientHandle;
            FrameSink sink = this.activeSink;
            if (handle <= 0L || sink == null) {
                break;
            }
            if (gamepads != null && !stalledNotified) gamepads.poll(handle);
            int drained = drainAvailableFramesOnce(handle, sink, adaptiveBuf, meta4, 8);
            if (drained == VibeProtocolConstants.ERR_SYMBOL_UNAVAILABLE) {
                break;
            }
            if (drained == VibeProtocolConstants.ERR_HOST_DISCONNECTED
                    || drained == VibeProtocolConstants.ERR_DISPLAY_UNAVAILABLE
                    || drained == VibeProtocolConstants.ERR_HOST_UPDATING) {
                if (running.get() && handle == this.activeClientHandle) {
                    closedReason = drained;
                    lostHandleToNotify = handle;
                }
                break;
            }
            if (drained > 0 && stalledNotified) {
                stalledNotified = false;
                TransportEventsListener l = this.transportEventsListener;
                if (l != null) l.onTransportRecovered(handle);
            }
            // Dedicated worker only. The native event wakes immediately on
            // either an access unit or a LAN patch, including during stop.
            if (drained == 0) {
                int ready = VibeQuicNativeBridge.nativeWaitVideo(handle, IDLE_WAIT_MS);
                if (ready < 0) {
                    if (running.get() && handle == this.activeClientHandle) {
                        closedReason = ready;
                        lostHandleToNotify = handle;
                    }
                    break;
                }
                if (ready == WAIT_VIDEO_LINK_STALLED) {
                    if (!stalledNotified && running.get() && handle == this.activeClientHandle) {
                        stalledNotified = true;
                        if (gamepads != null) gamepads.suspend(handle);
                        TransportEventsListener l = this.transportEventsListener;
                        if (l != null) l.onTransportStalled(handle);
                    }
                } else {
                    if (stalledNotified) {
                        stalledNotified = false;
                        TransportEventsListener l = this.transportEventsListener;
                        if (l != null) l.onTransportRecovered(handle);
                    }
                    // Reuse the existing idle wait. No timer thread, heartbeat
                    // frame or synthetic network sample is needed on a still page.
                    if (ready == 0 && running.get() && sink == activeSink) {
                        long now = SystemClock.uptimeMillis();
                        if (now >= nextStatsTick) {
                            sink.onIdleStatsTick();
                            nextStatsTick = now + 1000;
                        }
                    }
                }
            }
        }
        synchronized (lifecycleLock) {
            // A driver call can outlive stop's bounded join. Only the current
            // generation may retire the receive loop or report a lost handle.
            if (workerThread != Thread.currentThread()) return;
            workerThread = null;
            running.set(false);
        }
        if (lostHandleToNotify > 0L) {
            if (gamepads != null) gamepads.suspend(lostHandleToNotify);
            TransportEventsListener l = this.transportEventsListener;
            if (l != null) {
                if (closedReason == VibeProtocolConstants.ERR_HOST_UPDATING) {
                    l.onHostUpdating(lostHandleToNotify);
                } else if (closedReason == VibeProtocolConstants.ERR_DISPLAY_UNAVAILABLE) {
                    l.onDisplayUnavailable(lostHandleToNotify);
                } else if (closedReason == VibeProtocolConstants.ERR_HOST_DISCONNECTED) {
                    l.onHostDisconnected(lostHandleToNotify);
                } else {
                    l.onTransportLost(lostHandleToNotify);
                }
            }
        }
    }
}
