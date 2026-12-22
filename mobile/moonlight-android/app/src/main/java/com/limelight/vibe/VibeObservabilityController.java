package com.limelight.vibe;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.Gson;
import com.google.gson.annotations.SerializedName;

import android.content.Context;
import com.limelight.R;

/**
 * Controls VSP/1 v1.2 survivor-bias-free standalone E2E timing probes
 * ({@link VibeProtocolConstants#DGRAM_TIMING_PROBE} = {@code 0x08}).
 *
 * <p>Decoupled from {@code DGRAM_VIDEO_SHARD} so RS-FEC video stripes always have uniform 0-trailer
 * shard lengths ({@link #getExpectedVideoShardTrailerBytes()} is strictly {@code 0}), while sampled
 * frames emit a {@value VibeProtocolConstants#STANDALONE_TIMING_PROBE_BYTES}-byte standalone
 * {@code DGRAM_TIMING_PROBE} at {@code EOF} ONLY when enabled ({@code 0 B/s} and {@code 0} host
 * probes when disabled). Client decode durations are saturating-clamped to {@code [0, 65535]}
 * microseconds before crossing JNI so {@code > 65.5 ms} stalls never wrap low 16 bits.</p>
 */
public final class VibeObservabilityController {

    public static final int DEFAULT_SAMPLE_INTERVAL_FRAMES = 1;
    public static final int STANDALONE_PROBE_DATAGRAM_BYTES = VibeProtocolConstants.STANDALONE_TIMING_PROBE_BYTES;
    public static final int MAX_U16_DECODE_TIME_US = VibeProtocolConstants.MAX_U16_DECODE_TIME_US;

    // Cross-repo parity with Rust `observability.rs::BottleneckOrigin` (`repr(u8)` 0..4)
    public static final int BOTTLENECK_ORIGIN_HEALTHY = 0;
    public static final int BOTTLENECK_ORIGIN_HOST_GPU_CAPTURE = 1;
    public static final int BOTTLENECK_ORIGIN_HOST_ENCODER_SATURATED = 2;
    public static final int BOTTLENECK_ORIGIN_NETWORK_FLIGHT_JITTER = 3;
    public static final int BOTTLENECK_ORIGIN_CLIENT_DECODER_BACKLOG = 4;

    private static final Gson GSON = new Gson();

    /**
     * 1:1 Gson DTO matching Rust {@code JniE2eDiagnosticSnapshot} in
     * {@code easytier-android-jni/src/vibe_jni_media_obs.rs}.
     */
    public static final class E2eDiagnosticReport {
        @SerializedName("wire_observability_active")
        public boolean wireObservabilityActive;

        @SerializedName("frame_id")
        public long frameId;

        @SerializedName("capture_us")
        public int captureUs;

        @SerializedName("encode_queue_us")
        public int encodeQueueUs;

        @SerializedName("encode_dur_us")
        public int encodeDurUs;

        @SerializedName("pacer_hold_us")
        public int pacerHoldUs;

        @SerializedName("corrected_one_way_net_us")
        public long correctedOneWayNetUs;

        @SerializedName("net_jitter_above_min_us")
        public int netJitterAboveMinUs;

        @SerializedName("client_reassembly_us")
        public int clientReassemblyUs;

        @SerializedName("clock_offset_us")
        public long clockOffsetUs;

        @SerializedName("client_decode_queue_us")
        public int clientDecodeQueueUs;

        @SerializedName("client_decode_dur_us")
        public int clientDecodeDurUs;

        @SerializedName("total_e2e_us")
        public long totalE2eUs;
        @SerializedName("samples") public int samples;
        @SerializedName("present_us") public long presentUs;
        @SerializedName("p50_us") public long p50Us;
        @SerializedName("p95_us") public long p95Us;
        @SerializedName("p99_us") public long p99Us;
        @SerializedName("max_submit_gap_us") public long maxSubmitGapUs;
        @SerializedName("video_gap_ppm") public long videoGapPpm;
        @SerializedName("input_to_submit_us") public long inputToSubmitUs;
        @SerializedName("input_to_capture_host_us") public long inputToCaptureHostUs;
        @SerializedName("receive_drops") public int receiveDrops;
        @SerializedName("presentation_drops") public int presentationDrops;
        @SerializedName("peak_pending") public int peakPending;
        @SerializedName("stale_repairs") public int staleRepairs;
        @SerializedName("max_queue_us") public long maxQueueUs;

        @SerializedName("bottleneck_origin")
        public int bottleneckOrigin;

        @SerializedName("dominant_bottleneck")
        public String dominantBottleneck;

        @NonNull
        public String formatCompactHudLine(@NonNull Context context) {
            if (!wireObservabilityActive) {
                return context.getString(R.string.vv_probe_off);
            }
            if (samples > 0) {
                return context.getString(R.string.vv_probe_live,
                        totalE2eUs / 1000.0, clientDecodeQueueUs / 1000.0,
                        clientDecodeDurUs / 1000.0, p95Us / 1000.0, receiveDrops);
            }
            return context.getString(R.string.vv_probe_summary,
                    totalE2eUs / 1000.0,
                    captureUs / 1000.0,
                    (encodeQueueUs + encodeDurUs) / 1000.0,
                    correctedOneWayNetUs / 1000.0,
                    (clientDecodeQueueUs + clientDecodeDurUs) / 1000.0,
                    bottleneckLabel(context));
        }

        private String bottleneckLabel(Context context) {
            switch (dominantBottleneck == null ? "Balanced" : dominantBottleneck) {
                case "HostGpuCapture": return context.getString(R.string.vv_probe_capture);
                case "HostEncoderSaturated": return context.getString(R.string.vv_probe_encode);
                case "NetworkFlightJitter": return context.getString(R.string.vv_probe_jitter);
                case "ClientDecoderBacklog": return context.getString(R.string.vv_probe_decode);
                case "Balanced": return context.getString(R.string.vv_probe_balanced);
                default: return dominantBottleneck;
            }
        }
    }

    private volatile boolean wireTimestampsEnabled;
    private volatile int sampleIntervalFrames = DEFAULT_SAMPLE_INTERVAL_FRAMES;
    private volatile long activeClientHandle = 0L;
    @Nullable
    private volatile String diagnosticJsonOverrideForTest = null;

    public VibeObservabilityController(boolean initialEnabled) {
        this.wireTimestampsEnabled = initialEnabled;
    }

    public static int clampU16DecodeTimeUs(long decodeTimeUs) {
        return VibeProtocolConstants.clampU16DecodeTimeUs(decodeTimeUs);
    }

    public boolean isWireTimestampsEnabled() {
        return wireTimestampsEnabled;
    }

    public void setDiagnosticJsonOverrideForTest(@Nullable String jsonOverride) {
        this.diagnosticJsonOverrideForTest = jsonOverride;
    }

    public int getExpectedVideoShardTrailerBytes() {
        return 0;
    }

    public int getExpectedWireTrailerBytesPerSampledFrame() {
        return wireTimestampsEnabled ? STANDALONE_PROBE_DATAGRAM_BYTES : 0;
    }

    public void attachSession(long clientHandle) {
        long next = Math.max(0L, clientHandle);
        if (activeClientHandle == next) return;
        if (activeClientHandle != 0L || next == 0L) wireTimestampsEnabled = false;
        activeClientHandle = next;
        if (wireTimestampsEnabled) syncWireConfigToTransport();
    }

    // A session action is committed only after the matching host acknowledged the RPC.
    public boolean confirmSessionProbe(long handle, boolean enabled) {
        if (handle <= 0 || activeClientHandle != handle) return false;
        wireTimestampsEnabled = enabled;
        return true;
    }

    public boolean setWireTimestampsEnabled(boolean enabled, int intervalFrames) {
        this.wireTimestampsEnabled = enabled;
        this.sampleIntervalFrames = enabled ? Math.max(1, intervalFrames) : 0;
        return syncWireConfigToTransport();
    }

    public boolean syncWireConfigToTransport() {
        long handle = this.activeClientHandle;
        if (handle <= 0L || !VibeQuicNativeBridge.isNativeLoaded()) {
            return false;
        }
        int interval = wireTimestampsEnabled ? Math.max(1, sampleIntervalFrames) : 0;
        return VibeQuicNativeBridge.nativeSetWireObservability(
                handle,
                wireTimestampsEnabled,
                interval) == 0;
    }

    @Nullable
    public E2eDiagnosticReport pollDiagnosticReport(
            int clientDecodeQueueUs,
            int clientDecodeDurUs,
            int targetFrameBudgetUs
    ) {
        if (!wireTimestampsEnabled) {
            return null;
        }
        int clampedQueueUs = clampU16DecodeTimeUs(clientDecodeQueueUs);
        int clampedDurUs = clampU16DecodeTimeUs(clientDecodeDurUs);
        String testOverride = this.diagnosticJsonOverrideForTest;
        if (testOverride != null) {
            return parseDiagnosticJson(testOverride);
        }
        String json = VibeQuicNativeBridge.pollE2eDiagnosticJson(
                this.activeClientHandle,
                clampedQueueUs,
                clampedDurUs,
                Math.max(1_000, targetFrameBudgetUs));
        return parseDiagnosticJson(json);
    }

    @Nullable
    public static E2eDiagnosticReport parseDiagnosticJson(@Nullable String json) {
        if (json == null || json.trim().isEmpty()) {
            return null;
        }
        try {
            return GSON.fromJson(json, E2eDiagnosticReport.class);
        } catch (RuntimeException e) {
            return null;
        }
    }
}
