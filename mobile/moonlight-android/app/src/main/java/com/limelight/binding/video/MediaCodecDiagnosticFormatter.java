package com.limelight.binding.video;

import android.media.MediaCodec.CodecException;
import android.media.MediaCodecInfo;
import android.os.Build;
import android.util.Range;

import com.limelight.BuildConfig;

/**
 * Diagnostic crash report formatter for {@link MediaCodecDecoderRenderer.RendererException}
 * and {@link MediaCodecDecoderRenderer.DecoderHungException}.
 */
final class MediaCodecDiagnosticFormatter {

    static final String DELIMITER = BuildConfig.DEBUG ? "\n" : " | ";

    private MediaCodecDiagnosticFormatter() {
    }

    static String formatDecoderHung(int hangTimeMs, String superText) {
        return "Hang time: " + hangTimeMs + " ms" + DELIMITER + superText;
    }

    static String formatRendererException(MediaCodecDecoderRenderer r, Exception originalException) {
        StringBuilder sb = new StringBuilder(1024);

        if (r.numVpsIn == 0 && r.numSpsIn == 0 && r.numPpsIn == 0) {
            sb.append("PreSPSError");
        } else if (r.numSpsIn > 0 && r.numPpsIn == 0) {
            sb.append("PrePPSError");
        } else if (r.numPpsIn > 0 && r.numFramesIn == 0) {
            sb.append("PreIFrameError");
        } else if (r.numFramesIn > 0 && r.outputFormat == null) {
            sb.append("PreOutputConfigError");
        } else if (r.outputFormat != null && r.numFramesOut == 0) {
            sb.append("PreOutputError");
        } else if (r.numFramesOut <= r.refreshRate * 30) {
            sb.append("EarlyOutputError");
        } else {
            sb.append("ErrorWhileStreaming");
        }

        sb.append("Format: ").append(String.format("%x", r.videoFormat)).append(DELIMITER);
        sb.append("AVC Decoder: ").append(r.avcDecoder != null ? r.avcDecoder.getName() : "(none)").append(DELIMITER);
        sb.append("HEVC Decoder: ").append(r.hevcDecoder != null ? r.hevcDecoder.getName() : "(none)").append(DELIMITER);
        sb.append("AV1 Decoder: ").append(r.av1Decoder != null ? r.av1Decoder.getName() : "(none)").append(DELIMITER);

        appendCodecCapabilitySummary(sb, r.avcDecoder, "video/avc", "AVC", r.initialWidth, r.initialHeight);
        appendCodecCapabilitySummary(sb, r.hevcDecoder, "video/hevc", "HEVC", r.initialWidth, r.initialHeight);
        appendCodecCapabilitySummary(sb, r.av1Decoder, "video/av01", "AV1", r.initialWidth, r.initialHeight);

        sb.append("Configured format: ").append(r.configuredFormat).append(DELIMITER);
        sb.append("Input format: ").append(r.inputFormat).append(DELIMITER);
        sb.append("Output format: ").append(r.outputFormat).append(DELIMITER);
        sb.append("Adaptive playback: ").append(r.adaptivePlayback).append(DELIMITER);
        sb.append("GL Renderer: ").append(r.glRenderer).append(DELIMITER);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            sb.append("SOC: ").append(Build.SOC_MANUFACTURER).append(" - ").append(Build.SOC_MODEL).append(DELIMITER);
            sb.append("Performance class: ").append(Build.VERSION.MEDIA_PERFORMANCE_CLASS).append(DELIMITER);
        }

        sb.append("Consecutive crashes: ").append(r.consecutiveCrashCount).append(DELIMITER);
        sb.append("RFI active: ").append(r.refFrameInvalidationActive).append(DELIMITER);
        sb.append("Using modern SPS patching: ").append(Build.VERSION.SDK_INT >= Build.VERSION_CODES.O).append(DELIMITER);
        sb.append("Fused IDR frames: ").append(r.fusedIdrFrame).append(DELIMITER);
        sb.append("Video dimensions: ").append(r.initialWidth).append("x").append(r.initialHeight).append(DELIMITER);
        sb.append("FPS target: ").append(r.refreshRate).append(DELIMITER);
        if (r.prefs != null) {
            sb.append("Bitrate: ").append(r.prefs.bitrate).append(" Kbps").append(DELIMITER);
        }
        sb.append("CSD stats: ").append(r.numVpsIn).append(", ").append(r.numSpsIn).append(", ").append(r.numPpsIn).append(DELIMITER);
        sb.append("Frames in-out: ").append(r.numFramesIn).append(", ").append(r.numFramesOut).append(DELIMITER);
        sb.append("Total frames received: ").append(r.globalVideoStats.totalFramesReceived).append(DELIMITER);
        sb.append("Total frames rendered: ").append(r.globalVideoStats.totalFramesRendered).append(DELIMITER);
        sb.append("Frame losses: ").append(r.globalVideoStats.framesLost)
                .append(" in ").append(r.globalVideoStats.frameLossEvents).append(" loss events").append(DELIMITER);
        sb.append("Average end-to-end client latency: ").append(r.getAverageEndToEndLatency()).append("ms").append(DELIMITER);
        sb.append("Average hardware decoder latency: ").append(r.getAverageDecoderLatency()).append("ms").append(DELIMITER);
        if (r.prefs != null) {
            sb.append("Frame pacing mode: ").append(r.prefs.framePacing).append(DELIMITER);
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && originalException instanceof CodecException) {
            CodecException ce = (CodecException) originalException;
            sb.append("Diagnostic Info: ").append(ce.getDiagnosticInfo()).append(DELIMITER);
            sb.append("Recoverable: ").append(ce.isRecoverable()).append(DELIMITER);
            sb.append("Transient: ").append(ce.isTransient()).append(DELIMITER);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                sb.append("Codec Error Code: ").append(ce.getErrorCode()).append(DELIMITER);
            }
        }

        sb.append(originalException.toString());
        return sb.toString();
    }

    private static void appendCodecCapabilitySummary(
            StringBuilder sb,
            MediaCodecInfo decoder,
            String mime,
            String label,
            int width,
            int height
    ) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.LOLLIPOP || decoder == null) {
            return;
        }
        try {
            MediaCodecInfo.VideoCapabilities caps = decoder.getCapabilitiesForType(mime).getVideoCapabilities();
            Range<Integer> widthRange = caps.getSupportedWidths();
            sb.append(label).append(" supported width range: ").append(widthRange).append(DELIMITER);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                try {
                    Range<Double> fpsRange = caps.getAchievableFrameRatesFor(width, height);
                    sb.append(label).append(" achievable FPS range: ").append(fpsRange).append(DELIMITER);
                } catch (IllegalArgumentException e) {
                    sb.append(label).append(" achievable FPS range: UNSUPPORTED!").append(DELIMITER);
                }
            }
        } catch (Throwable ignored) {
        }
    }
}
