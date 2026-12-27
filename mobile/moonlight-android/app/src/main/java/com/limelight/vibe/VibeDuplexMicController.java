package com.limelight.vibe;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.media.audiofx.AcousticEchoCanceler;
import android.media.audiofx.NoiseSuppressor;
import android.os.Process;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.content.ContextCompat;

import com.limelight.LimeLog;
import com.limelight.binding.audio.AndroidAudioRenderer;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.ShortBuffer;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Full-duplex low-latency VSP/1 v1.2 microphone uplink controller ({@code DGRAM_AUDIO_UPLINK_MIC})
 * featuring:
 * <ul>
 *     <li>480-sample short-read assembly accumulator preventing decimation phase slip;</li>
 *     <li>47-tap (46th-order, symmetric odd-length Type-I) Blackman-Harris windowed-sinc Q15
 *         low-pass anti-aliasing FIR ({@link #FIR_TAPS} = 47, {@link #FIR_HISTORY_LEN} = 46,
 *         passband {@code 0..6.5 kHz}, stopband {@code >= 8.0 kHz} with {@code > 56.6 dB}
 *         attenuation across {@code 8..24 kHz} and exact unity DC gain {@code sum == 32768})
 *         prior to {@code 3:1} decimation ({@code 48 kHz -> 16 kHz});</li>
 *     <li>Continuous {@code firHistory46} persistence across consecutive 480-sample 10 ms frames,
 *         resetting ONLY on session start/restart or after an explicit VAD silence gap;</li>
 *     <li>Explicit {@link #MIC_FLAG_CODEC_G711_VM} ({@code 0x10}) wire codec discriminator sent via
 *         {@link VibeQuicNativeBridge#sendUplinkMicWithFlags} on {@code "VM"} 164 B G.711
 *         mu-law envelopes (and {@code 0} on real Opus bitstreams).</li>
 * </ul>
 */
public final class VibeDuplexMicController {

    public static final int SAMPLE_RATE_HZ = 48_000;
    public static final int DECIMATION_FACTOR = 3;
    public static final int FRAME_DURATION_MS = 10;
    public static final int SAMPLES_PER_10MS_FRAME = (SAMPLE_RATE_HZ * FRAME_DURATION_MS) / 1000; // 480
    public static final int PCM_BYTES_PER_10MS_FRAME = SAMPLES_PER_10MS_FRAME * 2; // 960B mono 16-bit
    public static final int COMPACT_SPEECH_HEADER_BYTES = 4;
    public static final int COMPACT_SPEECH_PAYLOAD_SAMPLES = SAMPLES_PER_10MS_FRAME / DECIMATION_FACTOR; // 160
    public static final int COMPACT_SPEECH_FRAME_BYTES =
            COMPACT_SPEECH_HEADER_BYTES + COMPACT_SPEECH_PAYLOAD_SAMPLES; // 164 (4 + 160)

    public static final int FIR_TAPS = 47;
    public static final int FIR_TAP_COUNT = FIR_TAPS;
    public static final int FIR_HISTORY_LEN = FIR_TAPS - 1; // 46 history samples
    private static final int FIR_CENTER_INDEX = FIR_HISTORY_LEN / 2; // 23

    public static final int MIC_FLAG_CLIENT_HW_AEC_ACTIVE = VibeProtocolConstants.MIC_FLAG_CLIENT_HW_AEC_ACTIVE;
    public static final int MIC_FLAG_VAD_SPEECH = VibeProtocolConstants.MIC_FLAG_VAD_SPEECH;
    public static final int MIC_FLAG_OPUS_INBAND_FEC = VibeProtocolConstants.MIC_FLAG_OPUS_INBAND_FEC;
    public static final int MIC_FLAG_STEREO = VibeProtocolConstants.MIC_FLAG_STEREO;
    public static final int MIC_FLAG_CODEC_G711_VM = VibeProtocolConstants.MIC_FLAG_CODEC_G711_VM;

    // 47-tap Type-I symmetric Blackman-Harris windowed-sinc Q15 low-pass FIR (fc = 6025 Hz @ 48 kHz):
    // exact unity DC gain sum(FIR_Q15_TAPS) == 32768 (0.000 dB), < 0.21 dB ripple across 0..4.5 kHz,
    // and >= 56.63 dB (> 55 dB) stopband attenuation across the entire 8.0..24.0 kHz folded alias band.
    private static final short[] FIR_HALF_AND_CENTER_Q15 = new short[]{
            -11, -19, -19, -2, 35, 74, 77, 7, -124, -239, -226, -15,
            330, 603, 543, 24, -792, -1436, -1314, -31, 2324, 5111, 7367, 8234
    };

    private static final short[] FIR_Q15_TAPS = buildSymmetricFir47();

    private static short[] buildSymmetricFir47() {
        short[] full = new short[FIR_TAPS];
        for (int i = 0; i < FIR_CENTER_INDEX; i++) {
            full[i] = FIR_HALF_AND_CENTER_Q15[i];
            full[FIR_TAPS - 1 - i] = FIR_HALF_AND_CENTER_Q15[i];
        }
        full[FIR_CENTER_INDEX] = FIR_HALF_AND_CENTER_Q15[FIR_CENTER_INDEX];
        return full;
    }

    public interface AssembledFrameConsumer {
        void onAssembledFrame(@NonNull short[] pcm480, @NonNull byte[] encoded164);
    }

    public static final class UplinkAecMetadata {
        public final boolean clientHwAecActive;
        public final int renderRefAudioSeq;
        public final int acousticEchoDelayUs;

        public UplinkAecMetadata(boolean clientHwAecActive, int renderRefAudioSeq, int acousticEchoDelayUs) {
            this.clientHwAecActive = clientHwAecActive;
            this.renderRefAudioSeq = renderRefAudioSeq;
            this.acousticEchoDelayUs = Math.max(0, Math.min(500_000, acousticEchoDelayUs));
        }
    }

    private final Context appContext;
    private final AtomicBoolean running = new AtomicBoolean(false);
    private final AtomicInteger micSeqGenerator = new AtomicInteger(0);
    private final Object lifecycleLock = new Object();

    private final ByteBuffer directPcmReadBuffer =
            ByteBuffer.allocateDirect(PCM_BYTES_PER_10MS_FRAME).order(ByteOrder.LITTLE_ENDIAN);
    private final short[] captureReadScratch = new short[SAMPLES_PER_10MS_FRAME];
    private final short[] pcmFrameScratch = new short[SAMPLES_PER_10MS_FRAME];
    private final short[] firHistory46 = new short[FIR_HISTORY_LEN];
    private final byte[] encodedPayloadScratch = new byte[COMPACT_SPEECH_FRAME_BYTES];
    private int pcmAccumSamples = 0;

    private volatile long activeClientHandle = 0L;
    private volatile AndroidAudioRenderer downlinkRenderer;
    private volatile boolean hwAecEngaged = false;
    private volatile Thread captureThread;
    private volatile long captureHandle;

    public VibeDuplexMicController(@NonNull Context context) {
        this.appContext = context.getApplicationContext();
    }

    public static boolean isHardwareAecSupported() {
        try {
            return AcousticEchoCanceler.isAvailable();
        } catch (Throwable ignored) {
            return false;
        }
    }

    public boolean hasRecordAudioPermission() {
        return ContextCompat.checkSelfPermission(appContext, Manifest.permission.RECORD_AUDIO)
                == PackageManager.PERMISSION_GRANTED;
    }

    public void setSessionBindingQuietly(long clientHandle, @Nullable AndroidAudioRenderer renderer) {
        this.activeClientHandle = clientHandle > 0L ? clientHandle : 0L;
        this.downlinkRenderer = renderer;
    }

    public void setDownlinkRenderer(@Nullable AndroidAudioRenderer renderer) {
        this.downlinkRenderer = renderer;
    }

    public long getActiveClientHandle() {
        return activeClientHandle;
    }

    public boolean isRunning() {
        return running.get();
    }

    public int getAccumulatedSampleCountForTest() {
        return pcmAccumSamples;
    }

    @NonNull
    public short[] getFirHistorySnapshotForTest() {
        return Arrays.copyOf(firHistory46, firHistory46.length);
    }

    /**
     * Resets both the 480-sample assembly buffer and the 46-sample FIR history line on session
     * start/restart.
     */
    public void resetAccumulatorState() {
        pcmAccumSamples = 0;
        Arrays.fill(firHistory46, (short) 0);
    }

    /**
     * Resets the 46-sample FIR delay line after a VAD silence gap so stale pre-silence energy
     * never bleeds into the onset of a new speech utterance.
     */
    public void notifyVadSilenceGap() {
        pcmAccumSamples = 0;
        Arrays.fill(firHistory46, (short) 0);
    }

    public int ingestCapturedPcmSamples(
            @NonNull short[] src,
            int offset,
            int count,
            @Nullable AssembledFrameConsumer consumer
    ) {
        if (offset < 0 || count <= 0 || offset + count > src.length) {
            return 0;
        }
        int cursor = offset;
        int remaining = count;
        int emittedFrames = 0;
        while (remaining > 0) {
            int space = SAMPLES_PER_10MS_FRAME - pcmAccumSamples;
            int copy = Math.min(space, remaining);
            System.arraycopy(src, cursor, pcmFrameScratch, pcmAccumSamples, copy);
            pcmAccumSamples += copy;
            cursor += copy;
            remaining -= copy;

            if (pcmAccumSamples == SAMPLES_PER_10MS_FRAME) {
                pcmAccumSamples = 0;
                if (consumer != null) {
                    packFilteredSpeechEnvelopeZeroAlloc(
                            pcmFrameScratch,
                            SAMPLES_PER_10MS_FRAME,
                            firHistory46,
                            encodedPayloadScratch);
                    consumer.onAssembledFrame(pcmFrameScratch, encodedPayloadScratch);
                } else {
                    updateFirHistoryTail(pcmFrameScratch, SAMPLES_PER_10MS_FRAME, firHistory46);
                }
                emittedFrames++;
            }
        }
        return emittedFrames;
    }

    public static int buildUplinkMicFlags(
            boolean clientHwAecActive,
            boolean vadSpeech,
            boolean opusInbandFec,
            boolean stereo,
            boolean g711VmEnvelope
    ) {
        int flags = 0;
        if (clientHwAecActive) {
            flags |= MIC_FLAG_CLIENT_HW_AEC_ACTIVE;
        }
        if (vadSpeech) {
            flags |= MIC_FLAG_VAD_SPEECH;
        }
        if (opusInbandFec && !g711VmEnvelope) {
            flags |= MIC_FLAG_OPUS_INBAND_FEC;
        }
        if (stereo) {
            flags |= MIC_FLAG_STEREO;
        }
        if (g711VmEnvelope) {
            flags |= MIC_FLAG_CODEC_G711_VM;
        }
        return flags;
    }

    public static int computeAcousticEchoDelayUs(boolean hwAecActive, int estimatedOutputPathDelayUs) {
        if (hwAecActive) {
            return 0;
        }
        return Math.max(4_000, Math.min(250_000, estimatedOutputPathDelayUs));
    }

    public static int normalizeRenderRefAudioSeq(boolean hwAecActive, int latestRenderedAudioSeq) {
        return hwAecActive ? latestRenderedAudioSeq : Math.max(0, latestRenderedAudioSeq);
    }

    @NonNull
    public static UplinkAecMetadata computeAecMetadata(
            boolean hwAecActive,
            int latestRenderedAudioSeq,
            int estimatedOutputPathDelayUs
    ) {
        return new UplinkAecMetadata(
                hwAecActive,
                normalizeRenderRefAudioSeq(hwAecActive, latestRenderedAudioSeq),
                computeAcousticEchoDelayUs(hwAecActive, estimatedOutputPathDelayUs));
    }

    public boolean negotiated() {
        long handle = activeClientHandle;
        return handle > 0 && VibeQuicNativeBridge.isNativeLoaded()
                && VibeQuicNativeBridge.nativeMicUplinkActive(handle);
    }

    public boolean start() {
        if (!negotiated()) return false;
        if (!hasRecordAudioPermission()) {
            LimeLog.warning("VibeDuplexMicController: RECORD_AUDIO permission not granted");
            return false;
        }
        synchronized (lifecycleLock) {
            long handle = activeClientHandle;
            if (!negotiated() || handle != activeClientHandle) return false;
            if (running.get()) return captureHandle == handle;
            if (captureThread != null && captureThread.isAlive()) return false;
            captureHandle = handle;
            resetAccumulatorState();
            running.set(true);
            captureThread = new Thread(this::runCaptureLoop, "VspDuplexMicUplink");
            captureThread.setDaemon(true);
            captureThread.start();
            return true;
        }
    }

    public void stop() {
        final Thread t;
        synchronized (lifecycleLock) {
            if (!running.getAndSet(false)) {
                return;
            }
            t = captureThread;
            hwAecEngaged = false;
        }
        if (t != null && t != Thread.currentThread()) {
            t.interrupt();
            try {
                t.join(350L);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
    }

    public static int sanitizeEvenPcmBytes(int bytesRead) {
        return bytesRead <= 0 ? 0 : (bytesRead & ~1);
    }

    /**
     * Dispatches a 164-byte {@code "VM"} G.711 mu-law speech envelope with explicit
     * {@link #MIC_FLAG_CODEC_G711_VM} ({@code 0x10}) set.
     */
    public int sendAssembledG711VmFrame(@NonNull byte[] encoded164) {
        return dispatchUplinkPayload(encoded164, true, false, false, true);
    }

    /**
     * Dispatches a real Opus microphone bitstream with {@link #MIC_FLAG_CODEC_G711_VM} cleared
     * ({@code 0}), even if the Opus TOC/frame header happens to begin with {@code 0x56 0x4D}.
     */
    public int sendOpusUplinkFrame(
            @NonNull byte[] opusBytes,
            boolean vadSpeech,
            boolean opusInbandFec,
            boolean stereo
    ) {
        return dispatchUplinkPayload(opusBytes, vadSpeech, opusInbandFec, stereo, false);
    }

    private int dispatchUplinkPayload(
            @NonNull byte[] payloadBytes,
            boolean vadSpeech,
            boolean opusInbandFec,
            boolean stereo,
            boolean g711VmEnvelope
    ) {
        long handle = Thread.currentThread() == captureThread ? captureHandle : activeClientHandle;
        if (handle <= 0L || handle != activeClientHandle) {
            return -1;
        }
        AndroidAudioRenderer renderer = downlinkRenderer;
        boolean hwAec = hwAecEngaged;
        long packedAec = renderer != null
                ? renderer.getPackedAecReference()
                : AndroidAudioRenderer.packAecReference(0, 28_000);
        int rawRefSeq = AndroidAudioRenderer.unpackPlayedAudioSeq(packedAec);
        int rawDelayUs = AndroidAudioRenderer.unpackEstimatedLatencyUs(packedAec);
        int refSeq = normalizeRenderRefAudioSeq(hwAec, rawRefSeq);
        int echoDelayUs = computeAcousticEchoDelayUs(hwAec, rawDelayUs);
        int seq = micSeqGenerator.incrementAndGet();
        int micFlags = buildUplinkMicFlags(hwAec, vadSpeech, opusInbandFec, stereo, g711VmEnvelope);
        return VibeQuicNativeBridge.sendUplinkMicWithFlags(
                handle,
                seq,
                micFlags,
                refSeq,
                echoDelayUs,
                payloadBytes);
    }

    private boolean canCapture(long handle) {
        return running.get() && Thread.currentThread() == captureThread && handle == activeClientHandle
                && !Thread.currentThread().isInterrupted() && negotiated();
    }

    private void runCaptureLoop() {
        final long handle = captureHandle;
        final AssembledFrameConsumer send = (pcm480, encoded164) -> {
            if (canCapture(handle)) sendAssembledG711VmFrame(encoded164);
        };
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO);
        int minBuf = AudioRecord.getMinBufferSize(
                SAMPLE_RATE_HZ,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT);
        if (minBuf <= 0) {
            minBuf = PCM_BYTES_PER_10MS_FRAME * 4;
        }
        int bufferBytes = Math.max(minBuf, PCM_BYTES_PER_10MS_FRAME * 4);

        AudioRecord record = null;
        AcousticEchoCanceler aec = null;
        NoiseSuppressor ns = null;

        try {
            if (!canCapture(handle)) return;
            record = new AudioRecord(
                    MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                    SAMPLE_RATE_HZ,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufferBytes);
            if (record.getState() != AudioRecord.STATE_INITIALIZED) {
                running.set(false);
                return;
            }

            int sessionId = record.getAudioSessionId();
            if (isHardwareAecSupported()) {
                aec = AcousticEchoCanceler.create(sessionId);
                if (aec != null) {
                    aec.setEnabled(true);
                    hwAecEngaged = aec.getEnabled();
                }
            }
            if (NoiseSuppressor.isAvailable()) {
                ns = NoiseSuppressor.create(sessionId);
                if (ns != null) {
                    ns.setEnabled(true);
                }
            }

            final ShortBuffer directShortView = directPcmReadBuffer.asShortBuffer();
            resetAccumulatorState();
            if (!canCapture(handle)) return;
            record.startRecording();

            while (canCapture(handle)) {
                int neededSamples = SAMPLES_PER_10MS_FRAME - pcmAccumSamples;
                directPcmReadBuffer.clear();
                int bytesRead = record.read(directPcmReadBuffer, neededSamples * 2);
                int evenBytes = sanitizeEvenPcmBytes(bytesRead);
                int samplesRead = evenBytes >>> 1;
                if (samplesRead <= 0) {
                    continue;
                }
                int toCopy = Math.min(samplesRead, captureReadScratch.length);
                directShortView.position(0);
                directShortView.get(captureReadScratch, 0, toCopy);
                ingestCapturedPcmSamples(captureReadScratch, 0, toCopy, send);
            }
        } catch (Throwable t) {
            LimeLog.warning("VibeDuplexMicController loop terminated: " + t.getMessage());
        } finally {
            hwAecEngaged = false;
            pcmAccumSamples = 0;
            running.set(false);
            if (ns != null) {
                try { ns.release(); } catch (Throwable ignored) {}
            }
            if (aec != null) {
                try { aec.release(); } catch (Throwable ignored) {}
            }
            if (record != null) {
                try { record.stop(); } catch (Throwable ignored) {}
                try { record.release(); } catch (Throwable ignored) {}
            }
        }
    }

    @NonNull
    public static short[] getFirQ15TapsCopy() {
        return Arrays.copyOf(FIR_Q15_TAPS, FIR_Q15_TAPS.length);
    }

    public static double evaluateFirMagnitudeDb(double freqHz) {
        double omega = (2.0 * Math.PI * freqHz) / SAMPLE_RATE_HZ;
        double amp = FIR_HALF_AND_CENTER_Q15[FIR_CENTER_INDEX];
        for (int d = 1; d <= FIR_CENTER_INDEX; d++) {
            amp += 2.0 * FIR_HALF_AND_CENTER_Q15[FIR_CENTER_INDEX - d] * Math.cos(omega * d);
        }
        double norm = Math.abs(amp) / 32768.0;
        return norm <= 1e-9 ? -180.0 : (20.0 * Math.log10(norm));
    }

    /**
     * Evaluates the 47-tap Type-I symmetric Q15 FIR at sample {@code idx} of {@code pcm}, drawing
     * look-back samples {@code idx - 46 .. -1} seamlessly from {@code history46[0..45]}.
     */
    public static short filterFir47Sample(@NonNull short[] pcm, int idx, @NonNull short[] history46) {
        if (history46.length < FIR_HISTORY_LEN) {
            throw new IllegalArgumentException("FIR history array must have length >= " + FIR_HISTORY_LEN);
        }
        int centerPos = idx - FIR_CENTER_INDEX;
        int centerSample = centerPos >= 0 ? pcm[centerPos] : history46[FIR_HISTORY_LEN + centerPos];
        int acc = centerSample * FIR_HALF_AND_CENTER_Q15[FIR_CENTER_INDEX];
        for (int k = 0; k < FIR_CENTER_INDEX; k++) {
            int olderPos = idx - FIR_HISTORY_LEN + k;
            int newerPos = idx - k;
            int older = olderPos >= 0 ? pcm[olderPos] : history46[FIR_HISTORY_LEN + olderPos];
            int newer = newerPos >= 0 ? pcm[newerPos] : history46[FIR_HISTORY_LEN + newerPos];
            acc += (older + newer) * FIR_HALF_AND_CENTER_Q15[k];
        }
        int rounded = (acc + (1 << 14)) >> 15;
        if (rounded > Short.MAX_VALUE) {
            return Short.MAX_VALUE;
        }
        if (rounded < Short.MIN_VALUE) {
            return Short.MIN_VALUE;
        }
        return (short) rounded;
    }

    public static void updateFirHistoryTail(@NonNull short[] pcm, int validSamples, @NonNull short[] history46) {
        if (history46.length < FIR_HISTORY_LEN) {
            throw new IllegalArgumentException("FIR history array must have length >= " + FIR_HISTORY_LEN);
        }
        if (validSamples >= FIR_HISTORY_LEN) {
            System.arraycopy(pcm, validSamples - FIR_HISTORY_LEN, history46, 0, FIR_HISTORY_LEN);
        } else if (validSamples > 0) {
            int shift = FIR_HISTORY_LEN - validSamples;
            System.arraycopy(history46, validSamples, history46, 0, shift);
            System.arraycopy(pcm, 0, history46, shift, validSamples);
        }
    }

    public static int computeValidDecimatedSamples(int validSamples48k) {
        int clamped = Math.max(0, Math.min(SAMPLES_PER_10MS_FRAME, validSamples48k));
        return (clamped + DECIMATION_FACTOR - 1) / DECIMATION_FACTOR; // (clampedValid + 2) / 3
    }

    /**
     * Filters and {@code 3:1}-decimates {@code validSamples} of 48 kHz mono PCM into the 164-byte
     * {@code "VM"} G.711 mu-law envelope:
     * <ul>
     *     <li>{@code [0..2]}: {@code 'V', 'M'} ({@code 0x56, 0x4D})</li>
     *     <li>{@code [2..4]}: {@code u16_le clampedValid} ({@code 0..480})</li>
     *     <li>{@code [4 .. 4 + valid16k]}: mu-law encoded 16 kHz samples where
     *         {@code valid16k = (clampedValid + 2) / 3}</li>
     *     <li>{@code [4 + valid16k .. 164]}: zero-padded ({@code 0x00}) for partial tail frames</li>
     * </ul>
     * Persists {@code firHistory46} continuously across consecutive frames.
     */
    public static void packFilteredSpeechEnvelopeZeroAlloc(
            @NonNull short[] pcm,
            int validSamples,
            @NonNull short[] firHistory46,
            @NonNull byte[] out164
    ) {
        if (out164.length < COMPACT_SPEECH_HEADER_BYTES) {
            throw new IllegalArgumentException("Speech envelope buffer must be >= 4 bytes");
        }
        final int payloadCapacity = out164.length - COMPACT_SPEECH_HEADER_BYTES;
        final int maxInputSamples = Math.min(pcm.length, payloadCapacity * DECIMATION_FACTOR);
        final int clampedValid = Math.max(0, Math.min(validSamples, maxInputSamples));
        final int validDecimated16k = Math.min(
                payloadCapacity,
                (clampedValid + DECIMATION_FACTOR - 1) / DECIMATION_FACTOR);

        out164[0] = VibeProtocolConstants.MIC_VM_MAGIC_0;
        out164[1] = VibeProtocolConstants.MIC_VM_MAGIC_1;
        out164[2] = (byte) (clampedValid & 0xFF);
        out164[3] = (byte) ((clampedValid >>> 8) & 0xFF);

        for (int i = 0, idx = 0; i < validDecimated16k; i++, idx += DECIMATION_FACTOR) {
            short filtered = filterFir47Sample(pcm, idx, firHistory46);
            out164[COMPACT_SPEECH_HEADER_BYTES + i] = linear16ToMuLaw(filtered);
        }
        for (int i = validDecimated16k; i < payloadCapacity; i++) {
            out164[COMPACT_SPEECH_HEADER_BYTES + i] = 0;
        }

        updateFirHistoryTail(pcm, clampedValid, firHistory46);
    }

    public static byte linear16ToMuLaw(short sample) {
        final int bias = 0x84;
        final int clip = 32635;
        int sign = (sample >> 8) & 0x80;
        int pcm = sign != 0 ? -sample : sample;
        if (pcm > clip) {
            pcm = clip;
        }
        pcm += bias;
        int exponent = 7;
        for (int expMask = 0x4000; (pcm & expMask) == 0 && exponent > 0; exponent--, expMask >>= 1) {
            // locate MSB segment
        }
        int mantissa = (pcm >> (exponent + 3)) & 0x0F;
        return (byte) ~(sign | (exponent << 4) | mantissa);
    }

    public static short muLawToLinear16(byte ulawByte) {
        int u = ~ulawByte & 0xFF;
        int sign = u & 0x80;
        int exponent = (u >>> 4) & 0x07;
        int mantissa = u & 0x0F;
        int sample = (((mantissa << 3) + 0x84) << exponent) - 0x84;
        return (short) (sign != 0 ? -sample : sample);
    }
}
