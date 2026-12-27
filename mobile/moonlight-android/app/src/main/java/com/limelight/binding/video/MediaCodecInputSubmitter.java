package com.limelight.binding.video;

import android.annotation.SuppressLint;
import android.media.MediaCodec;
import android.net.TrafficStats;
import android.os.AsyncTask;
import android.os.Build;
import android.os.Process;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.TrafficStatsHelper;

import org.jcodec.codecs.h264.io.model.SeqParameterSet;

import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * MediaCodec input buffer dequeue/queue pipeline, CSD ({@code VPS}/{@code SPS}/{@code PPS})
 * assembly, H.264 SPS patching/replay, resume IDR gatekeeper, and synchronized 1-second
 * performance HUD snapshot rotator extracted from {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecInputSubmitter {

    private static final boolean FRAME_RENDER_TIME_ONLY = false;

    private final MediaCodecDecoderRenderer r;
    private final ArrayList<byte[]> vpsBuffers = new ArrayList<>();
    private final ArrayList<byte[]> spsBuffers = new ArrayList<>();
    private final ArrayList<byte[]> ppsBuffers = new ArrayList<>();
    private final VideoStats lastWindowVideoStats = new VideoStats();
    private final VideoStats combinedWindowVideoStats = new VideoStats();
    private final VideoStatsFps scratchVideoStatsFps = new VideoStatsFps();

    private final AtomicBoolean inSubmitDecodeUnit = new AtomicBoolean(false);
    private final AtomicBoolean netStatsSampleInFlight = new AtomicBoolean(false);

    private ByteBuffer[] legacyInputBuffers;
    private int nextInputBufferIndex = -1;
    private ByteBuffer nextInputBuffer;
    private boolean submittedCsd;
    private int handledResumeGeneration = 0;
    private int pendingIdrCsdFrameNumber = -1;
    private volatile int lastDroppedFrameNumber = -1;
    private long lastTimestampUs;
    private int lastFrameNumber;
    private int lastQuality;
    private long lastQualityHandle;
    private int lastPictureNumber;
    private boolean havePicture;
    private boolean inputThreadPriorityBoosted = false;
    private volatile long latestSampledNetBytes = TrafficStats.UNSUPPORTED;
    private long lastNetDataNum;

    boolean needsSpsBitstreamFixup;
    boolean isExynos4;
    boolean constrainedHighProfile;
    boolean needsBaselineSpsHack;
    private SeqParameterSet savedSps;

    private volatile float minDecodeTime = Float.MAX_VALUE;
    private volatile VideoPerfHudFormatter.PerfHudSnapshot minDecodeTimeSnapshot;

    MediaCodecInputSubmitter(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    boolean isInSubmitDecodeUnit() {
        return inSubmitDecodeUnit.get();
    }

    @SuppressWarnings("deprecation")
    void onDecoderConfigured(MediaCodec videoDecoder) {
        submittedCsd = false;
        pendingIdrCsdFrameNumber = -1;
        lastTimestampUs = 0L;
        vpsBuffers.clear();
        spsBuffers.clear();
        ppsBuffers.clear();
        r.resetProactiveIdrThrottle();
        if (videoDecoder != null && Build.VERSION.SDK_INT < Build.VERSION_CODES.LOLLIPOP) {
            legacyInputBuffers = videoDecoder.getInputBuffers();
        }
    }

    void onQuiescedForRecovery() {
        nextInputBuffer = null;
        nextInputBufferIndex = -1;
    }

    void onDecoderFlushed() {
        if (r.vspClientHandle > 0) r.vspOutputs.clear();
        submittedCsd = false;
        pendingIdrCsdFrameNumber = -1;
        vpsBuffers.clear();
        spsBuffers.clear();
        ppsBuffers.clear();
        r.resetProactiveIdrThrottle();
    }

    private boolean hasCompleteCsdBuffersForFormat() {
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0) {
            return !spsBuffers.isEmpty() && !ppsBuffers.isEmpty();
        }
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) {
            return !vpsBuffers.isEmpty() && !spsBuffers.isEmpty() && !ppsBuffers.isEmpty();
        }
        return true;
    }

    Boolean performanceWasTracked() {
        return minDecodeTime < Float.MAX_VALUE;
    }

    @SuppressLint("DefaultLocale")
    String getMinDecoderLatency() {
        return String.format("%1$.2f", minDecodeTime);
    }

    String getMinDecoderLatencyFullLog() {
        VideoPerfHudFormatter.PerfHudSnapshot snap = minDecodeTimeSnapshot;
        if (snap != null && r.context != null) {
            return snap.format(r.context);
        }
        return "";
    }

    int submitDecodeUnit(
            byte[] decodeUnitData,
            int decodeUnitLength,
            int decodeUnitType,
            int frameNumber,
            int frameType,
            char frameHostProcessingLatency,
            long receiveTimeMs,
            long enqueueTimeMs
    ) {
        if (!inputThreadPriorityBoosted) {
            inputThreadPriorityBoosted = true;
            try {
                Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY);
            } catch (Throwable ignored) {
            }
            if (r.perfHintController != null) {
                r.perfHintController.registerInputThread();
            }
        }
        inSubmitDecodeUnit.set(true);
        try {
            return submitDecodeUnitInternal(decodeUnitData, decodeUnitLength, decodeUnitType,
                    frameNumber, frameType, frameHostProcessingLatency, receiveTimeMs, enqueueTimeMs);
        } finally {
            inSubmitDecodeUnit.set(false);
        }
    }

    private int submitDecodeUnitInternal(
            byte[] decodeUnitData,
            int decodeUnitLength,
            int decodeUnitType,
            int frameNumber,
            int frameType,
            char frameHostProcessingLatency,
            long receiveTimeMs,
            long enqueueTimeMs
    ) {
        if (r.stopping) {
            return MoonBridge.DR_OK;
        }
        // Dekker sequential-consistency barrier: inSubmitDecodeUnit.set(true) was published BEFORE
        // reading isCodecRecoveryPending(). Checking recovery here on the very first line before
        // touching nextInputBuffer or vps/sps/ppsBuffers eliminates concurrent mutation with T_Render.
        if (r.isCodecRecoveryPending()) {
            r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD);
            r.needIdrOnResume = true;
            pendingIdrCsdFrameNumber = -1;
            if (r.stopping) {
                return MoonBridge.DR_OK;
            }
        }

        if (r.backgroundSuspended) {
            if (nextInputBuffer != null) {
                nextInputBuffer.clear();
            }
            lastDroppedFrameNumber = frameNumber;
            lastFrameNumber = frameNumber;
            havePicture = false;
            synchronized (r.videoStatsLock) {
                r.activeWindowVideoStats.measurementStartTimestamp = SystemClock.uptimeMillis();
            }
            return MoonBridge.DR_OK;
        }

        int currentGen = r.getResumeGeneration();
        if (handledResumeGeneration != currentGen) {
            handledResumeGeneration = currentGen;
            havePicture = false;
            if (nextInputBuffer != null) {
                nextInputBuffer.clear();
            }
            vpsBuffers.clear();
            spsBuffers.clear();
            ppsBuffers.clear();
            pendingIdrCsdFrameNumber = -1;
            submittedCsd = false;
            r.needIdrOnResume = true;
        }

        if (r.needIdrOnResume) {
            if (frameType != MoonBridge.FRAME_TYPE_IDR || frameNumber == lastDroppedFrameNumber) {
                lastDroppedFrameNumber = frameNumber;
                lastFrameNumber = frameNumber;
                r.triggerProactiveIdrRequest(false);
                return decodeUnitType == MoonBridge.BUFFER_TYPE_PICDATA
                        ? MoonBridge.DR_NEED_IDR
                        : MoonBridge.DR_OK;
            }
            if (decodeUnitType != MoonBridge.BUFFER_TYPE_PICDATA) {
                if (pendingIdrCsdFrameNumber != frameNumber) {
                    vpsBuffers.clear();
                    spsBuffers.clear();
                    ppsBuffers.clear();
                    pendingIdrCsdFrameNumber = frameNumber;
                }
            } else {
                boolean csdComplete;
                if ((r.videoFormat & (MoonBridge.VIDEO_FORMAT_MASK_H264 | MoonBridge.VIDEO_FORMAT_MASK_H265)) != 0) {
                    csdComplete = (pendingIdrCsdFrameNumber == frameNumber) && hasCompleteCsdBuffersForFormat();
                } else {
                    csdComplete = true;
                }
                if (!csdComplete) {
                    lastDroppedFrameNumber = frameNumber;
                    pendingIdrCsdFrameNumber = -1;
                    vpsBuffers.clear();
                    spsBuffers.clear();
                    ppsBuffers.clear();
                    r.triggerProactiveIdrRequest(false);
                    return MoonBridge.DR_NEED_IDR;
                }
            }
        } else if (decodeUnitType == MoonBridge.BUFFER_TYPE_PICDATA
                && !submittedCsd
                && !hasCompleteCsdBuffersForFormat()) {
            // Codec CSD was reset (e.g. setHdrMode / restart) and a non-IDR or CSD-less PICDATA arrived
            r.needIdrOnResume = true;
            lastDroppedFrameNumber = frameNumber;
            lastFrameNumber = frameNumber;
            pendingIdrCsdFrameNumber = -1;
            r.triggerProactiveIdrRequest(false);
            return MoonBridge.DR_NEED_IDR;
        }

        if (lastFrameNumber == 0) {
            synchronized (r.videoStatsLock) {
                r.activeWindowVideoStats.measurementStartTimestamp = SystemClock.uptimeMillis();
            }
        }
        // Flip before adding a gap. Count the gap and the first picture
        // after it in the same window, even when the IDR has several CSD units.
        maybeFlipPerfStatsWindow();
        if (lastFrameNumber != frameNumber && frameType == MoonBridge.FRAME_TYPE_IDR) {
            vpsBuffers.clear();
            spsBuffers.clear();
            ppsBuffers.clear();
        }
        lastFrameNumber = frameNumber;

        boolean csdSubmittedForThisFrame = false;
        if (frameType == MoonBridge.FRAME_TYPE_IDR) {
            if (decodeUnitType == MoonBridge.BUFFER_TYPE_SPS
                    && (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0) {
                r.numSpsIn++;
                H264SpsBitstreamPatcher.PatchOutcome outcome = H264SpsBitstreamPatcher.patchSpsNalu(
                        decodeUnitData, decodeUnitLength, r.initialWidth, r.initialHeight, r.refreshRate,
                        r.refFrameInvalidationActive, r.hevcDecoder != null || r.av1Decoder != null,
                        needsSpsBitstreamFixup, isExynos4, needsBaselineSpsHack, constrainedHighProfile);
                if (outcome.baselineSavedSps != null) {
                    savedSps = outcome.baselineSavedSps;
                }
                spsBuffers.add(outcome.patchedSpsNalu);
                return MoonBridge.DR_OK;
            } else if (decodeUnitType == MoonBridge.BUFFER_TYPE_VPS) {
                r.numVpsIn++;
                vpsBuffers.add(Arrays.copyOf(decodeUnitData, decodeUnitLength));
                return MoonBridge.DR_OK;
            } else if (decodeUnitType == MoonBridge.BUFFER_TYPE_SPS) {
                r.numSpsIn++;
                spsBuffers.add(Arrays.copyOf(decodeUnitData, decodeUnitLength));
                return MoonBridge.DR_OK;
            } else if (decodeUnitType == MoonBridge.BUFFER_TYPE_PPS) {
                r.numPpsIn++;
                ppsBuffers.add(Arrays.copyOf(decodeUnitData, decodeUnitLength));
                return MoonBridge.DR_OK;
            } else if ((r.videoFormat & (MoonBridge.VIDEO_FORMAT_MASK_H264 | MoonBridge.VIDEO_FORMAT_MASK_H265)) != 0) {
                if ((!submittedCsd && (!r.fusedIdrFrame || needsBaselineSpsHack)) || !r.fusedIdrFrame) {
                    if (!fetchNextInputBuffer()) {
                        return MoonBridge.DR_NEED_IDR;
                    }
                    putCachedCsdBuffers(nextInputBuffer);
                    if (!queueNextInputBuffer(0, MediaCodec.BUFFER_FLAG_CODEC_CONFIG)) {
                        return MoonBridge.DR_NEED_IDR;
                    }
                    csdSubmittedForThisFrame = true;
                    submittedCsd = true;
                    if (needsBaselineSpsHack) {
                        needsBaselineSpsHack = false;
                        if (!replaySps()) {
                            return MoonBridge.DR_NEED_IDR;
                        }
                    }
                }
            }
        }

        synchronized (r.videoStatsLock) {
            if (frameHostProcessingLatency != 0) {
                if (r.activeWindowVideoStats.minHostProcessingLatency != 0) {
                    r.activeWindowVideoStats.minHostProcessingLatency =
                            (char) Math.min(r.activeWindowVideoStats.minHostProcessingLatency, frameHostProcessingLatency);
                } else {
                    r.activeWindowVideoStats.minHostProcessingLatency = frameHostProcessingLatency;
                }
                r.activeWindowVideoStats.framesWithHostProcessingLatency += 1;
            }
            r.activeWindowVideoStats.maxHostProcessingLatency =
                    (char) Math.max(r.activeWindowVideoStats.maxHostProcessingLatency, frameHostProcessingLatency);
            r.activeWindowVideoStats.totalHostProcessingLatency += frameHostProcessingLatency;
            if (havePicture) r.activeWindowVideoStats.recordGap(lastPictureNumber, frameNumber);
            lastPictureNumber = frameNumber;
            havePicture = true;
            r.activeWindowVideoStats.totalFramesReceived++;
            r.activeWindowVideoStats.totalFrames++;
            r.swipe.record(r.activeWindowVideoStats, false);

            if (!FRAME_RENDER_TIME_ONLY) {
                r.activeWindowVideoStats.totalTimeMs += enqueueTimeMs - receiveTimeMs;
            }
        }

        if (!fetchNextInputBuffer()) {
            return MoonBridge.DR_NEED_IDR;
        }

        int codecFlags = 0;
        if (frameType == MoonBridge.FRAME_TYPE_IDR) {
            codecFlags |= MediaCodec.BUFFER_FLAG_SYNC_FRAME;
            if (r.fusedIdrFrame && !csdSubmittedForThisFrame) {
                putCachedCsdBuffers(nextInputBuffer);
                submittedCsd = true;
            }
        }

        long timestampUs = enqueueTimeMs * 1000L;
        if (timestampUs <= lastTimestampUs) {
            timestampUs = lastTimestampUs + 1;
        }
        lastTimestampUs = timestampUs;
        r.numFramesIn++;

        if (decodeUnitLength > nextInputBuffer.limit() - nextInputBuffer.position()) {
            IllegalArgumentException exception = new IllegalArgumentException(
                    "Decode unit length " + decodeUnitLength + " too large for input buffer " + nextInputBuffer.limit());
            r.notifyFatalCrash(exception);
            throw new MediaCodecDecoderRenderer.RendererException(r, exception);
        }

        nextInputBuffer.put(decodeUnitData, 0, decodeUnitLength);

        final VspGpuPresenter presenter = r.presenter;
        if (presenter != null) presenter.noteInput(timestampUs,frameNumber);
        if (!queueNextInputBuffer(timestampUs, codecFlags)) {
            if (r.needIdrOnResume) {
                pendingIdrCsdFrameNumber = -1;
                r.triggerProactiveIdrRequest(true);
                return MoonBridge.DR_NEED_IDR;
            }
            return MoonBridge.DR_NEED_IDR;
        }

        if (r.needIdrOnResume && frameType == MoonBridge.FRAME_TYPE_IDR) {
            r.needIdrOnResume = false;
            lastDroppedFrameNumber = -1;
            pendingIdrCsdFrameNumber = -1;
        }
        return MoonBridge.DR_OK;
    }

    private boolean fetchNextInputBuffer() {
        if (r.isCodecRecoveryPending()) {
            r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD);
            return false;
        }
        if (nextInputBuffer != null) {
            return true;
        }

        long startTime = SystemClock.uptimeMillis();
        boolean codecRecovered;
        try {
            while (nextInputBufferIndex < 0 && !r.stopping && !r.backgroundSuspended
                    && !r.isCodecRecoveryPending()) {
                MediaCodec decoder = r.videoDecoder;
                if (decoder == null) {
                    return false;
                }
                nextInputBufferIndex = decoder.dequeueInputBuffer(10000);
            }
            if (nextInputBufferIndex >= 0) {
                MediaCodec decoder = r.videoDecoder;
                if (decoder == null) {
                    nextInputBufferIndex = -1;
                    return false;
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                    nextInputBuffer = decoder.getInputBuffer(nextInputBufferIndex);
                    if (nextInputBuffer == null) {
                        nextInputBufferIndex = -1;
                    }
                } else {
                    if (legacyInputBuffers == null || nextInputBufferIndex >= legacyInputBuffers.length) {
                        nextInputBufferIndex = -1;
                        return false;
                    }
                    nextInputBuffer = legacyInputBuffers[nextInputBufferIndex];
                    nextInputBuffer.clear();
                }
            }
        } catch (IllegalStateException e) {
            r.handleDecoderException(e);
            return false;
        } finally {
            codecRecovered = r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD);
        }

        if (codecRecovered) {
            return false;
        }

        int deltaMs = (int) (SystemClock.uptimeMillis() - startTime);
        if (deltaMs >= 20) {
            LimeLog.warning("Dequeue input buffer ran long: " + deltaMs + " ms");
        }
        if (nextInputBuffer == null) {
            if (deltaMs >= 5000 && !r.hasPendingInitialException()) {
                MediaCodecDecoderRenderer.DecoderHungException hung =
                        new MediaCodecDecoderRenderer.DecoderHungException(deltaMs);
                r.notifyFatalCrash(hung);
                throw new MediaCodecDecoderRenderer.RendererException(r, hung);
            }
            return false;
        }
        return true;
    }

    private boolean queueNextInputBuffer(long timestampUs, int codecFlags) {
        boolean codecRecovered;
        final boolean picture = r.vspClientHandle > 0 && (codecFlags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0;
        try {
            MediaCodec decoder = r.videoDecoder;
            if (decoder == null || nextInputBuffer == null || nextInputBufferIndex < 0) {
                nextInputBufferIndex = -1;
                nextInputBuffer = null;
                return false;
            }
            // Publish the PTS mapping before the driver can wake the output thread.
            if (picture) {
                r.vspOutputs.input(timestampUs, lastFrameNumber);
            }
            r.recordEnqueueTimeNs(timestampUs, codecFlags);
            decoder.queueInputBuffer(
                    nextInputBufferIndex, 0, nextInputBuffer.position(), timestampUs, codecFlags);
            nextInputBufferIndex = -1;
            nextInputBuffer = null;
        } catch (IllegalStateException e) {
            if (picture) r.vspOutputs.reject(timestampUs);
            if (r.handleDecoderException(e)) {
                nextInputBuffer.clear();
            } else {
                nextInputBufferIndex = -1;
                nextInputBuffer = null;
            }
            return false;
        } finally {
            codecRecovered = r.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD);
        }
        // The next input can block for several refresh periods. It has no
        // bearing on a frame already accepted by MediaCodec.
        return !codecRecovered;
    }

    private void putCachedCsdBuffers(ByteBuffer dst) {
        for (byte[] vpsBuffer : vpsBuffers) {
            dst.put(vpsBuffer);
        }
        for (byte[] spsBuffer : spsBuffers) {
            dst.put(spsBuffer);
        }
        for (byte[] ppsBuffer : ppsBuffers) {
            dst.put(ppsBuffer);
        }
    }

    private boolean replaySps() {
        if (!fetchNextInputBuffer() || savedSps == null) {
            return false;
        }
        H264SpsBitstreamPatcher.writeHighProfileReplayInto(
                nextInputBuffer, savedSps, constrainedHighProfile);
        savedSps = null;
        return queueNextInputBuffer(0, MediaCodec.BUFFER_FLAG_CODEC_CONFIG);
    }

    @SuppressWarnings("deprecation")
    private void triggerAsyncNetBytesSample() {
        if (netStatsSampleInFlight.compareAndSet(false, true)) {
            AsyncTask.THREAD_POOL_EXECUTOR.execute(() -> {
                try {
                    int uid = Process.myUid();
                    long rx = TrafficStatsHelper.getPackageRxBytes(uid);
                    if (rx != TrafficStats.UNSUPPORTED) {
                        latestSampledNetBytes = rx + TrafficStatsHelper.getPackageTxBytes(uid);
                    }
                } catch (Throwable ignored) {
                } finally {
                    netStatsSampleInFlight.set(false);
                }
            });
        }
    }

    VideoStats getReusableCombinedWindowStatsForTest() {
        synchronized (r.videoStatsLock) {
            return combinedWindowVideoStats;
        }
    }

    // VDP1 never enters MediaCodec. Tick the same window on patch-only
    // streams without inflating decoded frames or changing loss accounting.
    void noteDesktopUpdate(boolean submitted) {
        if (submitted && !r.backgroundSuspended && !r.stopping) r.progress.presented();
        if (r.backgroundSuspended || r.stopping || r.prefs == null ||
                !(r.prefs.enablePerfOverlay || r.prefs.enablePerfLogging)) return;
        synchronized (r.videoStatsLock) {
            if (submitted) r.activeWindowVideoStats.desktopSubmitted++;
            else r.activeWindowVideoStats.desktopUpdates++;
            r.swipe.record(r.activeWindowVideoStats, submitted);
        }
        // Only the input worker samples the transport and advances the window.
        if (!submitted) maybeFlipPerfStatsWindow();
    }

    void noteIdleStats() {
        if (lastFrameNumber != 0 && !r.stopping && !r.backgroundSuspended && r.prefs != null
                && (r.prefs.enablePerfOverlay || r.prefs.enablePerfLogging || lastQuality != 0)) maybeFlipPerfStatsWindow();
    }

    private void maybeFlipPerfStatsWindow() {
        final long nowMs = SystemClock.uptimeMillis();
        final boolean trackHud = r.prefs != null && (r.prefs.enablePerfOverlay || r.prefs.enablePerfLogging);
        VideoPerfHudFormatter.PerfHudSnapshot hudSnapshot = null;

        synchronized (r.videoStatsLock) {
            if (nowMs < r.activeWindowVideoStats.measurementStartTimestamp + 1000) {
                return;
            }
            r.swipe.finishWindow(r.activeWindowVideoStats);
            if (trackHud) {
                combinedWindowVideoStats.clear();
                combinedWindowVideoStats.add(lastWindowVideoStats);
                combinedWindowVideoStats.add(r.activeWindowVideoStats);
                VideoStatsFps fps = combinedWindowVideoStats.getFps(scratchVideoStatsFps);
                String decoder = VideoPerfHudFormatter.resolveDecoderName(
                        r.videoFormat, r.avcDecoder, r.hevcDecoder, r.av1Decoder);
                float decodeTimeMs = combinedWindowVideoStats.meanDecodeMs();
                long handle = r.vspClientHandle;
                long rttInfo = handle > 0 ?
                        com.limelight.vibe.VibeQuicNativeBridge.nativeNetworkTiming(handle) :
                        MoonBridge.getEstimatedRttInfo();

                triggerAsyncNetBytesSample();
                long netData = latestSampledNetBytes;
                long prevNetData = lastNetDataNum;
                if (netData != TrafficStats.UNSUPPORTED) {
                    lastNetDataNum = netData;
                }

                hudSnapshot = new VideoPerfHudFormatter.PerfHudSnapshot(
                        r.prefs.enablePerfOverlayLite,
                        r.initialWidth,
                        r.initialHeight,
                        decoder,
                        combinedWindowVideoStats,
                        fps,
                        rttInfo, handle > 0,
                        prevNetData,
                        netData, handle > 0 ?
                        com.limelight.vibe.VibeQuicNativeBridge.nativeMediaLoss(handle) : -1L);
                if (combinedWindowVideoStats.decoderSamples > 0 && minDecodeTime > decodeTimeMs
                        && (int) fps.totalFps == (int) r.prefs.fps) {
                    minDecodeTime = decodeTimeMs;
                    minDecodeTimeSnapshot = hudSnapshot;
                }
            }
            r.globalVideoStats.add(r.activeWindowVideoStats);
            lastWindowVideoStats.copy(r.activeWindowVideoStats);
            r.activeWindowVideoStats.clear();
            r.activeWindowVideoStats.measurementStartTimestamp = nowMs;
        }

        // Reuse the one-second stats boundary. No overlay, traffic accounting,
        // tracing or extra network requests are required for warnings.
        long handle = r.vspClientHandle;
        if (handle > 0 && r.perfListener != null && r.prefs != null) {
            int quality = !r.prefs.disableWarnings && com.limelight.vibe.VibeQuicNativeBridge.isNativeLoaded()
                    ? com.limelight.vibe.VibeQuicNativeBridge.nativeStreamQuality(handle) : 0;
            if (quality != lastQuality || (quality != 0 && lastQualityHandle != handle)) {
                r.perfListener.onStreamQuality(handle, quality);
                lastQuality = quality;
            }
            lastQualityHandle = handle;
        }
        if (hudSnapshot != null && r.prefs != null && r.prefs.enablePerfOverlay && r.perfListener != null) {
            r.perfListener.onPerfSnapshot(r.context, hudSnapshot);
        }
    }
}
