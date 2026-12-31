package com.limelight.binding.video;

import android.content.Context;
import android.media.MediaCodecInfo;
import android.net.TrafficStats;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.R;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.Stereo3DRenderer;

import java.util.Locale;

/**
 * Pure, locale-deterministic formatter for real-time streaming performance HUD (Lite and Full).
 * Prevents NaN/Infinity propagation when frame denominators are zero, enforces Locale.US numeric
 * formatting, and provides an immutable {@link PerfHudSnapshot} so {@code String.format} executes
 * exclusively on the UI thread rather than the hot codec input submission thread.
 */
public final class VideoPerfHudFormatter {

    public static final class PerfHudSnapshot {
        public final boolean liteMode;
        public final int width;
        public final int height;
        @NonNull public final String decoderName;
        public final long decoderTimeNs;
        public final int decoderSamples;
        public final long totalTimeMs;
        public final int totalFrames;
        public final int totalFramesReceived;
        public final int totalFramesRendered;
        public final int frameLossEvents;
        public final int framesLost;
        final long swipeInputUs, swipeReceiveUs, swipeSubmitUs;
        final long meanDecodeUs;
        public final char minHostProcessingLatency;
        public final char maxHostProcessingLatency;
        public final int totalHostProcessingLatency;
        public final int framesWithHostProcessingLatency;
        public final long measurementStartTimestamp;
        public final float totalFps;
        public final float receivedFps;
        public final float renderedFps;
        public final long rttInfo;
        public final long mediaLoss;
        public final boolean quic;
        public final float updatesPerSecond, submittedPerSecond;
        public final long previousNetBytes;
        public final long currentNetBytes;

        PerfHudSnapshot(
                boolean liteMode,
                int width,
                int height,
                @NonNull String decoderName,
                @NonNull VideoStats stats,
                @NonNull VideoStatsFps fps,
                long rttInfo, boolean quic,
                long previousNetBytes,
                long currentNetBytes
        ) {
            this(liteMode, width, height, decoderName, stats, fps, rttInfo, quic,
                    previousNetBytes, currentNetBytes, -1L);
        }

        PerfHudSnapshot(boolean liteMode, int width, int height, @NonNull String decoderName,
                        @NonNull VideoStats stats, @NonNull VideoStatsFps fps,
                        long rttInfo, boolean quic, long previousNetBytes, long currentNetBytes,
                        long mediaLoss) {
            this.mediaLoss = mediaLoss;
            this.liteMode = liteMode;
            this.width = width;
            this.height = height;
            this.decoderName = decoderName;
            this.decoderTimeNs = stats.decoderTimeNs;
            this.decoderSamples = stats.decoderSamples;
            this.meanDecodeUs = stats.meanDecodeUs();
            this.totalTimeMs = stats.totalTimeMs;
            this.totalFrames = stats.totalFrames;
            this.totalFramesReceived = stats.totalFramesReceived;
            this.totalFramesRendered = stats.totalFramesRendered;
            this.frameLossEvents = stats.frameLossEvents;
            this.framesLost = stats.framesLost;
            swipeInputUs = stats.swipeInputUs;
            swipeReceiveUs = stats.swipeReceiveUs;
            swipeSubmitUs = stats.swipeSubmitUs;
            this.minHostProcessingLatency = stats.minHostProcessingLatency;
            this.maxHostProcessingLatency = stats.maxHostProcessingLatency;
            this.totalHostProcessingLatency = stats.totalHostProcessingLatency;
            this.framesWithHostProcessingLatency = stats.framesWithHostProcessingLatency;
            this.measurementStartTimestamp = stats.measurementStartTimestamp;
            this.totalFps = fps.totalFps;
            this.receivedFps = fps.receivedFps;
            this.renderedFps = fps.renderedFps;
            this.rttInfo = rttInfo;
            this.quic = quic;
            this.updatesPerSecond = fps.updatesPerSecond;
            this.submittedPerSecond = fps.submittedPerSecond;
            this.previousNetBytes = previousNetBytes;
            this.currentNetBytes = currentNetBytes;
        }

        @NonNull
        public String format(@NonNull Context context) {
            return format(context, liteMode);
        }

        @NonNull
        public String format(@NonNull Context context, boolean useLiteMode) {
            VideoStats statsView = new VideoStats();
            statsView.decoderTimeNs = decoderTimeNs;
            statsView.decoderSamples = decoderSamples;
            statsView.totalTimeMs = totalTimeMs;
            statsView.totalFrames = totalFrames;
            statsView.totalFramesReceived = totalFramesReceived;
            statsView.totalFramesRendered = totalFramesRendered;
            statsView.frameLossEvents = frameLossEvents;
            statsView.framesLost = framesLost;
            statsView.minHostProcessingLatency = minHostProcessingLatency;
            statsView.maxHostProcessingLatency = maxHostProcessingLatency;
            statsView.totalHostProcessingLatency = totalHostProcessingLatency;
            statsView.framesWithHostProcessingLatency = framesWithHostProcessingLatency;
            statsView.measurementStartTimestamp = measurementStartTimestamp;

            VideoStatsFps fpsView = new VideoStatsFps();
            fpsView.totalFps = totalFps;
            fpsView.receivedFps = receivedFps;
            fpsView.renderedFps = renderedFps;
            fpsView.updatesPerSecond = updatesPerSecond;
            fpsView.submittedPerSecond = submittedPerSecond;

            String formattedBandwidth = formatBandwidthRate(previousNetBytes, currentNetBytes);
            String text = formatHudText(
                    context, useLiteMode, width, height, decoderName,
                    statsView, fpsView, rttInfo, formattedBandwidth, quic, mediaLoss);
            if (!quic || (swipeInputUs == 0 && swipeReceiveUs == 0 && swipeSubmitUs == 0)) return text;
            return text + (useLiteMode ? "\t " : "\n") + context.getString(R.string.vibe_swipe_intervals,
                    swipeInputUs > 0 ? formatMicros(swipeInputUs) : "—",
                    swipeReceiveUs > 0 ? formatMicros(swipeReceiveUs) : "—",
                    swipeSubmitUs > 0 ? formatMicros(swipeSubmitUs) : "—");
        }
    }

    private VideoPerfHudFormatter() {
    }

    public static float safeDivide(float numerator, float denominator) {
        if (denominator <= 0f || !Float.isFinite(numerator) || !Float.isFinite(denominator)) {
            return 0f;
        }
        float val = numerator / denominator;
        return Float.isFinite(val) ? val : 0f;
    }

    public static float sanitizeFinite(float value) {
        return Float.isFinite(value) ? value : 0f;
    }

    public static int unpackRttMs(long rttInfo) {
        if (rttInfo < 0L) {
            return 0;
        }
        return Math.max(0, (int) (rttInfo >>> 32));
    }

    public static int unpackRttVarMs(long rttInfo) {
        if (rttInfo < 0L) {
            return 0;
        }
        return Math.max(0, (int) (rttInfo & 0x7FFFFFFFL));
    }

    @NonNull
    public static String resolveDecoderName(
            int videoFormat,
            @Nullable MediaCodecInfo avcDecoder,
            @Nullable MediaCodecInfo hevcDecoder,
            @Nullable MediaCodecInfo av1Decoder
    ) {
        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0 && avcDecoder != null) {
            return avcDecoder.getName();
        }
        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0 && hevcDecoder != null) {
            return hevcDecoder.getName();
        }
        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0 && av1Decoder != null) {
            return av1Decoder.getName();
        }
        return "(unknown)";
    }

    @Nullable
    public static String formatBandwidthRate(long previousBytes, long currentBytes) {
        if (currentBytes == TrafficStats.UNSUPPORTED || previousBytes <= 0L || currentBytes < previousBytes) {
            return null;
        }
        float kbPerSec = (currentBytes - previousBytes) / 1024f;
        if (!Float.isFinite(kbPerSec) || kbPerSec < 0f) {
            return null;
        }
        if (kbPerSec >= 1000f) {
            return String.format(Locale.US, "%.2fM/s", kbPerSec / 1024f);
        }
        return String.format(Locale.US, "%.2fK/s", kbPerSec);
    }

    static String formatMicros(long value) {
        if (value == 0xffffffffL || value < 0) return "—";
        if (value > 0 && value < 10) return "<0.01 ms";
        return String.format(Locale.US, "%.2f ms", value/1000.0);
    }

    static String roundTrip(Context context, long timing, boolean quic) {
        if (timing < 0 || (timing >>> 32) == 0) return "—";
        return quic ? formatMicros(timing >>> 32)
                : context.getString(R.string.perf_overlay_lite_net, unpackRttMs(timing));
    }

    static String jitter(long timing) {
        return timing < 0 || (timing >>> 32) == 0 ? "—" : formatMicros(timing & 0xffffffffL);
    }

    @NonNull
    public static String formatHudText(Context context, boolean liteMode, int width, int height,
            String decoderName, VideoStats stats, VideoStatsFps fps, long rttInfo, String bandwidth) {
        return formatHudText(context,liteMode,width,height,decoderName,stats,fps,rttInfo,bandwidth,false);
    }

    @NonNull
    static String formatHudText(
            @NonNull Context context,
            boolean liteMode,
            int width,
            int height,
            @NonNull String decoderName,
            @NonNull VideoStats windowStats,
            @NonNull VideoStatsFps fps,
            long rttInfo,
            @Nullable String formattedBandwidthRate, boolean quic
    ) {
        return formatHudText(context, liteMode, width, height, decoderName, windowStats, fps,
                rttInfo, formattedBandwidthRate, quic, -1L);
    }

    static String gapRate(long missing, long expected) {
        if (expected <= 0 || missing < 0 || missing > expected) return "—";
        if (missing > 0 && missing * 10_000L < expected) return "<0.01%";
        return String.format(Locale.US, "%.2f%%", 100.0 * missing / expected);
    }

    @NonNull
    private static String formatHudText(Context context, boolean liteMode, int width, int height,
            String decoderName, VideoStats windowStats, VideoStatsFps fps, long rttInfo,
            @Nullable String formattedBandwidthRate, boolean quic, long mediaLoss) {
        float decodeTimeMs = windowStats.meanDecodeMs();
        String decoderDelay = windowStats.decoderSamples == 0 ? "—" : formatMicros(windowStats.meanDecodeUs());
        float frameLossPct = safeDivide(windowStats.framesLost * 100f, windowStats.totalFrames);
        String delivery = quic ? context.getString(R.string.vsp_hud_delivery,
                mediaLoss < 0 ? "—" : gapRate(mediaLoss >>> 32, mediaLoss & 0xffffffffL),
                gapRate(windowStats.framesLost, windowStats.totalFrames)) : null;
        float totalFps = sanitizeFinite(fps.totalFps);
        float receivedFps = sanitizeFinite(fps.receivedFps);
        float renderedFps = sanitizeFinite(fps.renderedFps);
        int rttMs = unpackRttMs(rttInfo);
        int rttVarMs = unpackRttVarMs(rttInfo);
        boolean measured = rttInfo >= 0 && (rttInfo >>> 32) > 0;
        String delay = roundTrip(context, rttInfo, quic);
        String jitter = quic ? jitter(rttInfo) : "—";
        float accepted = sanitizeFinite(fps.submittedPerSecond);
        float receivedUpdates = sanitizeFinite(fps.updatesPerSecond);
        String updates = receivedUpdates > 0 || accepted > 0 ? context.getString(
                R.string.vsp_hud_updates, String.format(Locale.US, "%.1f", accepted),
                String.format(Locale.US, "%.1f", receivedUpdates)) : null;

        StringBuilder sb = new StringBuilder(192);
        if (liteMode) {
            if (formattedBandwidthRate != null) {
                sb.append(context.getString(
                        R.string.perf_hud_lite_kv,
                        context.getString(R.string.perf_overlay_lite_bandwidth),
                        formattedBandwidthRate
                )).append("\t ");
            }
            String netAndDec = (quic ? context.getString(R.string.vsp_hud_lite_timing, delay, jitter) : delay)
                    + " / "
                    + (quic ? decoderDelay : String.format(Locale.US, "%.2fms", decodeTimeMs));
            sb.append(context.getString(
                    R.string.perf_hud_lite_kv,
                    context.getString(R.string.perf_overlay_lite_network_decoding_delay),
                    netAndDec
            )).append('\t');

            if (quic) {
                sb.append(delivery).append('\t');
            } else {
                sb.append(context.getString(R.string.perf_hud_lite_kv,
                        context.getString(R.string.perf_overlay_lite_packet_loss),
                        String.format(Locale.US, "%.2f%%", frameLossPct))).append('\t');
            }

            sb.append(context.getString(
                    quic ? R.string.vsp_hud_video_fps : R.string.perf_hud_lite_fps_kv,
                    String.format(Locale.US, "%.2f", quic ? renderedFps : totalFps)
            ));

            if (updates != null) sb.append("\t ").append(updates);
            if (Stereo3DRenderer.isActive) {
                appendStereo3DMetrics(context, sb);
            }
            return sb.toString();
        }

        String resolution = width + "x" + height;
        sb.append(context.getString(R.string.perf_overlay_streamdetails, resolution, quic ? renderedFps : totalFps));
        if (Stereo3DRenderer.isActive) {
            sb.append('\n');
            appendStereo3DMetrics(context, sb);
        }
        sb.append('\n');
        sb.append(context.getString(R.string.perf_overlay_decoder, decoderName)).append('\n');
        sb.append(context.getString(R.string.perf_overlay_incomingfps, receivedFps)).append('\n');
        sb.append(context.getString(R.string.perf_overlay_renderingfps, renderedFps)).append('\n');
        sb.append(quic ? delivery : context.getString(R.string.perf_overlay_netdrops, frameLossPct)).append('\n');
        if (formattedBandwidthRate != null) {
            sb.append(context.getString(
                    R.string.perf_hud_lite_kv,
                    context.getString(R.string.perf_overlay_lite_bandwidth),
                    formattedBandwidthRate
            )).append('\n');
        }
        if (updates != null) sb.append(updates).append('\n');
        if (quic) {
            sb.append(context.getString(R.string.vsp_hud_timing,delay,jitter));
        } else if (measured) {
            sb.append(context.getString(R.string.perf_overlay_netlatency, rttMs, rttVarMs));
        } else {
            sb.append(context.getString(R.string.vsp_hud_no_network));
        }
        sb.append('\n');
        if (windowStats.framesWithHostProcessingLatency > 0) {
            float minHostMs = sanitizeFinite(windowStats.minHostProcessingLatency / 10f);
            float maxHostMs = sanitizeFinite(windowStats.maxHostProcessingLatency / 10f);
            float avgHostMs = safeDivide(
                    windowStats.totalHostProcessingLatency / 10f,
                    windowStats.framesWithHostProcessingLatency
            );
            sb.append(context.getString(
                    R.string.perf_overlay_hostprocessinglatency,
                    minHostMs, maxHostMs, avgHostMs
            )).append('\n');
        }
        sb.append(quic ? context.getString(R.string.vsp_hud_decoder_time, decoderDelay)
                : context.getString(R.string.perf_overlay_dectime, decodeTimeMs));
        return sb.toString();
    }

    static void appendStereo3DMetrics(@NonNull Context context, @NonNull StringBuilder sb) {
        sb.append(' ')
          .append(context.getString(R.string.perf_overlay_ai_fps))
          .append(' ')
          .append(Stereo3DRenderer.threeDFps)
          .append(' ')
          .append(context.getString(R.string.perf_overlay_ai_delegate))
          .append(' ')
          .append(Stereo3DRenderer.renderer)
          .append(' ')
          .append(context.getString(R.string.perf_overlay_drawdelay, sanitizeFinite(Stereo3DRenderer.drawDelay)));
    }
}
