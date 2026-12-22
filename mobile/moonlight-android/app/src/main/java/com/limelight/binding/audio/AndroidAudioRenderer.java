package com.limelight.binding.audio;

import android.content.Context;
import android.content.Intent;
import android.media.AudioAttributes;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.media.audiofx.AudioEffect;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;

import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.jni.MoonBridge;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.ShortBuffer;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

public class AndroidAudioRenderer implements AudioRenderer {

    private static final int TARGET_LOW_LATENCY_BUFFER_MS = 32;
    private static final int FOREGROUND_RESYNC_THRESHOLD_MS = 38;
    private static final int SOFT_DROP_WATERMARK_MS = 42;
    private static final int HARD_FLUSH_WATERMARK_MS = 110;
    private static final int DECLICK_RAMP_FRAMES = 48;
    private static final int FADE_IN_RAMP_FRAMES = 96;
    private static final long ROUTE_REBUILD_RETRY_DELAY_MS = 250L;

    private final Context context;
    private final boolean enableAudioFx;
    private final Object trackLock = new Object();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());

    private volatile AudioTrack track;
    private volatile boolean muted = false;
    private volatile boolean backgrounded = false;
    private volatile boolean cleanedUp = false;
    private final AtomicBoolean pendingForegroundCheck = new AtomicBoolean(false);
    private final AtomicBoolean pendingRouteRebuild = new AtomicBoolean(false);
    private final AtomicBoolean pendingPlayheadReset = new AtomicBoolean(false);
    private final AtomicLong packedAecReference =
            new AtomicLong(packAecReference(0, TARGET_LOW_LATENCY_BUFFER_MS * 1000));
    private final Runnable retryRouteRebuildRunnable = () -> {
        if (!cleanedUp) {
            pendingRouteRebuild.set(true);
        }
    };

    private int channelConfig;
    private int channelCount;
    private int sampleRate;
    private int samplesPerFrame;
    private int bytesPerSampleFrame;

    private ByteBuffer directPcmBuffer;
    private ShortBuffer directShortView;

    // Single-writer playhead accounting fields owned exclusively by the audio playback thread
    // (initialized prior to start() in setup(), and reset via pendingPlayheadReset CAS on playDecodedAudio).
    private long writtenFrames = 0L;
    private long baseHeadFrames = 0L;
    private long lastRawHead = 0L;
    private long headWrapOffset = 0L;
    private int softDropCooldown = 0;
    private boolean needDeclickSplice = false;
    private boolean needSoftFadeIn = true;
    private short[] lastWrittenTailSamples;

    private AudioDeviceCallback routeCallback;

    public AndroidAudioRenderer(Context context, boolean enableAudioFx) {
        this.context = context;
        this.enableAudioFx = enableAudioFx;
    }

    public static long packAecReference(int playedSeq, int latencyUs) {
        long hi = ((long) Math.max(0, playedSeq)) << 32;
        long lo = ((long) Math.max(0, latencyUs)) & 0xFFFFFFFFL;
        return hi | lo;
    }

    public static int unpackPlayedAudioSeq(long packed) {
        return (int) (packed >>> 32);
    }

    public static int unpackEstimatedLatencyUs(long packed) {
        return (int) packed;
    }

    /**
     * Lock-free, zero-syscall snapshot publishing {@code (playedSeq << 32) | (latencyUs & 0xFFFFFFFFL)}
     * from the audio playback thread for full-duplex microphone AEC reference alignment.
     */
    public long getPackedAecReference() {
        return packedAecReference.get();
    }

    private void publishPackedAecReference(long playedFrames) {
        int playedSeq = (samplesPerFrame > 0) ? (int) Math.max(0L, playedFrames / samplesPerFrame) : 0;
        int latencyUs;
        if (sampleRate > 0) {
            long queuedFrames = Math.max(0L, writtenFrames - playedFrames);
            long queuedUs = (queuedFrames * 1_000_000L) / sampleRate;
            latencyUs = (int) Math.min(250_000L, Math.max(8_000L, queuedUs + 10_000L));
        } else {
            latencyUs = TARGET_LOW_LATENCY_BUFFER_MS * 1000;
        }
        packedAecReference.set(packAecReference(playedSeq, latencyUs));
    }

    public void publishPackedAecReferenceForTest(int playedSeq, int latencyUs) {
        packedAecReference.set(packAecReference(playedSeq, latencyUs));
    }

    public boolean isPendingPlayheadResetForTest() {
        return pendingPlayheadReset.get();
    }

    private static void safeSetNativeMute(boolean muted) {
        try {
            MoonBridge.setAudioMutedNative(muted);
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    private static void safeFlushNativeAudio() {
        try {
            MoonBridge.flushPendingAudioNative();
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    public void setMuted(boolean muted) {
        safeSetNativeMute(muted);
        synchronized (trackLock) {
            if (this.muted == muted) {
                return;
            }
            this.muted = muted;
            this.pendingPlayheadReset.set(true);
            this.packedAecReference.set(packAecReference(0, TARGET_LOW_LATENCY_BUFFER_MS * 1000));
            AudioTrack current = this.track;
            if (current != null) {
                try {
                    if (muted) {
                        current.setVolume(0.0f);
                        current.pause();
                        current.flush();
                    } else {
                        safeFlushNativeAudio();
                        current.pause();
                        current.flush();
                        current.setVolume(1.0f);
                        current.play();
                    }
                } catch (IllegalStateException e) {
                    LimeLog.warnRateLimited(LogSubsystem.AUDIO, "AUDIO_MUTE_STATE_ERR",
                            "AudioTrack state transition failed during mute toggle", e);
                    pendingRouteRebuild.set(true);
                }
            }
        }
    }

    public boolean isMuted() {
        return muted;
    }

    public int getCurrentPlayedAudioSeq() {
        return unpackPlayedAudioSeq(packedAecReference.get());
    }

    public int getEstimatedOutputLatencyUs() {
        return unpackEstimatedLatencyUs(packedAecReference.get());
    }

    private boolean isSpatializerActive() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S_V2) {
            return false;
        }
        try {
            AudioManager am = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
            return am != null && am.getSpatializer() != null
                    && am.getSpatializer().isAvailable()
                    && am.getSpatializer().isEnabled();
        } catch (Throwable ignored) {
            return false;
        }
    }

    public void notifyAudioBackground() {
        this.backgrounded = true;
    }

    public void notifyAudioForeground() {
        this.backgrounded = false;
        if (!this.muted) {
            this.pendingForegroundCheck.set(true);
        }
    }

    public void flushForSilenceTransition() {
        this.pendingPlayheadReset.set(true);
        this.packedAecReference.set(packAecReference(0, TARGET_LOW_LATENCY_BUFFER_MS * 1000));
        synchronized (trackLock) {
            AudioTrack current = this.track;
            if (current != null && !this.muted && !this.cleanedUp) {
                try {
                    current.pause();
                    current.flush();
                    current.play();
                } catch (IllegalStateException ignored) {
                    pendingRouteRebuild.set(true);
                }
            }
        }
    }

    private void resetPlayheadTrackingOnAudioThread(AudioTrack current) {
        long raw = 0L;
        if (current != null) {
            try {
                raw = current.getPlaybackHeadPosition() & 0xFFFFFFFFL;
            } catch (IllegalStateException ignored) {
            }
        }
        this.lastRawHead = raw;
        this.headWrapOffset = 0L;
        this.baseHeadFrames = raw;
        this.writtenFrames = 0L;
        this.softDropCooldown = 0;
        this.needDeclickSplice = false;
        this.packedAecReference.set(packAecReference(0, TARGET_LOW_LATENCY_BUFFER_MS * 1000));
    }

    private long getPlayedFramesSinceBase(AudioTrack current) {
        long raw;
        try {
            raw = current.getPlaybackHeadPosition() & 0xFFFFFFFFL;
        } catch (IllegalStateException e) {
            return writtenFrames;
        }
        if (raw < lastRawHead) {
            if (lastRawHead > 0xF0000000L && raw < 0x10000000L) {
                headWrapOffset += 0x100000000L;
            } else {
                headWrapOffset = 0L;
                baseHeadFrames = raw;
                writtenFrames = 0L;
            }
        }
        lastRawHead = raw;
        return Math.max(0L, (headWrapOffset + raw) - baseHeadFrames);
    }

    private int queryHalFramesPerBuffer() {
        AudioManager am = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
        if (am != null) {
            String prop = am.getProperty(AudioManager.PROPERTY_OUTPUT_FRAMES_PER_BUFFER);
            if (prop != null) {
                try {
                    int frames = Integer.parseInt(prop);
                    if (frames >= 64 && frames <= 2048) {
                        return frames;
                    }
                } catch (NumberFormatException ignored) {
                }
            }
        }
        return 240;
    }

    private AudioTrack createAudioTrack(int channelConfig, int sampleRate, int bufferSize, boolean lowLatency) {
        AudioAttributes.Builder attributesBuilder = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_GAME)
                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            attributesBuilder.setAllowedCapturePolicy(AudioAttributes.ALLOW_CAPTURE_BY_NONE);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S_V2) {
            if (!lowLatency && channelCount > 2 && isSpatializerActive()) {
                attributesBuilder.setSpatializationBehavior(AudioAttributes.SPATIALIZATION_BEHAVIOR_AUTO);
            } else if (lowLatency) {
                attributesBuilder.setSpatializationBehavior(AudioAttributes.SPATIALIZATION_BEHAVIOR_NEVER);
            }
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O && lowLatency) {
            attributesBuilder.setFlags(AudioAttributes.FLAG_LOW_LATENCY);
        }

        AudioFormat format = new AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(sampleRate)
                .setChannelMask(channelConfig)
                .build();

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            AudioTrack.Builder trackBuilder = new AudioTrack.Builder()
                    .setAudioFormat(format)
                    .setAudioAttributes(attributesBuilder.build())
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .setBufferSizeInBytes(bufferSize);

            if (lowLatency) {
                trackBuilder.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY);
            }

            return trackBuilder.build();
        } else {
            return new AudioTrack(attributesBuilder.build(),
                    format,
                    bufferSize,
                    AudioTrack.MODE_STREAM,
                    AudioManager.AUDIO_SESSION_ID_GENERATE);
        }
    }

    @Override
    public int setup(MoonBridge.AudioConfiguration audioConfiguration, int sampleRate, int samplesPerFrame, ByteBuffer directPcmBuffer) {
        this.cleanedUp = false;
        this.channelCount = audioConfiguration.channelCount;
        this.sampleRate = sampleRate;
        this.samplesPerFrame = samplesPerFrame;
        this.bytesPerSampleFrame = this.channelCount * 2;
        this.lastWrittenTailSamples = new short[this.channelCount];

        if (directPcmBuffer != null) {
            this.directPcmBuffer = directPcmBuffer;
            this.directPcmBuffer.order(ByteOrder.nativeOrder());
            this.directShortView = this.directPcmBuffer.asShortBuffer();
        }

        switch (audioConfiguration.channelCount) {
            case 2:
                channelConfig = AudioFormat.CHANNEL_OUT_STEREO;
                break;
            case 4:
                channelConfig = AudioFormat.CHANNEL_OUT_QUAD;
                break;
            case 6:
                channelConfig = AudioFormat.CHANNEL_OUT_5POINT1;
                break;
            case 8:
                channelConfig = 0x000018fc;
                break;
            default:
                LimeLog.error(LogSubsystem.AUDIO, "AUDIO_UNSUPPORTED_CHANNELS",
                        "Decoder returned unhandled channel count: " + audioConfiguration.channelCount, null);
                return -1;
        }

        safeSetNativeMute(this.muted);
        AudioTrack created = buildBestAudioTrack();
        if (created == null) {
            return -2;
        }

        synchronized (trackLock) {
            this.track = created;
            this.pendingPlayheadReset.set(true);
            this.packedAecReference.set(packAecReference(0, TARGET_LOW_LATENCY_BUFFER_MS * 1000));
        }
        registerRouteListenerIfSupported();
        return 0;
    }

    private AudioTrack buildBestAudioTrack() {
        int bytesPerPacketFrame = bytesPerSampleFrame * samplesPerFrame;
        int halPeriodBytes = queryHalFramesPerBuffer() * bytesPerSampleFrame;
        int targetBytes = ((sampleRate * TARGET_LOW_LATENCY_BUFFER_MS) / 1000) * bytesPerSampleFrame;
        int lowLatencyBuf = Math.max(targetBytes, Math.max(bytesPerPacketFrame * 6, halPeriodBytes * 4));
        lowLatencyBuf = ((lowLatencyBuf + halPeriodBytes - 1) / halPeriodBytes) * halPeriodBytes;

        int minNormalBuf = Math.max(
                AudioTrack.getMinBufferSize(sampleRate, channelConfig, AudioFormat.ENCODING_PCM_16BIT),
                lowLatencyBuf);
        minNormalBuf = ((minNormalBuf + bytesPerPacketFrame - 1) / bytesPerPacketFrame) * bytesPerPacketFrame;

        int nativeRate = AudioTrack.getNativeOutputSampleRate(AudioManager.STREAM_MUSIC);
        boolean canTryLowLat = !enableAudioFx && channelCount == 2
                && (nativeRate == sampleRate || Build.VERSION.SDK_INT >= Build.VERSION_CODES.P);

        Exception lastErr = null;
        for (int attempt = 0; attempt < 3; attempt++) {
            if (attempt < 2 && !canTryLowLat) {
                continue;
            }
            boolean reqLowLat = (attempt < 2);
            int bufSize = (attempt == 0) ? lowLatencyBuf : minNormalBuf;

            AudioTrack candidate = null;
            try {
                candidate = createAudioTrack(channelConfig, sampleRate, bufSize, reqLowLat);
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && attempt == 0
                        && candidate.getPerformanceMode() != AudioTrack.PERFORMANCE_MODE_LOW_LATENCY) {
                    int actualMode = candidate.getPerformanceMode();
                    candidate.release();
                    LimeLog.warnRateLimited(LogSubsystem.AUDIO, "AUDIO_TRACK_FALLBACK",
                            "Fast-mixer rejected compact low-latency buffer=" + bufSize + "B (perfMode=" + actualMode + "); retrying larger buffer");
                    continue;
                }
                candidate.setVolume(this.muted ? 0.0f : 1.0f);
                if (!this.muted) {
                    candidate.play();
                }
                LimeLog.info(LogSubsystem.AUDIO, "AUDIO_TRACK_INIT",
                        "AudioTrack configured: attempt=" + attempt + " buffer=" + bufSize + "B lowLatency=" + reqLowLat
                                + (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O ? (" perfMode=" + candidate.getPerformanceMode()) : ""));
                return candidate;
            } catch (Exception e) {
                lastErr = e;
                LimeLog.warnRateLimited(LogSubsystem.AUDIO, "AUDIO_TRACK_FALLBACK",
                        "AudioTrack creation attempt " + attempt + " failed (buf=" + bufSize + "B, lowLat=" + reqLowLat + ")", e);
                if (candidate != null) {
                    try {
                        candidate.release();
                    } catch (Exception ignored) {
                    }
                }
            }
        }
        LimeLog.error(LogSubsystem.AUDIO, "AUDIO_TRACK_CREATE_FAIL",
                "All AudioTrack creation tiers exhausted (rate=" + sampleRate + ", ch=" + channelCount + ")", lastErr);
        return null;
    }

    private void registerRouteListenerIfSupported() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M && routeCallback == null) {
            try {
                AudioManager am = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
                if (am != null) {
                    routeCallback = new AudioDeviceCallback() {
                        private boolean initialCallbackSkipped = false;

                        @Override
                        public void onAudioDevicesAdded(AudioDeviceInfo[] addedDevices) {
                            if (!initialCallbackSkipped) {
                                initialCallbackSkipped = true;
                                return;
                            }
                            pendingRouteRebuild.set(true);
                        }

                        @Override
                        public void onAudioDevicesRemoved(AudioDeviceInfo[] removedDevices) {
                            pendingRouteRebuild.set(true);
                        }
                    };
                    am.registerAudioDeviceCallback(routeCallback, mainHandler);
                }
            } catch (Throwable t) {
                LimeLog.warn(LogSubsystem.AUDIO, "AUDIO_ROUTE_CB_REG_ERR",
                        "Failed registering AudioDeviceCallback", t);
            }
        }
    }

    private void rebuildTrackForRouteChange() {
        safeFlushNativeAudio();
        AudioTrack replacement = buildBestAudioTrack();
        if (replacement == null) {
            pendingForegroundCheck.set(true);
            if (!cleanedUp) {
                LimeLog.warnRateLimited(LogSubsystem.AUDIO, "AUDIO_ROUTE_REBUILD_DEFERRED",
                        "Audio route rebuild returned null during HAL handover; scheduling retry");
                mainHandler.removeCallbacks(retryRouteRebuildRunnable);
                mainHandler.postDelayed(retryRouteRebuildRunnable, ROUTE_REBUILD_RETRY_DELAY_MS);
            }
            return;
        }
        AudioTrack oldTrack;
        synchronized (trackLock) {
            oldTrack = this.track;
            this.track = replacement;
        }
        resetPlayheadTrackingOnAudioThread(replacement);
        this.needSoftFadeIn = true;
        if (oldTrack != null) {
            sendAudioFxBroadcast(oldTrack, AudioEffect.ACTION_CLOSE_AUDIO_EFFECT_CONTROL_SESSION);
            try {
                oldTrack.pause();
                oldTrack.flush();
            } catch (IllegalStateException ignored) {
            } finally {
                try {
                    oldTrack.release();
                } catch (Throwable ignored) {
                }
            }
        }
        sendAudioFxBroadcast(replacement, AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION);
    }

    private void applyRamp(int frameCount, boolean fadeInFromZero) {
        if (directShortView == null) {
            return;
        }
        int ramp = Math.min(frameCount, fadeInFromZero ? FADE_IN_RAMP_FRAMES : DECLICK_RAMP_FRAMES);
        for (int f = 0; f < ramp; f++) {
            float alpha = (float) (f + 1) / (float) (ramp + 1);
            int base = f * channelCount;
            for (int c = 0; c < channelCount; c++) {
                int idx = base + c;
                float prev = fadeInFromZero ? 0.0f : lastWrittenTailSamples[c];
                short cur = directShortView.get(idx);
                directShortView.put(idx, (short) Math.round(prev * (1.0f - alpha) + cur * alpha));
            }
        }
    }

    @Override
    public void playDecodedAudio(int bytesDecoded, int pendingAudioDurationMs) {
        if (this.muted || this.cleanedUp || bytesDecoded <= 0 || this.directPcmBuffer == null || bytesPerSampleFrame <= 0) {
            return;
        }

        if (pendingRouteRebuild.compareAndSet(true, false)) {
            rebuildTrackForRouteChange();
        }
        AudioTrack current = this.track;
        if (current == null) {
            return;
        }
        if (pendingPlayheadReset.compareAndSet(true, false)) {
            resetPlayheadTrackingOnAudioThread(current);
            this.needSoftFadeIn = true;
        }

        int decodedFrames = bytesDecoded / bytesPerSampleFrame;
        int frameMs = Math.max(5, (Math.max(samplesPerFrame, decodedFrames) * 1000) / Math.max(1, sampleRate));
        int fgThresholdMs = Math.max(FOREGROUND_RESYNC_THRESHOLD_MS, frameMs * 4 + 10);
        int softWatermarkMs = Math.max(SOFT_DROP_WATERMARK_MS, frameMs * 5 + 12);
        int baseHardFlushMs = Math.max(HARD_FLUSH_WATERMARK_MS, frameMs * 10 + 20);
        long playedFrames = getPlayedFramesSinceBase(current);
        long queuedTrackFrames = Math.max(0L, writtenFrames - playedFrames);
        long totalBufferedMs = (queuedTrackFrames * 1000L) / Math.max(1, sampleRate) + Math.max(0, pendingAudioDurationMs);

        boolean fgCheck = pendingForegroundCheck.compareAndSet(true, false);
        int hardLimitMs = backgrounded ? (baseHardFlushMs * 2) : baseHardFlushMs;

        if ((fgCheck && totalBufferedMs > fgThresholdMs) || totalBufferedMs > hardLimitMs) {
            if (fgCheck) {
                safeFlushNativeAudio();
            }
            boolean flushed = false;
            synchronized (trackLock) {
                if (this.track == current && !this.muted) {
                    try {
                        current.pause();
                        current.flush();
                        current.play();
                        flushed = true;
                    } catch (IllegalStateException e) {
                        LimeLog.warnRateLimited(LogSubsystem.AUDIO, "AUDIO_RESYNC_FLUSH_ERR",
                                "AudioTrack flush failed during latency resync", e);
                        pendingRouteRebuild.set(true);
                        return;
                    }
                }
            }
            if (flushed) {
                resetPlayheadTrackingOnAudioThread(current);
                playedFrames = 0L;
                needSoftFadeIn = true;
            }
        } else if (!backgrounded && totalBufferedMs > softWatermarkMs) {
            if (softDropCooldown <= 0) {
                softDropCooldown = 2;
                needDeclickSplice = true;
                publishPackedAecReference(playedFrames);
                return;
            }
            softDropCooldown--;
        } else {
            softDropCooldown = 0;
        }

        if (needSoftFadeIn) {
            applyRamp(decodedFrames, true);
            needSoftFadeIn = false;
            needDeclickSplice = false;
        } else if (needDeclickSplice) {
            applyRamp(decodedFrames, false);
            needDeclickSplice = false;
        }

        directPcmBuffer.position(0);
        directPcmBuffer.limit(bytesDecoded);
        try {
            int writtenBytes;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                writtenBytes = current.write(directPcmBuffer, bytesDecoded, AudioTrack.WRITE_NON_BLOCKING);
            } else {
                short[] tmp = new short[bytesDecoded / 2];
                directShortView.position(0);
                directShortView.get(tmp, 0, tmp.length);
                int res = current.write(tmp, 0, tmp.length);
                writtenBytes = res >= 0 ? (res * 2) : res;
            }
            if (writtenBytes > 0) {
                int actualFrames = writtenBytes / bytesPerSampleFrame;
                if (actualFrames > 0) {
                    writtenFrames += actualFrames;
                    int tailBase = (actualFrames - 1) * channelCount;
                    for (int c = 0; c < channelCount; c++) {
                        lastWrittenTailSamples[c] = directShortView.get(tailBase + c);
                    }
                }
                publishPackedAecReference(playedFrames);
                if (writtenBytes < bytesDecoded) {
                    needDeclickSplice = true;
                }
            } else if (writtenBytes == 0) {
                publishPackedAecReference(playedFrames);
                needDeclickSplice = true;
            } else {
                LimeLog.warnRateLimited(LogSubsystem.AUDIO, "AUDIO_WRITE_ERROR",
                        "AudioTrack.write returned error code " + writtenBytes + "; scheduling track rebuild");
                needSoftFadeIn = true;
                pendingRouteRebuild.set(true);
            }
        } catch (IllegalStateException e) {
            LimeLog.warnRateLimited(LogSubsystem.AUDIO, "AUDIO_WRITE_ILLEGAL_STATE",
                    "AudioTrack.write threw IllegalStateException; scheduling track rebuild", e);
            needSoftFadeIn = true;
            pendingRouteRebuild.set(true);
        } finally {
            directPcmBuffer.clear();
        }
    }

    private void sendAudioFxBroadcast(AudioTrack target, String action) {
        if (enableAudioFx && target != null) {
            try {
                Intent i = new Intent(action);
                i.putExtra(AudioEffect.EXTRA_AUDIO_SESSION, target.getAudioSessionId());
                i.putExtra(AudioEffect.EXTRA_PACKAGE_NAME, context.getPackageName());
                if (AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION.equals(action)) {
                    i.putExtra(AudioEffect.EXTRA_CONTENT_TYPE, AudioEffect.CONTENT_TYPE_GAME);
                }
                context.sendBroadcast(i);
            } catch (Throwable t) {
                LimeLog.warnRateLimited(LogSubsystem.AUDIO, "AUDIO_FX_BCAST_FAIL",
                        "Failed sending AudioEffect session broadcast", t);
            }
        }
    }

    @Override
    public void start() {
        sendAudioFxBroadcast(this.track, AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION);
    }

    @Override
    public void stop() {
        sendAudioFxBroadcast(this.track, AudioEffect.ACTION_CLOSE_AUDIO_EFFECT_CONTROL_SESSION);
    }

    @Override
    public void cleanup() {
        this.cleanedUp = true;
        this.packedAecReference.set(packAecReference(0, TARGET_LOW_LATENCY_BUFFER_MS * 1000));
        mainHandler.removeCallbacks(retryRouteRebuildRunnable);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M && routeCallback != null) {
            try {
                AudioManager am = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
                if (am != null) {
                    am.unregisterAudioDeviceCallback(routeCallback);
                }
            } catch (Throwable ignored) {
            }
            routeCallback = null;
        }
        final AudioTrack toRelease;
        synchronized (trackLock) {
            toRelease = this.track;
            this.track = null;
        }
        if (toRelease != null) {
            try {
                toRelease.pause();
                toRelease.flush();
            } catch (IllegalStateException ignored) {
            } finally {
                try {
                    toRelease.release();
                } catch (Throwable ignored) {
                }
            }
        }
        this.directPcmBuffer = null;
        this.directShortView = null;
    }
}
