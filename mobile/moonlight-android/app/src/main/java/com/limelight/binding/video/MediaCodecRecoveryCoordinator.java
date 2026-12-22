package com.limelight.binding.video;

import android.media.MediaCodec.CodecException;
import android.os.Build;
import android.os.SystemClock;

import androidx.annotation.Nullable;

import com.limelight.LimeLog;

import java.util.concurrent.atomic.AtomicInteger;

/**
 * Thread-quiesced MediaCodec recovery state machine (flush / restart / reset / full rebuild) and
 * crash reporting coordinator extracted from {@link MediaCodecDecoderRenderer}.
 *
 * <p>Strictly enforces the global lock total order
 * {@code codecRecoveryMonitor < outputSurfaceReleaseLock < surfaceSwitchLock}, validates target
 * {@link android.view.Surface#isValid()} before any {@code configureAndStartDecoder} call
 * (suspending cleanly via {@code deferRecreateCodecOnResume()} instead of poisoning
 * {@code r.stopping = true}), and automatically escalates {@code RESTART}/{@code RESET}
 * {@link IllegalArgumentException} or {@link CodecException} failures to a fresh {@code FULL}
 * decoder rebuild.</p>
 */
public final class MediaCodecRecoveryCoordinator {

    public static final long CHOREOGRAPHER_QUIESCENCE_TIMEOUT_MS = 500L;

    public interface RecoveryOperations {
        boolean hasActiveCodecInstance();
        boolean isStreamSetupInitialized();
        boolean hasCachedConfiguredFormat();
        boolean ensureValidTargetSurface();
        void flushCodec();
        void stopAndConfigureWithCachedFormat();
        void resetAndConfigureWithCachedFormat();
        void releaseCodecInstance();
        int fullRebuildFreshCodec();
    }

    private static final int CR_MAX_TRIES = 10;
    private static final int CR_RECOVERY_TYPE_NONE = 0;
    private static final int CR_RECOVERY_TYPE_FLUSH = 1;
    private static final int CR_RECOVERY_TYPE_RESTART = 2;
    private static final int CR_RECOVERY_TYPE_RESET = 3;
    private static final int CR_FLAG_ALL =
            MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD
                    | MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD
                    | MediaCodecDecoderRenderer.CR_FLAG_CHOREOGRAPHER;
    private static final int EXCEPTION_REPORT_DELAY_MS = 3000;

    private final MediaCodecDecoderRenderer r;
    private final CrashListener crashListener;
    private final RecoveryOperations defaultOps;
    @Nullable
    private volatile RecoveryOperations opsOverrideForTest;
    private final AtomicInteger codecRecoveryType = new AtomicInteger(CR_RECOVERY_TYPE_NONE);
    private final Object codecRecoveryMonitor = new Object();
    private int codecRecoveryThreadQuiescedFlags = 0;
    private int codecRecoveryAttempts = 0;
    private boolean reportedCrash;
    private MediaCodecDecoderRenderer.RendererException initialException;
    private long initialExceptionTimestamp;

    MediaCodecRecoveryCoordinator(
            MediaCodecDecoderRenderer renderer,
            CrashListener crashListener
    ) {
        this.r = renderer;
        this.crashListener = crashListener;
        this.defaultOps = new RecoveryOperations() {
            @Override
            public boolean hasActiveCodecInstance() {
                return r.videoDecoder != null;
            }

            @Override
            public boolean isStreamSetupInitialized() {
                return r.videoFormat != 0;
            }

            @Override
            public boolean hasCachedConfiguredFormat() {
                return r.configuredFormat != null;
            }

            @Override
            public boolean ensureValidTargetSurface() {
                return r.ensureValidRenderTargetForRecovery();
            }

            @Override
            public void flushCodec() {
                r.videoDecoder.flush();
            }

            @Override
            public void stopAndConfigureWithCachedFormat() {
                r.videoDecoder.stop();
                r.configureAndStartDecoder(r.configuredFormat);
            }

            @Override
            public void resetAndConfigureWithCachedFormat() {
                r.videoDecoder.reset();
                r.configureAndStartDecoder(r.configuredFormat);
            }

            @Override
            public void releaseCodecInstance() {
                if (r.videoDecoder != null) {
                    try {
                        r.videoDecoder.release();
                    } catch (Throwable ignored) {
                    }
                    r.videoDecoder = null;
                }
            }

            @Override
            public int fullRebuildFreshCodec() {
                return r.initializeDecoder(false);
            }
        };
    }

    public void setRecoveryOperationsForTest(@Nullable RecoveryOperations opsOverride) {
        this.opsOverrideForTest = opsOverride;
    }

    Object getMonitor() {
        return codecRecoveryMonitor;
    }

    public boolean isRecoveryPending() {
        return codecRecoveryType.get() != CR_RECOVERY_TYPE_NONE;
    }

    boolean hasInitialException() {
        return initialException != null;
    }

    void resetAttemptsAndInitialException() {
        initialException = null;
        codecRecoveryAttempts = 0;
    }

    public void scheduleReset() {
        codecRecoveryType.set(CR_RECOVERY_TYPE_RESET);
    }

    void updateStreamFormat(int width, int height, int fps) {
        synchronized (codecRecoveryMonitor) {
            if (r.stopping) return;
            r.targetFps = r.refreshRate = fps;
            if (r.perfHintController != null) r.perfHintController.configureFrameRate(fps);
            if (r.initialWidth == width && r.initialHeight == height) {
                r.requestDecoderSurfaceRate(r.getRenderTargetDirect());
                return;
            }
            // The original format's KEY_MAX_WIDTH/HEIGHT match its initial size.
            // Rebuild at the new size after the render and input threads quiesce.
            r.initialWidth = width;
            r.initialHeight = height;
            r.configuredFormat = null;
            r.needIdrOnResume = true;
            codecRecoveryAttempts = 0;
            scheduleReset();
        }
        r.renderLoop.postChoreographerRecovery();
    }

    public void scheduleRestartForTest() {
        codecRecoveryType.set(CR_RECOVERY_TYPE_RESTART);
    }

    public void scheduleFlushForTest() {
        codecRecoveryType.set(CR_RECOVERY_TYPE_FLUSH);
    }

    void scheduleRestartForHdrChange() {
        synchronized (codecRecoveryMonitor) {
            codecRecoveryAttempts = 0;
        }
        if (!codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_NONE, CR_RECOVERY_TYPE_RESTART)) {
            codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_FLUSH, CR_RECOVERY_TYPE_RESTART);
        }
    }

    void abortForStop() {
        synchronized (codecRecoveryMonitor) {
            codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
            codecRecoveryThreadQuiescedFlags = 0;
            codecRecoveryMonitor.notifyAll();
        }
    }

    void notifyFatalCrash(Exception exception) {
        if (!reportedCrash && crashListener != null) {
            reportedCrash = true;
            crashListener.notifyCrash(exception);
        }
    }

    private void refreshPassiveQuiescenceFlagsLocked() {
        if (!r.renderLoop.isChoreographerActive()) {
            codecRecoveryThreadQuiescedFlags |= MediaCodecDecoderRenderer.CR_FLAG_CHOREOGRAPHER;
        }
        if (!r.inputSubmitter.isInSubmitDecodeUnit()) {
            codecRecoveryThreadQuiescedFlags |= MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD;
        }
    }

    private void suspendRecoveryUntilValidSurfaceLocked() {
        r.deferRecreateCodecOnResume();
        codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
        codecRecoveryThreadQuiescedFlags = 0;
        codecRecoveryMonitor.notifyAll();
    }

    private void clearRecoveryAndNotifyLocked() {
        codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
        codecRecoveryThreadQuiescedFlags = 0;
        codecRecoveryMonitor.notifyAll();
    }

    private void executeQuiescedRecoveryLocked() {
        final RecoveryOperations ops = opsOverrideForTest != null ? opsOverrideForTest : defaultOps;
        // Global lock hierarchy: codecRecoveryMonitor (already held) < outputSurfaceReleaseLock
        r.outputSurfaceReleaseLock.lock();
        try {
            r.inputSubmitter.onQuiescedForRecovery();
            r.renderLoop.clearQueuedOutputs();

            if (r.stopping) {
                clearRecoveryAndNotifyLocked();
                return;
            }

            if (r.backgroundSuspended && r.hasNullRenderTarget()) {
                suspendRecoveryUntilValidSurfaceLocked();
                return;
            }

            if (!ops.hasActiveCodecInstance() && !ops.isStreamSetupInitialized()) {
                clearRecoveryAndNotifyLocked();
                return;
            }

            if (codecRecoveryType.get() == CR_RECOVERY_TYPE_FLUSH) {
                if (!ops.hasActiveCodecInstance()) {
                    codecRecoveryType.set(CR_RECOVERY_TYPE_RESET);
                } else {
                    try {
                        ops.flushCodec();
                        r.needIdrOnResume = true;
                        r.inputSubmitter.onDecoderFlushed();
                        codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
                    } catch (IllegalStateException e) {
                        codecRecoveryType.set(CR_RECOVERY_TYPE_RESTART);
                    }
                }
            }

            if (codecRecoveryType.get() == CR_RECOVERY_TYPE_NONE) {
                codecRecoveryThreadQuiescedFlags = 0;
                codecRecoveryMonitor.notifyAll();
                return;
            }

            // Validate target Surface BEFORE any stop/reset/configure step. Never poison r.stopping = true
            // if the foreground Surface became invalid during a rapid foreground/background transition.
            if (!ops.ensureValidTargetSurface()) {
                LimeLog.warning("Target Surface invalid prior to codec configure; deferring recreate to next attachSurface");
                suspendRecoveryUntilValidSurfaceLocked();
                return;
            }

            codecRecoveryAttempts++;

            if (codecRecoveryType.get() == CR_RECOVERY_TYPE_RESTART) {
                if (!ops.hasActiveCodecInstance() || !ops.hasCachedConfiguredFormat()) {
                    codecRecoveryType.set(CR_RECOVERY_TYPE_RESET);
                } else {
                    try {
                        ops.stopAndConfigureWithCachedFormat();
                        codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
                    } catch (IllegalArgumentException | IllegalStateException e) {
                        if (!ops.ensureValidTargetSurface()) {
                            suspendRecoveryUntilValidSurfaceLocked();
                            return;
                        }
                        LimeLog.warning("Codec RESTART with cached format failed; escalating to RESET/FULL: "
                                + e.getMessage());
                        codecRecoveryType.set(CR_RECOVERY_TYPE_RESET);
                    }
                }
            }

            if (codecRecoveryType.get() == CR_RECOVERY_TYPE_RESET
                    && Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP
                    && ops.hasActiveCodecInstance()
                    && ops.hasCachedConfiguredFormat()) {
                try {
                    ops.resetAndConfigureWithCachedFormat();
                    codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
                } catch (IllegalArgumentException | IllegalStateException e) {
                    if (!ops.ensureValidTargetSurface()) {
                        suspendRecoveryUntilValidSurfaceLocked();
                        return;
                    }
                    LimeLog.warning("Codec RESET with cached format failed; escalating to FULL fresh MediaFormat rebuild: "
                            + e.getMessage());
                }
            }

            if (codecRecoveryType.get() == CR_RECOVERY_TYPE_RESET) {
                ops.releaseCodecInstance();
                if (r.stopping) {
                    clearRecoveryAndNotifyLocked();
                    return;
                }
                if (!ops.ensureValidTargetSurface()) {
                    suspendRecoveryUntilValidSurfaceLocked();
                    return;
                }
                try {
                    int err = ops.fullRebuildFreshCodec();
                    if (err != 0) {
                        if (!ops.ensureValidTargetSurface()) {
                            suspendRecoveryUntilValidSurfaceLocked();
                            return;
                        }
                        throw new IllegalStateException("Decoder full rebuild failed: " + err);
                    }
                    codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
                } catch (IllegalArgumentException | IllegalStateException e) {
                    if (r.stopping) {
                        clearRecoveryAndNotifyLocked();
                        return;
                    }
                    if (!ops.ensureValidTargetSurface()) {
                        suspendRecoveryUntilValidSurfaceLocked();
                        return;
                    }
                    clearRecoveryAndNotifyLocked();
                    notifyFatalCrash(e);
                    throw new MediaCodecDecoderRenderer.RendererException(r, e);
                }
            }

            codecRecoveryThreadQuiescedFlags = 0;
            codecRecoveryMonitor.notifyAll();
        } finally {
            r.outputSurfaceReleaseLock.unlock();
        }
    }

    public boolean doCodecRecoveryIfRequired(int quiescenceFlag) {
        if (codecRecoveryType.get() == CR_RECOVERY_TYPE_NONE) {
            return false;
        }

        synchronized (codecRecoveryMonitor) {
            if (codecRecoveryType.get() == CR_RECOVERY_TYPE_NONE) {
                return false;
            }
            refreshPassiveQuiescenceFlagsLocked();
            codecRecoveryThreadQuiescedFlags |= quiescenceFlag;
            codecRecoveryMonitor.notifyAll();

            if ((codecRecoveryThreadQuiescedFlags & CR_FLAG_ALL) == CR_FLAG_ALL) {
                executeQuiescedRecoveryLocked();
                return true;
            }

            final long timeoutNs = CHOREOGRAPHER_QUIESCENCE_TIMEOUT_MS * 1_000_000L;
            long deadlineNs = System.nanoTime() + timeoutNs;
            while (codecRecoveryType.get() != CR_RECOVERY_TYPE_NONE && !r.stopping) {
                refreshPassiveQuiescenceFlagsLocked();
                if ((codecRecoveryThreadQuiescedFlags & CR_FLAG_ALL) == CR_FLAG_ALL) {
                    executeQuiescedRecoveryLocked();
                    break;
                }
                long remainingNs = deadlineNs - System.nanoTime();
                if (remainingNs <= 0L) {
                    codecRecoveryThreadQuiescedFlags |= MediaCodecDecoderRenderer.CR_FLAG_CHOREOGRAPHER;
                    refreshPassiveQuiescenceFlagsLocked();
                    if ((codecRecoveryThreadQuiescedFlags & CR_FLAG_ALL) == CR_FLAG_ALL) {
                        LimeLog.warning("Choreographer quiescence barrier timed out after 500ms; taking over recovery");
                        executeQuiescedRecoveryLocked();
                        break;
                    }
                    deadlineNs = System.nanoTime() + timeoutNs;
                    remainingNs = timeoutNs;
                }
                try {
                    long waitMs = Math.max(1L, (remainingNs + 999_999L) / 1_000_000L);
                    codecRecoveryMonitor.wait(waitMs);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    break;
                }
            }
        }
        return true;
    }

    boolean handleDecoderException(IllegalStateException e) {
        if (r.stopping || r.backgroundSuspended) {
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && e instanceof CodecException) {
            CodecException codecExc = (CodecException) e;
            if (codecExc.isTransient()) {
                LimeLog.warning(codecExc.getDiagnosticInfo());
                return true;
            }
            LimeLog.severe(codecExc.getDiagnosticInfo());
            if (codecRecoveryAttempts < CR_MAX_TRIES) {
                if (codecExc.isRecoverable()) {
                    if (!codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_NONE, CR_RECOVERY_TYPE_RESTART)) {
                        codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_FLUSH, CR_RECOVERY_TYPE_RESTART);
                    }
                } else {
                    promoteToReset();
                }
                return false;
            }
        } else if (codecRecoveryAttempts < CR_MAX_TRIES) {
            promoteToReset();
            return false;
        }

        if (codecRecoveryType.get() == CR_RECOVERY_TYPE_NONE) {
            if (initialException != null) {
                if (SystemClock.uptimeMillis() - initialExceptionTimestamp >= EXCEPTION_REPORT_DELAY_MS) {
                    notifyFatalCrash(initialException);
                    throw initialException;
                }
            } else {
                initialException = new MediaCodecDecoderRenderer.RendererException(r, e);
                initialExceptionTimestamp = SystemClock.uptimeMillis();
            }
        }
        return false;
    }

    private void promoteToReset() {
        if (!codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_NONE, CR_RECOVERY_TYPE_RESET)) {
            if (!codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_FLUSH, CR_RECOVERY_TYPE_RESET)) {
                codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_RESTART, CR_RECOVERY_TYPE_RESET);
            }
        }
    }
}
