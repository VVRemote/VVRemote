package com.limelight.binding.video;

import android.graphics.SurfaceTexture;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Surface;

import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;

import java.util.concurrent.atomic.AtomicInteger;

/**
 * Background/foreground {@link Surface} attachment, {@code 16x16} placeholder surface lifecycle,
 * proactive resume IDR scheduler, and {@code 60ms} detach timeout safety fallback controller
 * extracted from {@link MediaCodecDecoderRenderer}.
 *
 * <p>Strictly obeys the global lock total order:
 * {@code codecRecoveryMonitor < outputSurfaceReleaseLock < surfaceSwitchLock}
 * ({@code surfaceSwitchLock} is always a leaf monitor and never nests the outer two locks).</p>
 */
final class MediaCodecSurfaceLifecycleController {

    static final long DEFAULT_SURFACE_DETACH_WAIT_TIMEOUT_MS = 60L;
    private static final long IDR_RETRY_INTERVAL_MS = 120L;

    static final class PendingSwapSnapshot {
        @Nullable final Surface targetSurface;
        final boolean isPlaceholder;
        final long swapSeq;

        PendingSwapSnapshot(@Nullable Surface targetSurface, boolean isPlaceholder, long swapSeq) {
            this.targetSurface = targetSurface;
            this.isPlaceholder = isPlaceholder;
            this.swapSeq = swapSeq;
        }
    }

    private final MediaCodecDecoderRenderer r;
    private final Object surfaceSwitchLock = new Object();
    private final AtomicInteger resumeGeneration = new AtomicInteger(0);
    private final Handler mainLooperHandler = new Handler(Looper.getMainLooper());

    private Surface activeOutputSurface;
    private volatile boolean pendingSurfaceSwapRequested = false;
    private Surface pendingTargetSurface = null;
    private boolean pendingSurfaceIsPlaceholder = false;
    private long surfaceSwapRequestSeq = 0L;
    private long surfaceSwapCompletedSeq = 0L;
    private volatile long detachWaitTimeoutMs = DEFAULT_SURFACE_DETACH_WAIT_TIMEOUT_MS;
    private volatile boolean simulateBlockedRenderSwapForTest = false;

    private SurfaceTexture placeholderSurfaceTexture;
    private volatile Surface placeholderSurface;
    private volatile long lastProactiveIdrRequestMs = 0L;

    MediaCodecSurfaceLifecycleController(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    Object getSurfaceSwitchLock() {
        return surfaceSwitchLock;
    }

    int getResumeGeneration() {
        return resumeGeneration.get();
    }

    boolean hasPendingSurfaceSwap() {
        return pendingSurfaceSwapRequested;
    }

    @Nullable
    Surface getPlaceholderSurface() {
        return placeholderSurface;
    }

    void resetProactiveIdrThrottle() {
        lastProactiveIdrRequestMs = 0L;
    }

    long getLastProactiveIdrRequestMsForTest() {
        return lastProactiveIdrRequestMs;
    }

    @Nullable
    Surface getPendingTargetSurfaceForTest() {
        synchronized (surfaceSwitchLock) {
            return pendingTargetSurface;
        }
    }

    void setDetachWaitTimeoutMsForTest(long timeoutMs) {
        this.detachWaitTimeoutMs = Math.max(1L, timeoutMs);
    }

    void setSimulateBlockedRenderSwapForTest(boolean simulateBlocked) {
        this.simulateBlockedRenderSwapForTest = simulateBlocked;
    }

    void setRenderTarget(@Nullable Surface target) {
        synchronized (surfaceSwitchLock) {
            r.setRenderTargetDirect(target);
            this.activeOutputSurface = target;
            this.pendingSurfaceSwapRequested = false;
            this.pendingTargetSurface = null;
        }
    }

    @Nullable
    Surface getRenderTargetSnapshot() {
        synchronized (surfaceSwitchLock) {
            return r.getRenderTargetDirect();
        }
    }

    /**
     * Verifies under leaf lock {@code surfaceSwitchLock} that {@code renderTarget} is non-null and
     * {@link Surface#isValid()} prior to {@code configureAndStartDecoder}. When backgrounded on
     * API 23+ with a non-null placeholder expectation, refreshes the {@code 16x16} placeholder if
     * needed; if no valid target exists (e.g. foreground {@link Surface} invalidated mid-switch or
     * 60ms detach timeout nulled {@code renderTarget}), returns {@code false} so recovery defers to
     * {@code recreateCodecOnResume} instead of throwing {@link IllegalArgumentException}.
     */
    boolean ensureValidRenderTargetForRecovery() {
        synchronized (surfaceSwitchLock) {
            Surface target = r.getRenderTargetDirect();
            if (target != null && target.isValid()) {
                return true;
            }
            if (r.backgroundSuspended && target != null
                    && Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                    && ensurePlaceholderSurfaceLocked()) {
                r.setRenderTargetDirect(placeholderSurface);
                return placeholderSurface != null && placeholderSurface.isValid();
            }
            return false;
        }
    }

    void awaitBackgroundSurfaceSignal(long timeoutMs) {
        synchronized (surfaceSwitchLock) {
            if (r.backgroundSuspended && !r.stopping && !pendingSurfaceSwapRequested
                    && !r.isCodecRecoveryPending()) {
                try {
                    surfaceSwitchLock.wait(timeoutMs);
                } catch (InterruptedException ignored) {
                    Thread.currentThread().interrupt();
                }
            }
        }
    }

    void awaitNullDecoderSignal(long timeoutMs) {
        synchronized (surfaceSwitchLock) {
            if (r.videoDecoder == null && !r.stopping && !r.isCodecRecoveryPending()) {
                try {
                    surfaceSwitchLock.wait(timeoutMs);
                } catch (InterruptedException ignored) {
                    Thread.currentThread().interrupt();
                }
            }
        }
    }

    @Nullable
    PendingSwapSnapshot pollPendingSwap() {
        synchronized (surfaceSwitchLock) {
            if (!pendingSurfaceSwapRequested) {
                return null;
            }
            PendingSwapSnapshot snap = new PendingSwapSnapshot(
                    pendingTargetSurface,
                    pendingSurfaceIsPlaceholder,
                    surfaceSwapRequestSeq);
            pendingSurfaceSwapRequested = false;
            pendingTargetSurface = null;
            return snap;
        }
    }

    void markSwapCompleted(long swapSeq) {
        synchronized (surfaceSwitchLock) {
            if (surfaceSwapCompletedSeq < swapSeq) {
                surfaceSwapCompletedSeq = swapSeq;
            }
            surfaceSwitchLock.notifyAll();
        }
    }

    void handleSurfaceSwapFailure(boolean isPlaceholder, MediaCodecRecoveryCoordinator recovery) {
        synchronized (surfaceSwitchLock) {
            if (isPlaceholder) {
                r.recreateCodecOnResume = true;
                r.setRenderTargetDirect(null);
            } else {
                recovery.scheduleReset();
                r.renderLoop.postChoreographerRecovery();
            }
        }
    }

    void detachSurfaceForBackground() {
        r.backgroundSuspended = true;
        r.setForegroundDirect(false);
        r.needIdrOnResume = true;
        if (r.perfHintController != null) {
            r.perfHintController.suspendForBackground();
        }
        synchronized (surfaceSwitchLock) {
            activeOutputSurface = null;
            if (r.stopping) {
                pendingSurfaceSwapRequested = false;
                pendingTargetSurface = null;
                surfaceSwitchLock.notifyAll();
                return;
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M && ensurePlaceholderSurfaceLocked()) {
                r.setRenderTargetDirect(placeholderSurface);
                r.recreateCodecOnResume = (r.videoDecoder == null);
                boolean rendererResponsive = simulateBlockedRenderSwapForTest
                        || (r.renderLoop.isRendererThreadAlive() && r.videoDecoder != null);
                if (!rendererResponsive) {
                    if (r.videoDecoder != null) {
                        pendingTargetSurface = placeholderSurface;
                        pendingSurfaceIsPlaceholder = true;
                        pendingSurfaceSwapRequested = true;
                        surfaceSwapRequestSeq++;
                    } else {
                        pendingSurfaceSwapRequested = false;
                        pendingTargetSurface = null;
                    }
                    surfaceSwitchLock.notifyAll();
                    return;
                }
                pendingTargetSurface = placeholderSurface;
                pendingSurfaceIsPlaceholder = true;
                pendingSurfaceSwapRequested = true;
                final long targetSeq = ++surfaceSwapRequestSeq;
                surfaceSwitchLock.notifyAll();
                if (!r.renderLoop.isCurrentThreadRenderer()) {
                    final long timeoutMs = detachWaitTimeoutMs;
                    long deadlineNs = System.nanoTime() + (timeoutMs * 1_000_000L);
                    while (surfaceSwapCompletedSeq < targetSeq && !r.stopping
                            && (simulateBlockedRenderSwapForTest || r.renderLoop.isRendererThreadAlive())) {
                        long remainingNs = deadlineNs - System.nanoTime();
                        if (remainingNs <= 0L) {
                            break;
                        }
                        try {
                            surfaceSwitchLock.wait(Math.max(1L, (remainingNs + 999_999L) / 1_000_000L));
                        } catch (InterruptedException e) {
                            Thread.currentThread().interrupt();
                            break;
                        }
                    }
                    if (surfaceSwapCompletedSeq < targetSeq) {
                        r.backgroundSuspended = true;
                        r.recreateCodecOnResume = true;
                        pendingTargetSurface = null;
                        pendingSurfaceSwapRequested = false;
                        r.setRenderTargetDirect(null);
                        LimeLog.warning("Surface detach timed out after " + timeoutMs
                                + "ms; enforcing backgroundSuspended + recreateCodecOnResume");
                    }
                }
                return;
            }
            pendingSurfaceSwapRequested = false;
            pendingTargetSurface = null;
            r.recreateCodecOnResume = true;
            r.setRenderTargetDirect(null);
            surfaceSwitchLock.notifyAll();
        }
    }

    void attachSurface(Surface newSurface, MediaCodecRecoveryCoordinator recovery) {
        if (r.stopping || newSurface == null || !newSurface.isValid()) {
            return;
        }
        int gen;
        synchronized (surfaceSwitchLock) {
            if (!r.backgroundSuspended && !r.recreateCodecOnResume && r.videoDecoder != null
                    && activeOutputSurface == newSurface && newSurface.isValid()) {
                r.requestDecoderSurfaceRate(newSurface);
                return;
            }
            r.setRenderTargetDirect(newSurface);
            r.setForegroundDirect(true);
            recovery.resetAttemptsAndInitialException();
            this.activeOutputSurface = newSurface;

            if (r.videoDecoder != null) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                        && !r.recreateCodecOnResume
                        && r.renderLoop.isRendererThreadAlive()) {
                    pendingTargetSurface = newSurface;
                    pendingSurfaceIsPlaceholder = false;
                    pendingSurfaceSwapRequested = true;
                    surfaceSwapRequestSeq++;
                } else {
                    pendingSurfaceSwapRequested = false;
                    pendingTargetSurface = null;
                    recovery.scheduleReset();
                    r.renderLoop.postChoreographerRecovery();
                }
            } else if (r.videoFormat != 0) {
                // Previous recovery released videoDecoder while Surface was invalid; schedule full rebuild now
                pendingSurfaceSwapRequested = false;
                pendingTargetSurface = null;
                recovery.scheduleReset();
                r.renderLoop.postChoreographerRecovery();
            } else {
                pendingSurfaceSwapRequested = false;
                pendingTargetSurface = null;
                r.requestDecoderSurfaceRate(newSurface);
            }
            r.recreateCodecOnResume = false;
            r.needIdrOnResume = true;
            gen = resumeGeneration.incrementAndGet();
            r.backgroundSuspended = false;
            surfaceSwitchLock.notifyAll();
        }
        if (r.vsyncFramePacer != null) {
            r.vsyncFramePacer.reset();
        }
        r.renderLoop.resumeChoreographerIfNeeded();
        triggerProactiveIdrRequest(true);
        scheduleResumeIdrRetries(gen);
        if (r.perfHintController != null) {
            r.perfHintController.resumeForForeground();
        }
    }

    void notifyVideoForeground(
            @Nullable Surface currentSurface,
            MediaCodecRecoveryCoordinator recovery
    ) {
        r.setForegroundDirect(true);
        if (r.stopping) {
            return;
        }
        if (currentSurface != null && currentSurface.isValid()) {
            if (r.backgroundSuspended || r.recreateCodecOnResume || r.videoDecoder == null) {
                attachSurface(currentSurface, recovery);
                return;
            }
            r.renderLoop.requestFlushQueuedOutputsOnResume();
            r.needIdrOnResume = true;
            int gen = resumeGeneration.incrementAndGet();
            triggerProactiveIdrRequest(true);
            scheduleResumeIdrRetries(gen);
        }
        if (r.perfHintController != null) {
            r.perfHintController.resumeForForeground();
        }
    }

    void notifyVideoBackground(boolean forceDetachSurface) {
        r.setForegroundDirect(false);
        if (forceDetachSurface && Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            detachSurfaceForBackground();
        }
    }

    void triggerProactiveIdrRequest(boolean force) {
        long nowMs = SystemClock.uptimeMillis();
        long lastMs = lastProactiveIdrRequestMs;
        if (force || lastMs == 0L || (nowMs - lastMs >= IDR_RETRY_INTERVAL_MS)) {
            lastProactiveIdrRequestMs = (nowMs == 0L) ? 1L : nowMs;
            try {
                long handle = r.vspClientHandle;
                if (handle > 0) {
                    com.limelight.vibe.VibeQuicNativeBridge.nativeRequestVideoRepair(handle);
                } else {
                    MoonBridge.requestIdrFrame();
                }
            } catch (Throwable ignored) {
            }
        }
    }

    private void scheduleResumeIdrRetries(final int expectedGen) {
        Runnable retryTask = () -> {
            if (!r.stopping && !r.backgroundSuspended && r.needIdrOnResume
                    && resumeGeneration.get() == expectedGen) {
                triggerProactiveIdrRequest(true);
            }
        };
        mainLooperHandler.postDelayed(retryTask, 150L);
        mainLooperHandler.postDelayed(retryTask, 350L);
    }

    void prepareForStop() {
        synchronized (surfaceSwitchLock) {
            r.stopping = true;
            pendingSurfaceSwapRequested = false;
            pendingTargetSurface = null;
            surfaceSwitchLock.notifyAll();
        }
        mainLooperHandler.removeCallbacksAndMessages(null);
    }

    void cleanupPlaceholderSurface() {
        synchronized (surfaceSwitchLock) {
            releasePlaceholderSurfaceLocked();
        }
    }

    private boolean ensurePlaceholderSurfaceLocked() {
        if (placeholderSurface != null && placeholderSurface.isValid()) {
            return true;
        }
        try {
            releasePlaceholderSurfaceLocked();
            placeholderSurfaceTexture = new SurfaceTexture(0);
            try {
                placeholderSurfaceTexture.detachFromGLContext();
            } catch (Throwable ignored) {
            }
            placeholderSurfaceTexture.setDefaultBufferSize(16, 16);
            placeholderSurface = new Surface(placeholderSurfaceTexture);
            return placeholderSurface.isValid();
        } catch (Throwable t) {
            LimeLog.warning("Placeholder surface allocation failed: " + t.getMessage());
            releasePlaceholderSurfaceLocked();
            return false;
        }
    }

    private void releasePlaceholderSurfaceLocked() {
        if (placeholderSurface != null) {
            try {
                placeholderSurface.release();
            } catch (Throwable ignored) {
            }
            placeholderSurface = null;
        }
        if (placeholderSurfaceTexture != null) {
            try {
                placeholderSurfaceTexture.release();
            } catch (Throwable ignored) {
            }
            placeholderSurfaceTexture = null;
        }
    }
}
