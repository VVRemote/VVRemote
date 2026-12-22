package com.limelight.binding.video;

import android.os.Build;

import java.util.LinkedList;
import java.util.List;

/**
 * Static SoC / hardware video decoder capability prefix tables and quirk lists
 * used by {@link MediaCodecHelper}.
 */
final class CodecCapabilityLists {

    static final boolean SHOULD_BYPASS_SOFTWARE_BLOCK =
            Build.HARDWARE.equals("ranchu") || Build.HARDWARE.equals("cheets") || Build.BRAND.equals("Android-x86");

    static final List<String> preferredDecoders = new LinkedList<>();
    static final List<String> blacklistedDecoderPrefixes = new LinkedList<>();
    static final List<String> spsFixupBitstreamFixupDecoderPrefixes = new LinkedList<>();
    static final List<String> blacklistedAdaptivePlaybackPrefixes = new LinkedList<>();
    static final List<String> baselineProfileHackPrefixes = new LinkedList<>();
    static final List<String> directSubmitPrefixes = new LinkedList<>();
    static final List<String> constrainedHighProfilePrefixes = new LinkedList<>();
    static final List<String> whitelistedHevcDecoders = new LinkedList<>();
    static final List<String> refFrameInvalidationAvcPrefixes = new LinkedList<>();
    static final List<String> refFrameInvalidationHevcPrefixes = new LinkedList<>();
    static final List<String> useFourSlicesPrefixes = new LinkedList<>();

    static {
        directSubmitPrefixes.add("omx.qcom");
        directSubmitPrefixes.add("omx.sec");
        directSubmitPrefixes.add("omx.exynos");
        directSubmitPrefixes.add("omx.intel");
        directSubmitPrefixes.add("omx.brcm");
        directSubmitPrefixes.add("omx.TI");
        directSubmitPrefixes.add("omx.arc");
        directSubmitPrefixes.add("omx.nvidia");
        directSubmitPrefixes.add("c2.");

        refFrameInvalidationHevcPrefixes.add("omx.exynos");
        refFrameInvalidationHevcPrefixes.add("c2.exynos");

        if (!SHOULD_BYPASS_SOFTWARE_BLOCK) {
            blacklistedDecoderPrefixes.add("omx.google");
            blacklistedDecoderPrefixes.add("AVCDecoder");
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
                blacklistedDecoderPrefixes.add("OMX.ffmpeg");
            }
        }
        blacklistedDecoderPrefixes.add("OMX.qcom.video.decoder.hevcswvdec");
        blacklistedDecoderPrefixes.add("OMX.SEC.hevc.sw.dec");

        spsFixupBitstreamFixupDecoderPrefixes.add("omx.nvidia");
        spsFixupBitstreamFixupDecoderPrefixes.add("omx.qcom");
        spsFixupBitstreamFixupDecoderPrefixes.add("omx.brcm");

        baselineProfileHackPrefixes.add("omx.intel");
        blacklistedAdaptivePlaybackPrefixes.add("omx.intel");
        blacklistedAdaptivePlaybackPrefixes.add("omx.mtk");
        constrainedHighProfilePrefixes.add("omx.intel");

        if (Build.HARDWARE.equals("ranchu")) {
            whitelistedHevcDecoders.add("omx.google");
        }
        whitelistedHevcDecoders.add("omx.exynos");

        if (!Build.DEVICE.equalsIgnoreCase("shieldtablet")
                && !Build.DEVICE.equalsIgnoreCase("mocha")
                && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            whitelistedHevcDecoders.add("omx.nvidia");
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && Build.DEVICE.startsWith("BRAVIA_")) {
            whitelistedHevcDecoders.add("omx.mtk");
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && !Build.DEVICE.equalsIgnoreCase("sabrina")) {
            whitelistedHevcDecoders.add("omx.amlogic");
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            whitelistedHevcDecoders.add("omx.realtek");
        }
        whitelistedHevcDecoders.add("c2.");

        useFourSlicesPrefixes.add("omx.google");
        useFourSlicesPrefixes.add("AVCDecoder");
        useFourSlicesPrefixes.add("omx.ffmpeg");
        useFourSlicesPrefixes.add("c2.android");
    }

    private CodecCapabilityLists() {
    }
}
