package com.limelight.binding.video;

import android.annotation.TargetApi;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.util.Range;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.List;

/**
 * Codec capability selector and HDR10 static metadata / color-aspect configurator.
 */
final class MediaCodecDecoderSelector {

    private MediaCodecDecoderSelector() {
    }

    static MediaCodecInfo findAvcDecoder() {
        MediaCodecInfo decoder = MediaCodecHelper.findProbableSafeDecoder(
                "video/avc", MediaCodecInfo.CodecProfileLevel.AVCProfileHigh);
        if (decoder == null) {
            decoder = MediaCodecHelper.findFirstDecoder("video/avc");
        }
        return decoder;
    }

    @TargetApi(Build.VERSION_CODES.LOLLIPOP)
    static boolean decoderCanMeetPerformancePoint(
            MediaCodecInfo.VideoCapabilities caps,
            int initialWidth,
            int initialHeight,
            PreferenceConfiguration prefs
    ) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            MediaCodecInfo.VideoCapabilities.PerformancePoint targetPerfPoint =
                    new MediaCodecInfo.VideoCapabilities.PerformancePoint(
                            initialWidth, initialHeight, Math.round(prefs.fps));
            List<MediaCodecInfo.VideoCapabilities.PerformancePoint> perfPoints =
                    caps.getSupportedPerformancePoints();
            if (perfPoints != null) {
                for (MediaCodecInfo.VideoCapabilities.PerformancePoint perfPoint : perfPoints) {
                    if (perfPoint.covers(targetPerfPoint)) {
                        return true;
                    }
                }
                return false;
            }
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            try {
                Range<Double> fpsRange = caps.getAchievableFrameRatesFor(initialWidth, initialHeight);
                if (fpsRange != null) {
                    return prefs.fps <= fpsRange.getUpper();
                }
            } catch (IllegalArgumentException e) {
                return false;
            }
        }

        return caps.areSizeAndRateSupported(initialWidth, initialHeight, prefs.fps);
    }

    private static boolean canMeetWithCandidateAndNotFallback(
            MediaCodecInfo candidateInfo,
            String candidateMime,
            MediaCodecInfo fallbackInfo,
            String fallbackMime,
            int initialWidth,
            int initialHeight,
            PreferenceConfiguration prefs
    ) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.LOLLIPOP
                || candidateInfo == null || fallbackInfo == null) {
            return false;
        }
        MediaCodecInfo.VideoCapabilities fallbackCaps =
                fallbackInfo.getCapabilitiesForType(fallbackMime).getVideoCapabilities();
        MediaCodecInfo.VideoCapabilities candidateCaps =
                candidateInfo.getCapabilitiesForType(candidateMime).getVideoCapabilities();
        return !decoderCanMeetPerformancePoint(fallbackCaps, initialWidth, initialHeight, prefs)
                && decoderCanMeetPerformancePoint(candidateCaps, initialWidth, initialHeight, prefs);
    }

    static MediaCodecInfo findHevcDecoder(
            PreferenceConfiguration prefs,
            boolean requestedHdr,
            int initialWidth,
            int initialHeight,
            MediaCodecInfo avcDecoder
    ) {
        if (prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_H264) {
            return null;
        }

        MediaCodecInfo hevcDecoderInfo = MediaCodecHelper.findProbableSafeDecoder("video/hevc", -1);
        if (hevcDecoderInfo != null && !MediaCodecHelper.decoderIsWhitelistedForHevc(hevcDecoderInfo)) {
            LimeLog.info("Found HEVC decoder, but it's not whitelisted - " + hevcDecoderInfo.getName());
            if (prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_HEVC) {
                LimeLog.info("Forcing HEVC enabled despite non-whitelisted decoder");
            } else if (requestedHdr) {
                LimeLog.info("Forcing HEVC enabled for HDR streaming");
            } else if (initialWidth > 4096 || initialHeight > 4096) {
                LimeLog.info("Forcing HEVC enabled for over 4K streaming");
            } else if (avcDecoder != null && canMeetWithCandidateAndNotFallback(
                    hevcDecoderInfo, "video/hevc", avcDecoder, "video/avc",
                    initialWidth, initialHeight, prefs)) {
                LimeLog.info("Using non-whitelisted HEVC decoder to meet performance point");
            } else {
                return null;
            }
        }
        return hevcDecoderInfo;
    }

    static MediaCodecInfo findAv1Decoder(
            PreferenceConfiguration prefs,
            int initialWidth,
            int initialHeight,
            MediaCodecInfo avcDecoder,
            MediaCodecInfo hevcDecoder
    ) {
        if (prefs.videoFormat != PreferenceConfiguration.FormatOption.FORCE_AV1) {
            return null;
        }

        MediaCodecInfo decoderInfo = MediaCodecHelper.findProbableSafeDecoder("video/av01", -1);
        if (decoderInfo != null && !MediaCodecHelper.isDecoderWhitelistedForAv1(decoderInfo)) {
            LimeLog.info("Found AV1 decoder, but it's not whitelisted - " + decoderInfo.getName());
            if (prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_AV1) {
                LimeLog.info("Forcing AV1 enabled despite non-whitelisted decoder");
            } else if (hevcDecoder != null && canMeetWithCandidateAndNotFallback(
                    decoderInfo, "video/av01", hevcDecoder, "video/hevc",
                    initialWidth, initialHeight, prefs)) {
                LimeLog.info("Using non-whitelisted AV1 decoder to meet performance point");
            } else if (hevcDecoder == null && avcDecoder != null && canMeetWithCandidateAndNotFallback(
                    decoderInfo, "video/av01", avcDecoder, "video/avc",
                    initialWidth, initialHeight, prefs)) {
                LimeLog.info("Using non-whitelisted AV1 decoder to meet performance point");
            } else {
                return null;
            }
        }
        return decoderInfo;
    }

    static boolean isHevcMain10Hdr10Supported(MediaCodecInfo hevcDecoder) {
        if (hevcDecoder == null) {
            return false;
        }
        for (MediaCodecInfo.CodecProfileLevel profileLevel :
                hevcDecoder.getCapabilitiesForType("video/hevc").profileLevels) {
            if (profileLevel.profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10HDR10) {
                LimeLog.info("HEVC decoder " + hevcDecoder.getName() + " supports HEVC Main10 HDR10");
                return true;
            }
        }
        return false;
    }

    static boolean isAv1Main10Supported(MediaCodecInfo av1Decoder) {
        if (av1Decoder == null) {
            return false;
        }
        for (MediaCodecInfo.CodecProfileLevel profileLevel :
                av1Decoder.getCapabilitiesForType("video/av01").profileLevels) {
            if (profileLevel.profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10HDR10) {
                LimeLog.info("AV1 decoder " + av1Decoder.getName() + " supports AV1 Main 10 HDR10");
                return true;
            }
        }
        return false;
    }

    static boolean hasValidHdrMetadata(byte[] meta) {
        if (meta == null || meta.length < 24) {
            return false;
        }
        for (int i = 0; i < 24; i++) {
            if (meta[i] != 0) {
                return true;
            }
        }
        return false;
    }

    static void applyColorAspectsToFormat(
            MediaFormat format,
            boolean activeHdr,
            byte[] metaSnapshot,
            int preferredColorRange,
            int preferredColorSpace
    ) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
            return;
        }
        format.setInteger(MediaFormat.KEY_COLOR_RANGE,
                (!activeHdr && preferredColorRange == MoonBridge.COLOR_RANGE_FULL)
                        ? MediaFormat.COLOR_RANGE_FULL : MediaFormat.COLOR_RANGE_LIMITED);
        if (activeHdr) {
            format.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT2020);
            format.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_ST2084);
        } else {
            format.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO);
            switch (preferredColorSpace) {
                case MoonBridge.COLORSPACE_REC_601:
                    format.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT601_NTSC);
                    break;
                case MoonBridge.COLORSPACE_REC_709:
                    format.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709);
                    break;
                case MoonBridge.COLORSPACE_REC_2020:
                    format.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT2020);
                    break;
                default:
                    break;
            }
        }

        if (activeHdr && hasValidHdrMetadata(metaSnapshot)) {
            ByteBuffer hdrStaticInfo = ByteBuffer.allocate(25).order(ByteOrder.LITTLE_ENDIAN);
            ByteBuffer hdrMetadata = ByteBuffer.wrap(metaSnapshot, 0, 24).order(ByteOrder.LITTLE_ENDIAN);
            hdrStaticInfo.put((byte) 0);
            for (int i = 0; i < 12; i++) {
                hdrStaticInfo.putShort(hdrMetadata.getShort());
            }
            hdrStaticInfo.rewind();
            format.setByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO, hdrStaticInfo);
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            format.removeKey(MediaFormat.KEY_HDR_STATIC_INFO);
        } else {
            format.setByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO, null);
        }
    }

}
