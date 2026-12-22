package com.limelight.binding.video;

import android.media.MediaCodec;
import android.media.MediaCodec.BufferInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;
import android.view.Choreographer;

import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.vibe.VibeVsyncFramePacer;

import java.util.Locale;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Single-threaded MediaCodec output dequeue, old-Surface drain + total-ordered
 * ({@code codecRecoveryMonitor < outputSurfaceReleaseLock < surfaceSwitchLock}) atomic
 * {@code setOutputSurface} executor, unconditional screen-off {@code postChoreographerRecovery()}
 * wakeup, and LTPO-monotonic {@link VibeVsyncFramePacer} presentation loop.
 */
public final class MediaCodecOutputRenderLoop {

    private static final int OUTPUT_BUFFER_QUEUE_LIMIT = DecodedOutputDrain.balancedLimit(false, false);
    private final MediaCodecDecoderRenderer r;
    private final ArrayBlockingQueue<Integer> outputBufferQueue = new ArrayBlockingQueue<>(OUTPUT_BUFFER_QUEUE_LIMIT);
    private final AtomicBoolean flushQueuedOutputsOnResume = new AtomicBoolean(false);
    private final int[] readyBatch = new int[DecodedOutputDrain.MAX_BURST];

    private Thread rendererThread;
    private HandlerThread choreographerHandlerThread;
    private Handler choreographerHandler;
    private volatile boolean choreographerCallbackPosted = false;
    private volatile boolean forceChoreographerActiveForTest = false;
    private long lastRenderedFrameTimeNanos = 0L;

    MediaCodecOutputRenderLoop(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    boolean isRendererThreadAlive() {
        Thread t = rendererThread;
        return t != null && t.isAlive();
    }

    boolean isCurrentThreadRenderer() {
        return Thread.currentThread() == rendererThread;
    }

    boolean isChoreographerActive() {
        return forceChoreographerActiveForTest
                || (choreographerHandlerThread != null && choreographerCallbackPosted);
    }

    public void setForceChoreographerActiveForTest(boolean forceActive) {
        this.forceChoreographerActiveForTest = forceActive;
    }

    void clearQueuedOutputs() {
        outputBufferQueue.clear();
    }

    void requestFlushQueuedOutputsOnResume() {
        flushQueuedOutputsOnResume.set(true);
    }

    void postChoreographerRecovery() {
        Handler h = choreographerHandler;
        if (h != null) {
            h.post(() -> r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_CHOREOGRAPHER));
        }
    }

    void resumeChoreographerIfNeeded() {
        Handler h = choreographerHandler;
        if (h != null) {
            h.post(() -> {
                if (!r.stopping && !r.backgroundSuspended && !choreographerCallbackPosted) {
                    choreographerCallbackPosted = true;
                    lastRenderedFrameTimeNanos = 0L;
                    Choreographer.getInstance().postFrameCallback(r);
                }
            });
        }
    }

    void start() {
        startRendererThread();
        startChoreographerThread();
    }

    void prepareForStop() {
        if (rendererThread != null) {
            rendererThread.interrupt();
        }
        if (choreographerHandler != null) {
            choreographerHandler.post(() -> {
                if (choreographerHandlerThread != null) {
                    choreographerHandlerThread.quit();
                }
                Choreographer.getInstance().removeFrameCallback(r);
            });
        }
    }

    void stop() {
        if (choreographerHandlerThread != null) {
            try {
                choreographerHandlerThread.join();
            } catch (InterruptedException e) {
                LimeLog.warn(LogSubsystem.VIDEO_CODEC,
                        "VIDEO_CHOREO_JOIN_INTERRUPTED", "Interrupted while joining choreographerHandlerThread", e);
                Thread.currentThread().interrupt();
            }
        }
        if (rendererThread != null) {
            try {
                rendererThread.join();
            } catch (InterruptedException e) {
                LimeLog.warn(LogSubsystem.VIDEO_CODEC,
                        "VIDEO_STOP_JOIN_INTERRUPTED", "Interrupted while joining video rendererThread", e);
                Thread.currentThread().interrupt();
            }
        }
    }

    void doFrame(long frameTimeNanos) {
        VibeVsyncFramePacer pacer = r.vsyncFramePacer;
        if (pacer != null) {
            pacer.doFrame(frameTimeNanos);
        }
        if (r.stopping) {
            choreographerCallbackPosted = false;
            return;
        }
        if (r.backgroundSuspended) {
            r.outputSurfaceReleaseLock.lock();
            try {
                drainOutputBufferQueueWithoutRender();
            } finally {
                r.outputSurfaceReleaseLock.unlock();
            }
            choreographerCallbackPosted = false;
            r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_CHOREOGRAPHER);
            return;
        }
        if (flushQueuedOutputsOnResume.compareAndSet(true, false)) {
            r.outputSurfaceReleaseLock.lock();
            try {
                drainOutputBufferQueueWithoutRender();
            } finally {
                r.outputSurfaceReleaseLock.unlock();
            }
        }

        final int safeStreamFps = Math.max(1, r.targetFps > 0 ? r.targetFps : r.refreshRate);
        final long streamFrameIntervalNs = 1_000_000_000L / safeStreamFps;
        final long vsyncNs = (pacer != null && pacer.getVsyncPeriodNs() > 0L)
                ? pacer.getVsyncPeriodNs()
                : VibeVsyncFramePacer.DEFAULT_60HZ_PERIOD_NS;
        final long elapsedNs = (lastRenderedFrameTimeNanos == 0L)
                ? streamFrameIntervalNs
                : (frameTimeNanos - lastRenderedFrameTimeNanos);

        if (elapsedNs + (vsyncNs / 2L) >= streamFrameIntervalNs) {
            IllegalStateException deferredDecoderExc = null;
            boolean renderedFrame = false;
            r.outputSurfaceReleaseLock.lock();
            try {
                Integer nextOutputBuffer = outputBufferQueue.poll();
                MediaCodec decoder = r.videoDecoder;
                if (nextOutputBuffer != null && decoder != null && !r.stopping) {
                    long frame = VspOutputTracker.detach(r, nextOutputBuffer);
                    try {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                            if (r.isPreferLowerDelays()) {
                                decoder.releaseOutputBuffer(nextOutputBuffer, true);
                            } else if (pacer != null) {
                                long baseNowNs = Math.max(System.nanoTime(), frameTimeNanos);
                                long presentNs = pacer.computeReleaseTimestampNs(baseNowNs, r.isForceTightThresholds());
                                decoder.releaseOutputBuffer(nextOutputBuffer, presentNs);
                            } else {
                                long targetPresentNs = Math.max(System.nanoTime(), frameTimeNanos + vsyncNs - 1_000_000L);
                                decoder.releaseOutputBuffer(nextOutputBuffer, targetPresentNs);
                            }
                        } else {
                            decoder.releaseOutputBuffer(nextOutputBuffer, true);
                        }

                        if (lastRenderedFrameTimeNanos == 0L || elapsedNs > streamFrameIntervalNs * 2L) {
                            lastRenderedFrameTimeNanos = frameTimeNanos;
                        } else {
                            lastRenderedFrameTimeNanos += streamFrameIntervalNs;
                        }
                        renderedFrame = true;
                        VspOutputTracker.finish(r, frame, true);
                    } catch (IllegalStateException ignored) {
                        VspOutputTracker.finish(r, frame, false);
                        try {
                            decoder.releaseOutputBuffer(nextOutputBuffer, false);
                        } catch (IllegalStateException e) {
                            deferredDecoderExc = e;
                        }
                    }
                }
            } finally {
                r.outputSurfaceReleaseLock.unlock();
            }
            if (renderedFrame) {
                r.recordFrameRendered();
            }
            if (deferredDecoderExc != null) {
                r.handleDecoderException(deferredDecoderExc);
                postChoreographerRecovery();
            }
        }

        r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_CHOREOGRAPHER);
        choreographerCallbackPosted = true;
        Choreographer.getInstance().postFrameCallback(r);
    }

    private void startChoreographerThread() {
        if (r.presenter != null || r.prefs == null ||
                r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_BALANCED) {
            return;
        }
        choreographerHandlerThread = new HandlerThread(
                "Video - Choreographer", Process.THREAD_PRIORITY_URGENT_DISPLAY);
        choreographerHandlerThread.start();

        choreographerHandler = new Handler(choreographerHandlerThread.getLooper());
        choreographerHandler.post(() -> {
            if (r.perfHintController != null) {
                r.perfHintController.registerChoreographerThread();
            }
            choreographerCallbackPosted = true;
            Choreographer.getInstance().postFrameCallback(r);
        });
    }

    private void drainOutputBufferQueueWithoutRender() {
        Integer idx;
        while ((idx = outputBufferQueue.poll()) != null) {
            releaseOutputBufferQuietly(idx);
        }
    }

    private void releaseOutputBufferQuietly(int bufferIndex) {
        try {
            MediaCodec decoder = r.videoDecoder;
            if (decoder != null) {
                long frame = VspOutputTracker.detach(r, bufferIndex);
                decoder.releaseOutputBuffer(bufferIndex, false);
                VspOutputTracker.finish(r, frame, false);
            }
        } catch (Throwable ignored) {
        }
    }

    /**
     * Acquires locks strictly in global total order
     * ({@code codecRecoveryMonitor < outputSurfaceReleaseLock < surfaceSwitchLock}), drains all
     * queued and ready output buffer indices bound to the previous {@code Surface}, then atomically
     * executes {@code setOutputSurface}.
     */
    private void executePendingSurfaceSwapIfNeeded(BufferInfo scratchInfo) {
        if (!r.hasPendingSurfaceSwap()) {
            return;
        }
        synchronized (r.getCodecRecoveryMonitor()) {
            r.outputSurfaceReleaseLock.lock();
            try {
                drainOutputBufferQueueWithoutRender();
                try {
                    MediaCodec decoder = r.videoDecoder;
                    if (decoder != null && !r.stopping) {
                        int drainIdx = decoder.dequeueOutputBuffer(scratchInfo, 0);
                        while (drainIdx >= 0) {
                            releaseOutputBufferQuietly(drainIdx);
                            drainIdx = decoder.dequeueOutputBuffer(scratchInfo, 0);
                        }
                    }
                } catch (Throwable ignored) {
                }
                r.executePendingSurfaceSwapOnRenderThread();
            } finally {
                r.outputSurfaceReleaseLock.unlock();
            }
        }
    }

    private void startRendererThread() {
        rendererThread = new Thread(this::runRenderLoop, "Video - Renderer (MediaCodec)");
        rendererThread.setPriority(Thread.NORM_PRIORITY + 2);
        rendererThread.start();
    }

    private void runRenderLoop() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY);
        if (r.perfHintController != null) {
            r.perfHintController.registerRenderThread();
        }

        boolean isC2Decoder = false;
        try {
            String decName = r.videoDecoder != null ? r.videoDecoder.getName() : null;
            if (decName != null) {
                isC2Decoder = decName.toLowerCase(Locale.US).startsWith("c2.");
            }
        } catch (Throwable ignored) {
        }

        BufferInfo info = new BufferInfo();
        long lastOutputNs = System.nanoTime();

        while (!r.stopping) {
            executePendingSurfaceSwapIfNeeded(info);

            if (r.backgroundSuspended) {
                r.outputSurfaceReleaseLock.lock();
                try {
                    drainOutputBufferQueueWithoutRender();
                    try {
                        MediaCodec bgDecoder = r.videoDecoder;
                        if (bgDecoder != null) {
                            int drainIdx = bgDecoder.dequeueOutputBuffer(info, 0);
                            while (drainIdx >= 0) {
                                releaseOutputBufferQuietly(drainIdx);
                                drainIdx = bgDecoder.dequeueOutputBuffer(info, 0);
                            }
                        }
                    } catch (Throwable ignored) {
                    }
                } finally {
                    r.outputSurfaceReleaseLock.unlock();
                }
                r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
                lastOutputNs = System.nanoTime();
                r.awaitBackgroundSurfaceSignal(250L);
                continue;
            }

            if (flushQueuedOutputsOnResume.compareAndSet(true, false)) {
                r.outputSurfaceReleaseLock.lock();
                try {
                    drainOutputBufferQueueWithoutRender();
                } finally {
                    r.outputSurfaceReleaseLock.unlock();
                }
            }

            final MediaCodec decoder = r.videoDecoder;
            if (decoder == null) {
                r.outputSurfaceReleaseLock.lock();
                try {
                    outputBufferQueue.clear();
                } finally {
                    r.outputSurfaceReleaseLock.unlock();
                }
                r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
                lastOutputNs = System.nanoTime();
                r.awaitNullDecoderSignal(15L);
                continue;
            }

            final VspGpuPresenter compositor = r.presenter;
            final VibeVsyncFramePacer pacer = r.vsyncFramePacer;
            final long vsyncPeriodNs = pacer != null ? pacer.getVsyncPeriodNs()
                    : VibeVsyncFramePacer.DEFAULT_60HZ_PERIOD_NS;
            final int pacingMode = r.prefs != null ? r.prefs.framePacing
                    : PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
            final boolean tight = r.isForceTightThresholds();
            final boolean lowQueue = r.isPreferLowerDelays();
            if (DecodedOutputDrain.immediate(pacingMode, lowQueue, compositor != null)) {
                // The minimum-latency direct path already coalesces output.
                // On GL, preserve immediate delivery unless explicitly enabled.
                final boolean latest = compositor == null || lowQueue || r.isPreferLowerDelays();
                try {
                    // Blocking dequeue wakes when a frame arrives. Waiting
                    // longer on a still desktop avoids constant short polls.
                    int waitUs = System.nanoTime() - lastOutputNs > 80_000_000L ? 10_000
                            : Math.max(compositor != null ? 4000 : 1000, r.getOutputDequeueTimeoutUs());
                    int count = DecodedOutputDrain.submit(decoder, info, r, compositor,
                            latest, tight, vsyncPeriodNs, waitUs);
                    if (count > 0) lastOutputNs = System.nanoTime();
                } catch (IllegalStateException e) {
                    if (!r.stopping) {
                        r.handleDecoderException(e);
                        postChoreographerRecovery();
                    }
                } finally {
                    r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
                }
                lastOutputNs = checkStalledDecoder(decoder, isC2Decoder, lastOutputNs);
                continue;
            }

            int count = 0, consumed = 0;
            try {
                int waitUs = System.nanoTime() - lastOutputNs > 80_000_000L ? 10_000
                        : r.getOutputDequeueTimeoutUs();
                int outIndex = decoder.dequeueOutputBuffer(info, waitUs);
                if (outIndex >= 0) {
                    lastOutputNs = System.nanoTime();
                    while (outIndex >= 0) {
                        readyBatch[count++] = outIndex;
                        r.numFramesOut++;
                        VspOutputTracker.decoded(r, outIndex, info.presentationTimeUs);
                        if (count == readyBatch.length ||
                                (info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) break;
                        outIndex = decoder.dequeueOutputBuffer(info, 0);
                    }

                    final boolean balanced = pacingMode == PreferenceConfiguration.FRAME_PACING_BALANCED;
                    final int limit = DecodedOutputDrain.balancedLimit(balanced && lowQueue, tight);
                    int replaced = Math.max(0, count - limit);
                    while (consumed < replaced) releaseOutputBufferQuietly(readyBatch[consumed++]);
                    if (balanced) {
                        r.outputSurfaceReleaseLock.lock();
                        try {
                            while (consumed < count && !r.stopping && !r.backgroundSuspended) {
                                while (outputBufferQueue.size() >= limit) {
                                    Integer evicted = outputBufferQueue.poll();
                                    if (evicted == null) break;
                                    releaseOutputBufferQuietly(evicted);
                                    ++replaced;
                                }
                                if (!outputBufferQueue.offer(readyBatch[consumed])) break;
                                ++consumed;
                            }
                        } finally {
                            r.outputSurfaceReleaseLock.unlock();
                        }
                    } else {
                        int rendered = 0;
                        while (consumed < count && !r.stopping && !r.backgroundSuspended) {
                            long nowNs = System.nanoTime();
                            long presentNs = pacer != null ? pacer.computeReleaseTimestampNs(nowNs, tight) : nowNs;
                            int idx = readyBatch[consumed++];
                            long frame = VspOutputTracker.detach(r, idx);
                            boolean shown = r.releaseWithPolicy(idx, presentNs);
                            VspOutputTracker.finish(r, frame, shown);
                            if (shown) ++rendered;
                        }
                        r.recordFramesRendered(rendered);
                    }
                    if (replaced != 0 && pacer != null) pacer.recordDroppedBurstFrames(replaced);
                }
                if (outIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                    LimeLog.info("Output format changed");
                    r.outputFormat = decoder.getOutputFormat();
                    LimeLog.info("New output format: " + r.outputFormat);
                }
            } catch (IllegalStateException e) {
                r.handleDecoderException(e);
                postChoreographerRecovery();
            } finally {
                while (consumed < count) releaseOutputBufferQuietly(readyBatch[consumed++]);
                r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
            }

            lastOutputNs = checkStalledDecoder(decoder, isC2Decoder, lastOutputNs);
        }
    }

    private long checkStalledDecoder(MediaCodec decoder, boolean isC2Decoder, long lastOutputNs) {
        if (!r.stopping && !r.backgroundSuspended && isC2Decoder && r.videoDecoder == decoder
                && r.numFramesIn > r.numFramesOut && r.getLastInputQueuedNs() > lastOutputNs) {
            long nowNs = System.nanoTime();
            if (nowNs - lastOutputNs > 1_200_000_000L &&
                    nowNs - r.getLastInputQueuedNs() > 80_000_000L) {
                try {
                    Bundle poke = new Bundle();
                    poke.putInt(MediaFormat.KEY_OPERATING_RATE, Math.max(30, r.targetFps));
                    decoder.setParameters(poke);
                } catch (Throwable ignored) {
                }
                return nowNs;
            }
        }
        return lastOutputNs;
    }
}
