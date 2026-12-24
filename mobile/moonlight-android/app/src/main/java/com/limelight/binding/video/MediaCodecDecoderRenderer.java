package com.limelight.binding.video;

import android.app.Activity;
import android.content.Context;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.view.Choreographer;
import android.view.Surface;

import com.limelight.LimeLog;
import com.limelight.StreamDisplayRate;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.vibe.VibeVsyncFramePacer;

import java.io.IOException;
import java.util.Arrays;
import java.util.concurrent.locks.ReentrantLock;

public class MediaCodecDecoderRenderer extends VideoDecoderRenderer implements Choreographer.FrameCallback {

    private static final boolean USE_FRAME_RENDER_TIME = false;
    private static final int PTS_RING_MASK = 63;

    static final int CR_FLAG_INPUT_THREAD = 0x1;
    static final int CR_FLAG_RENDER_THREAD = 0x2;
    static final int CR_FLAG_CHOREOGRAPHER = 0x4;

    private final boolean preferLowerDelays;
    private final boolean forceTightThresholds;
    final VspOutputTracker vspOutputs = new VspOutputTracker();
    public final VspFrameProgress progress = new VspFrameProgress();
    final SwipeIntervals swipe = new SwipeIntervals();
    public void noteFingerMotion(boolean moving) { swipe.finger(moving ? System.nanoTime() : 0L); }
    private final long[] ringPtsUs = new long[PTS_RING_MASK + 1];
    private final long[] ringEnqueueNs = new long[PTS_RING_MASK + 1];
    private final Object ptsRingLock = new Object();
    private volatile long lastInputQueuedNs = 0L;

    MediaCodecInfo avcDecoder;
    MediaCodecInfo hevcDecoder;
    MediaCodecInfo av1Decoder;

    final Context context;
    MediaCodec videoDecoder;
    boolean adaptivePlayback;
    boolean directSubmit;
    boolean fusedIdrFrame;
    private boolean refFrameInvalidationAvc;
    private boolean refFrameInvalidationHevc;
    private boolean refFrameInvalidationAv1;
    private final byte optimalSlicesPerFrame;
    boolean refFrameInvalidationActive;

    int initialWidth;
    int initialHeight;
    private final boolean invertResolution;
    int videoFormat;
    private volatile Surface renderTarget;
    volatile VspGpuPresenter presenter;
    public volatile long vspClientHandle;
    public void bindVspClient(long handle) {
        if (vspClientHandle == handle) return;
        vspOutputs.clear();
        swipe.reset();
        vspClientHandle = handle;
    }
    volatile boolean stopping;

    final ReentrantLock outputSurfaceReleaseLock = new ReentrantLock();
    final Object videoStatsLock = new Object();
    volatile boolean backgroundSuspended;
    volatile boolean needIdrOnResume;
    volatile boolean recreateCodecOnResume;

    final int consecutiveCrashCount;
    final String glRenderer;
    private volatile boolean foreground = true;
    final PerfOverlayListener perfListener;

    MediaFormat inputFormat;
    MediaFormat outputFormat;
    MediaFormat configuredFormat;

    final VideoStats activeWindowVideoStats;
    final VideoStats globalVideoStats;

    int refreshRate;
    final PreferenceConfiguration prefs;

    int numSpsIn;
    int numPpsIn;
    int numVpsIn;
    volatile int numFramesIn;
    volatile int numFramesOut;
    private volatile boolean hasRenderedFrame;
    private volatile Runnable firstPicture;
    public void onFirstPicture(Runnable ready) { firstPicture = ready; }
    int targetFps = 0;
    volatile StreamDisplayRate.Request displayRequest = StreamDisplayRate.Request.NONE;
    final SnapdragonPerfHintController perfHintController;
    final MediaCodecOutputRenderLoop renderLoop;
    final MediaCodecInputSubmitter inputSubmitter;
    private final MediaCodecRecoveryCoordinator recoveryCoordinator;
    final MediaCodecSurfaceLifecycleController surfaceLifecycle;
    private final MediaCodecHdrMetadataApplier hdrApplier;
    volatile VibeVsyncFramePacer vsyncFramePacer;
    private boolean ownsVsyncFramePacer = true;
    private volatile Runnable nextFrameRendered;

    public MediaCodecDecoderRenderer(
            Activity activity,
            PreferenceConfiguration prefs,
            CrashListener crashListener,
            int consecutiveCrashCount,
            boolean meteredData,
            boolean requestedHdr,
            boolean invertResolution,
            String glRenderer,
            PerfOverlayListener perfListener
    ) {
        this.context = activity;
        this.prefs = prefs;
        // Applies equally to a fresh connection and a decoder replaced in place.
        preferLowerDelays = prefs == null || prefs.preferLowerDelays
                || prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        forceTightThresholds = prefs != null && prefs.forceTightThresholds;
        this.perfHintController = new SnapdragonPerfHintController(activity);
        this.consecutiveCrashCount = consecutiveCrashCount;
        this.glRenderer = glRenderer;
        this.perfListener = perfListener;
        this.invertResolution = invertResolution;
        this.activeWindowVideoStats = new VideoStats();
        this.globalVideoStats = new VideoStats();

        int fallbackFpsX100 = (prefs != null && prefs.fps > 0) ? Math.round(prefs.fps * 100f) : 6000;
        this.vsyncFramePacer = (activity != null)
                ? VibeVsyncFramePacer.fromContext(activity, fallbackFpsX100)
                : new VibeVsyncFramePacer(VibeVsyncFramePacer.periodNsFromFpsX100(fallbackFpsX100));
        this.renderLoop = new MediaCodecOutputRenderLoop(this);
        this.inputSubmitter = new MediaCodecInputSubmitter(this);
        this.recoveryCoordinator = new MediaCodecRecoveryCoordinator(this, crashListener);
        this.surfaceLifecycle = new MediaCodecSurfaceLifecycleController(this);
        this.hdrApplier = new MediaCodecHdrMetadataApplier();

        avcDecoder = MediaCodecDecoderSelector.findAvcDecoder();
        LimeLog.info(avcDecoder != null ? "Selected AVC decoder: " + avcDecoder.getName() : "No AVC decoder found");
        hevcDecoder = MediaCodecDecoderSelector.findHevcDecoder(
                prefs, requestedHdr, initialWidth, initialHeight, avcDecoder);
        LimeLog.info(hevcDecoder != null ? "Selected HEVC decoder: " + hevcDecoder.getName() : "No HEVC decoder found");
        av1Decoder = MediaCodecDecoderSelector.findAv1Decoder(
                prefs, initialWidth, initialHeight, avcDecoder, hevcDecoder);
        LimeLog.info(av1Decoder != null ? "Selected AV1 decoder: " + av1Decoder.getName() : "No AV1 decoder found");

        int avcOptimalSlices = 0;
        int hevcOptimalSlices = 0;
        int configuredEstHeight = (prefs != null) ? (invertResolution ? prefs.width : prefs.height) : initialHeight;
        if (avcDecoder != null) {
            directSubmit = MediaCodecHelper.decoderCanDirectSubmit(avcDecoder.getName());
            refFrameInvalidationAvc = MediaCodecHelper.decoderSupportsRefFrameInvalidationAvc(
                    avcDecoder.getName(), configuredEstHeight);
            avcOptimalSlices = MediaCodecHelper.getDecoderOptimalSlicesPerFrame(avcDecoder.getName());
        }
        if (hevcDecoder != null) {
            refFrameInvalidationHevc = MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(hevcDecoder);
            hevcOptimalSlices = MediaCodecHelper.getDecoderOptimalSlicesPerFrame(hevcDecoder.getName());
        }
        if (av1Decoder != null) {
            refFrameInvalidationAv1 = MediaCodecHelper.decoderSupportsRefFrameInvalidationAv1(av1Decoder);
        }
        optimalSlicesPerFrame = (byte) Math.max(avcOptimalSlices, hevcOptimalSlices);
        if (consecutiveCrashCount % 2 == 1) {
            refFrameInvalidationAvc = false;
            refFrameInvalidationHevc = false;
            LimeLog.warning("Disabling RFI due to previous crash");
        }
    }

    public void setVsyncFramePacer(VibeVsyncFramePacer externalPacer) {
        if (externalPacer == null || externalPacer == this.vsyncFramePacer) {
            return;
        }
        VibeVsyncFramePacer prev = this.vsyncFramePacer;
        boolean ownedPrev = this.ownsVsyncFramePacer;
        this.vsyncFramePacer = externalPacer;
        this.ownsVsyncFramePacer = false;
        if (ownedPrev && prev != null) {
            prev.release();
        }
    }

    public VibeVsyncFramePacer getVsyncFramePacer() { return vsyncFramePacer; }

    boolean isForceTightThresholds() { return forceTightThresholds; }
    boolean isPreferLowerDelays() { return preferLowerDelays; }
    int getOutputDequeueTimeoutUs() { return preferLowerDelays ? 500 : 2000; }

    long getLastInputQueuedNs() { return lastInputQueuedNs; }

    int getResumeGeneration() { return surfaceLifecycle.getResumeGeneration(); }

    Object getCodecRecoveryMonitor() { return recoveryCoordinator.getMonitor(); }

    boolean isCodecRecoveryPending() { return recoveryCoordinator.isRecoveryPending(); }

    public MediaCodecRecoveryCoordinator getRecoveryCoordinatorForTest() { return recoveryCoordinator; }

    public MediaCodecOutputRenderLoop getRenderLoopForTest() { return renderLoop; }

    public Object getCodecRecoveryMonitorForTest() { return recoveryCoordinator.getMonitor(); }

    public ReentrantLock getOutputSurfaceReleaseLockForTest() { return outputSurfaceReleaseLock; }

    public Object getSurfaceSwitchLockForTest() { return surfaceLifecycle.getSurfaceSwitchLock(); }

    public Surface getRenderTargetForTest() { return surfaceLifecycle.getRenderTargetSnapshot(); }

    public Surface getPendingTargetSurfaceForTest() { return surfaceLifecycle.getPendingTargetSurfaceForTest(); }

    public boolean isBackgroundSuspendedForTest() { return backgroundSuspended; }

    public boolean isRecreateCodecOnResumeForTest() { return recreateCodecOnResume; }

    public boolean isStoppingForTest() { return stopping; }

    public long getLastProactiveIdrRequestMsForTest() { return surfaceLifecycle.getLastProactiveIdrRequestMsForTest(); }

    public void notifyDecoderConfiguredForTest(int formatMask) {
        this.videoFormat = formatMask;
        this.needIdrOnResume = true;
        inputSubmitter.onDecoderConfigured(null);
    }

    public void configureDetachTimeoutSimulationForTest(long timeoutMs, boolean simulateBlockedSwap) {
        surfaceLifecycle.setDetachWaitTimeoutMsForTest(timeoutMs);
        surfaceLifecycle.setSimulateBlockedRenderSwapForTest(simulateBlockedSwap);
    }

    Surface getRenderTargetDirect() { return renderTarget; }

    void setRenderTargetDirect(Surface target) { this.renderTarget = target; }

    void setForegroundDirect(boolean isForeground) { this.foreground = isForeground; }

    boolean hasPendingInitialException() {
        return recoveryCoordinator.hasInitialException();
    }

    void notifyFatalCrash(Exception exception) {
        recoveryCoordinator.notifyFatalCrash(exception);
    }

    boolean hasNullRenderTarget() {
        return renderTarget == null;
    }

    boolean ensureValidRenderTargetForRecovery() {
        return surfaceLifecycle.ensureValidRenderTargetForRecovery();
    }

    void resetProactiveIdrThrottle() {
        surfaceLifecycle.resetProactiveIdrThrottle();
    }

    void deferRecreateCodecOnResume() {
        recreateCodecOnResume = true;
        needIdrOnResume = true;
    }

    public void setDisplayRefreshRequest(StreamDisplayRate.Request request) {
        displayRequest = request;
    }

    void requestDecoderSurfaceRate(Surface surface) {
        if (presenter == null && surface != surfaceLifecycle.getPlaceholderSurface()) displayRequest.apply(surface);
    }

    void recordEnqueueTimeNs(long ptsUs, int codecFlags) {
        if ((codecFlags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
            return;
        }
        long nowNs = System.nanoTime();
        int idx = (int) ((ptsUs ^ (ptsUs >>> 16)) & PTS_RING_MASK);
        synchronized (ptsRingLock) {
            ringPtsUs[idx] = ptsUs;
            ringEnqueueNs[idx] = nowNs;
        }
        lastInputQueuedNs = nowNs;
    }

    long consumeEnqueueDeltaNs(long ptsUs) {
        int idx = (int) ((ptsUs ^ (ptsUs >>> 16)) & PTS_RING_MASK);
        long enqNs = -1L;
        synchronized (ptsRingLock) {
            if (ringPtsUs[idx] == ptsUs) {
                enqNs = ringEnqueueNs[idx];
                ringPtsUs[idx] = Long.MIN_VALUE;
            }
        }
        return enqNs > 0L ? (System.nanoTime() - enqNs) : -1L;
    }

    boolean releaseWithPolicy(int bufferIndex, long frameTimeNanos) {
        MediaCodec decoder = this.videoDecoder;
        if (decoder == null) return false;
        try {
            long now = System.nanoTime();
            boolean immediate = preferLowerDelays && (frameTimeNanos <= now + 300_000L);
            if (immediate || Build.VERSION.SDK_INT < Build.VERSION_CODES.LOLLIPOP) {
                decoder.releaseOutputBuffer(bufferIndex, true);
            } else {
                decoder.releaseOutputBuffer(bufferIndex, frameTimeNanos);
            }
            return true;
        } catch (IllegalStateException | IllegalArgumentException failure) {
            try {
                decoder.releaseOutputBuffer(bufferIndex, true);
                return true;
            } catch (IllegalStateException | IllegalArgumentException ignored) {
                return false;
            }
        }
    }

    void recordFrameRendered() { recordFramesRendered(1); }
    public void setNextFrameRenderedListener(Runnable listener) { this.nextFrameRendered = listener; }
    private void notifyFirstPicture() { Runnable r = firstPicture; firstPicture = null; if (r != null) r.run(); }
    void recordFramesRendered(int count) {
        if (count > 0) {
            progress.presented();
            hasRenderedFrame = true;
            if (firstPicture != null) notifyFirstPicture();
            Runnable next = nextFrameRendered;
            if (next != null) { nextFrameRendered = null; next.run(); }
            synchronized (videoStatsLock) {
                activeWindowVideoStats.totalFramesRendered += count;
                swipe.record(activeWindowVideoStats, true);
            }
        }
    }

    public boolean hasRenderedFrame() { return hasRenderedFrame; }
    public void updateStreamFormat(int width, int height, int fps) {
        recoveryCoordinator.updateStreamFormat(width, height, fps);
    }

    long updateDecodeLatencyStats(long presentationTimeUs) {
        long decNs = consumeEnqueueDeltaNs(presentationTimeUs);
        if (decNs > 0L) {
            if (perfHintController != null) {
                perfHintController.reportDecodeWorkDuration(decNs);
            }
            synchronized (videoStatsLock) {
                activeWindowVideoStats.recordDecode(decNs);
            }
        }
        return decNs;
    }

    void triggerProactiveIdrRequest(boolean force) {
        surfaceLifecycle.triggerProactiveIdrRequest(force);
    }
    public void noteIdleStats() { inputSubmitter.noteIdleStats(); }
    public void noteDesktopUpdate(boolean submitted) { inputSubmitter.noteDesktopUpdate(submitted); }
    public void setRenderTarget(Surface renderTarget) {
        surfaceLifecycle.setRenderTarget(renderTarget);
    }

    boolean hasPendingSurfaceSwap() {
        return surfaceLifecycle.hasPendingSurfaceSwap();
    }

    void awaitBackgroundSurfaceSignal(long timeoutMs) {
        surfaceLifecycle.awaitBackgroundSurfaceSignal(timeoutMs);
    }

    void awaitNullDecoderSignal(long timeoutMs) {
        surfaceLifecycle.awaitNullDecoderSignal(timeoutMs);
    }

    void executePendingSurfaceSwapOnRenderThread() {
        // Global lock hierarchy: codecRecoveryMonitor < outputSurfaceReleaseLock < surfaceSwitchLock
        synchronized (recoveryCoordinator.getMonitor()) {
            outputSurfaceReleaseLock.lock();
            MediaCodecSurfaceLifecycleController.PendingSwapSnapshot swap = null;
            try {
                swap = surfaceLifecycle.pollPendingSwap();
                if (swap == null) {
                    return;
                }
                if (stopping || videoDecoder == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
                    return;
                }
                if (swap.targetSurface == null || !swap.targetSurface.isValid()) {
                    surfaceLifecycle.handleSurfaceSwapFailure(swap.isPlaceholder, recoveryCoordinator);
                    return;
                }
                videoDecoder.setOutputSurface(swap.targetSurface);
                if (!swap.isPlaceholder) {
                    requestDecoderSurfaceRate(swap.targetSurface);
                }
            } catch (Throwable t) {
                boolean placeholder = swap != null && swap.isPlaceholder;
                LimeLog.warning("Render-thread surface swap failed ("
                        + (placeholder ? "placeholder" : "foreground")
                        + "), scheduling codec reset: " + t.getMessage());
                surfaceLifecycle.handleSurfaceSwapFailure(placeholder, recoveryCoordinator);
            } finally {
                if (swap != null) {
                    surfaceLifecycle.markSwapCompleted(swap.swapSeq);
                }
                outputSurfaceReleaseLock.unlock();
            }
        }
    }

    public void detachSurfaceForBackground() {
        surfaceLifecycle.detachSurfaceForBackground();
        VspGpuPresenter.detachWindow(presenter);
    }
    public void attachSurface(Surface newSurface) {
        surfaceLifecycle.attachSurface(VspGpuPresenter.bindWindow(presenter, newSurface), recoveryCoordinator);
    }
    public boolean isHevcSupported() { return hevcDecoder != null; }

    public boolean isAvcSupported() { return avcDecoder != null; }

    public boolean isHevcMain10Hdr10Supported() {
        return MediaCodecDecoderSelector.isHevcMain10Hdr10Supported(hevcDecoder);
    }

    public boolean isAv1Supported() { return av1Decoder != null; }

    public boolean isAv1Main10Supported() {
        return MediaCodecDecoderSelector.isAv1Main10Supported(av1Decoder);
    }

    public int getPreferredColorSpace() {
        boolean rec709 = vspClientHandle > 0 || Build.VERSION.SDK_INT >= Build.VERSION_CODES.O ||
                hevcDecoder != null || av1Decoder != null;
        return rec709 ? MoonBridge.COLORSPACE_REC_709 : MoonBridge.COLORSPACE_REC_601;
    }

    public int getPreferredColorRange() {
        // Only the legacy transport negotiates a full-range SDR stream.
        return vspClientHandle <= 0 && prefs != null && prefs.fullRange
                ? MoonBridge.COLOR_RANGE_FULL : MoonBridge.COLOR_RANGE_LIMITED;
    }

    public void notifyVideoForeground() {
        notifyVideoForeground(null);
    }

    public void notifyVideoForeground(Surface currentSurface) {
        surfaceLifecycle.notifyVideoForeground(VspGpuPresenter.bindWindow(presenter, currentSurface), recoveryCoordinator);
    }

    public void notifyVideoBackground() {
        notifyVideoBackground(false);
    }

    public void notifyVideoBackground(boolean forceDetachSurface) {
        surfaceLifecycle.notifyVideoBackground(forceDetachSurface);
    }

    public boolean isForeground() {
        return foreground;
    }

    public int getActiveVideoFormat() {
        return this.videoFormat;
    }

    void configureAndStartDecoder(MediaFormat format) {
        hdrApplier.applyColorAspectsToFormat(
                format, getActiveVideoFormat(), getPreferredColorRange(), getPreferredColorSpace());
        LimeLog.info("Configuring with format: " + format);
        videoDecoder.configure(format, renderTarget, null, 0);
        requestDecoderSurfaceRate(renderTarget);
        configuredFormat = format;
        needIdrOnResume = true;
        synchronized (ptsRingLock) {
            Arrays.fill(ringPtsUs, Long.MIN_VALUE);
            vspOutputs.clear();
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            inputFormat = videoDecoder.getInputFormat();
            LimeLog.info("Input format: " + inputFormat);
        }
        videoDecoder.setVideoScalingMode(MediaCodec.VIDEO_SCALING_MODE_SCALE_TO_FIT);
        videoDecoder.start();
        inputSubmitter.onDecoderConfigured(videoDecoder);
    }

    private boolean tryConfigureDecoder(
            MediaCodecInfo selectedDecoderInfo,
            MediaFormat format,
            boolean throwOnCodecError
    ) {
        boolean configured = false;
        try {
            videoDecoder = MediaCodec.createByCodecName(selectedDecoderInfo.getName());
            configureAndStartDecoder(format);
            LimeLog.info("Using codec " + selectedDecoderInfo.getName()
                    + " for hardware decoding " + format.getString(MediaFormat.KEY_MIME));
            if (prefs != null && (prefs.enablePerfOverlay || prefs.enablePerfLogging)) {
                LimeLog.info("Video latency settings: " + DecodedOutputDrain.describe(
                        presenter != null, prefs, format));
            }
            configured = true;
        } catch (IllegalArgumentException | IllegalStateException e) {
            if (throwOnCodecError) {
                throw e;
            }
        } catch (IOException e) {
            if (throwOnCodecError) {
                throw new RuntimeException(e);
            }
        } finally {
            if (!configured && videoDecoder != null) {
                videoDecoder.release();
                videoDecoder = null;
            }
        }
        return configured;
    }

    public int initializeDecoder(boolean throwOnCodecError) {
        String mimeType;
        MediaCodecInfo selectedDecoderInfo;
        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0) {
            mimeType = "video/avc";
            selectedDecoderInfo = avcDecoder;
            if (avcDecoder == null || initialWidth > 4096 || initialHeight > 4096) {
                return -1;
            }
            inputSubmitter.needsSpsBitstreamFixup =
                    MediaCodecHelper.decoderNeedsSpsBitstreamRestrictions(selectedDecoderInfo.getName());
            inputSubmitter.needsBaselineSpsHack =
                    MediaCodecHelper.decoderNeedsBaselineSpsHack(selectedDecoderInfo.getName());
            inputSubmitter.constrainedHighProfile =
                    MediaCodecHelper.decoderNeedsConstrainedHighProfile(selectedDecoderInfo.getName());
            inputSubmitter.isExynos4 = MediaCodecHelper.isExynos4Device();
            refFrameInvalidationActive = refFrameInvalidationAvc;
        } else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) {
            mimeType = "video/hevc";
            selectedDecoderInfo = hevcDecoder;
            if (hevcDecoder == null) {
                return -2;
            }
            refFrameInvalidationActive = refFrameInvalidationHevc;
        } else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) {
            mimeType = "video/av01";
            selectedDecoderInfo = av1Decoder;
            if (av1Decoder == null) {
                return -2;
            }
            refFrameInvalidationActive = refFrameInvalidationAv1;
        } else {
            return -3;
        }

        adaptivePlayback = MediaCodecHelper.decoderSupportsAdaptivePlayback(selectedDecoderInfo, mimeType);
        fusedIdrFrame = MediaCodecHelper.decoderSupportsFusedIdrFrame(selectedDecoderInfo, mimeType);
        for (int tryNumber = 0; ; tryNumber++) {
            MediaFormat mediaFormat = hdrApplier.createBaseMediaFormat(
                    mimeType, initialWidth, initialHeight, refreshRate, adaptivePlayback,
                    getActiveVideoFormat(), getPreferredColorRange(), getPreferredColorSpace());
            boolean newFormat = MediaCodecHelper.setDecoderLowLatencyOptions(
                    mediaFormat, selectedDecoderInfo, prefs != null && prefs.enableUltraLowLatency, tryNumber);
            if (tryConfigureDecoder(selectedDecoderInfo, mediaFormat, !newFormat && throwOnCodecError)) {
                break;
            }
            if (!newFormat) {
                return -5;
            }
        }
        return 0;
    }

    @Override
    public int setup(int format, int width, int height, int redrawRate) {
        hasRenderedFrame = false;
        this.targetFps = (redrawRate > 0 ? redrawRate : 60);
        this.initialWidth = invertResolution ? height : width;
        this.initialHeight = invertResolution ? width : height;
        this.videoFormat = format;
        this.refreshRate = redrawRate;
        if (perfHintController != null) {
            perfHintController.configureFrameRate(this.targetFps);
        }
        if (avcDecoder != null && consecutiveCrashCount % 2 == 0) {
            refFrameInvalidationAvc = MediaCodecHelper.decoderSupportsRefFrameInvalidationAvc(
                    avcDecoder.getName(), this.initialHeight);
        }
        return initializeDecoder(false);
    }

    boolean doCodecRecoveryIfRequired(int quiescenceFlag) {
        return recoveryCoordinator.doCodecRecoveryIfRequired(quiescenceFlag);
    }

    boolean handleDecoderException(IllegalStateException e) {
        boolean transientOnly = recoveryCoordinator.handleDecoderException(e);
        if (recoveryCoordinator.isRecoveryPending()) {
            renderLoop.postChoreographerRecovery();
        }
        return transientOnly;
    }

    @Override
    public void doFrame(long frameTimeNanos) {
        renderLoop.doFrame(frameTimeNanos);
    }

    @Override
    public void start() {
        renderLoop.start();
    }

    public void prepareForStop() {
        surfaceLifecycle.prepareForStop();
        stopping = true;
        if (perfHintController != null) {
            perfHintController.shutdown();
        }
        if (ownsVsyncFramePacer && vsyncFramePacer != null) {
            vsyncFramePacer.release();
        }
        renderLoop.prepareForStop();
        recoveryCoordinator.abortForStop();
    }

    @Override
    public void stop() {
        prepareForStop();
        renderLoop.stop();
    }

    @Override
    public void cleanup() {
        try {
            if (videoDecoder != null) {
                videoDecoder.release();
                videoDecoder = null;
            }
        } catch (Throwable ignored) {
        }
        if (perfHintController != null) {
            perfHintController.shutdown();
        }
        if (ownsVsyncFramePacer && vsyncFramePacer != null) {
            vsyncFramePacer.release();
        }
        surfaceLifecycle.cleanupPlaceholderSurface();
    }

    @Override
    public void setHdrMode(boolean enabled, byte[] hdrMetadata) {
        if (hdrApplier.updateHdrMode(enabled, hdrMetadata)) {
            recoveryCoordinator.scheduleRestartForHdrChange();
            renderLoop.postChoreographerRecovery();
            triggerProactiveIdrRequest(true);
        }
    }

    @Override
    public int submitDecodeUnit(
            byte[] decodeUnitData,
            int decodeUnitLength,
            int decodeUnitType,
            int frameNumber,
            int frameType,
            char frameHostProcessingLatency,
            long receiveTimeMs,
            long enqueueTimeMs
    ) {
        return inputSubmitter.submitDecodeUnit(
                decodeUnitData, decodeUnitLength, decodeUnitType,
                frameNumber, frameType, frameHostProcessingLatency, receiveTimeMs, enqueueTimeMs);
    }

    @Override
    public int getCapabilities() {
        int capabilities = MoonBridge.CAPABILITY_SLICES_PER_FRAME(optimalSlicesPerFrame);
        if (refFrameInvalidationAvc) {
            capabilities |= MoonBridge.CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC;
        }
        if (refFrameInvalidationHevc) {
            capabilities |= MoonBridge.CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC;
        }
        if (refFrameInvalidationAv1) {
            capabilities |= MoonBridge.CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1;
        }
        return capabilities;
    }

    public int getAverageEndToEndLatency() {
        synchronized (videoStatsLock) {
            return globalVideoStats.meanTotalMs(!USE_FRAME_RENDER_TIME);
        }
    }

    public int getAverageDecoderLatency() {
        synchronized (videoStatsLock) {
            return Math.round(globalVideoStats.meanDecodeMs());
        }
    }

    public int getAverageDecodeTimeUsClampedU16() {
        synchronized (videoStatsLock) {
            return com.limelight.vibe.VibeProtocolConstants.clampU16DecodeTimeUs(globalVideoStats.meanDecodeUs());
        }
    }

    public Boolean performanceWasTracked() {
        return inputSubmitter.performanceWasTracked();
    }

    public String getMinDecoderLatency() {
        return inputSubmitter.getMinDecoderLatency();
    }

    public String getMinDecoderLatencyFullLog() {
        return inputSubmitter.getMinDecoderLatencyFullLog();
    }

    static class DecoderHungException extends RuntimeException {
        private final int hangTimeMs;

        DecoderHungException(int hangTimeMs) {
            this.hangTimeMs = hangTimeMs;
        }

        @Override
        public String toString() {
            return MediaCodecDiagnosticFormatter.formatDecoderHung(hangTimeMs, super.toString());
        }
    }

    static class RendererException extends RuntimeException {
        private static final long serialVersionUID = 8985937536997012406L;
        protected static final String DELIMITER = MediaCodecDiagnosticFormatter.DELIMITER;
        private final String text;

        RendererException(MediaCodecDecoderRenderer renderer, Exception e) {
            this.text = MediaCodecDiagnosticFormatter.formatRendererException(renderer, e);
        }

        @Override
        public String toString() {
            return text;
        }
    }
}
