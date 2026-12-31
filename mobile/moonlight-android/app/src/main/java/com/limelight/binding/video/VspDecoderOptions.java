package com.limelight.binding.video;

import android.app.Activity;
import android.util.Size;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.os.Build;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.LocalDisplayOptions;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.vibe.VibeMediaCapCatalog;
import com.limelight.vibe.VibeStreamProfile;
import com.google.gson.Gson;
import com.google.gson.JsonObject;
import java.util.ArrayList;
import java.util.List;

/** Check actual decoder size/rate pairs instead of combining unrelated maxima. */
public final class VspDecoderOptions {
    public static final int REUSE = 2, REGIONS = 8, CODEC = StreamPrefContract.CODEC_NEGOTIATION_BIT, MOVES = 32, DETAIL = 64, CENTER = 128;
    private static final String[] MIME = {"", "video/avc", "video/hevc", "video/av01"};

    private VspDecoderOptions() {}

    private static MediaCodecInfo find(int codec, int w, int h, int fpsX100) {
        if (codec < 1 || codec > 3 || w <= 0 || h <= 0 || fpsX100 < 1) return null;
        try {
            MediaCodecInfo best = null;
            for (MediaCodecInfo info : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
                if (info.isEncoder() || !VibeMediaCapCatalog.isHardwareDecoder(info)) continue;
                try {
                    MediaCodecInfo.CodecCapabilities caps = info.getCapabilitiesForType(MIME[codec]);
                    MediaCodecInfo.VideoCapabilities video = caps.getVideoCapabilities();
                    if (video == null || !video.areSizeAndRateSupported(w, h, fpsX100 / 100.0)) continue;
                    if (Build.VERSION.SDK_INT >= 30
                            && caps.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency))
                        return info;
                    if (best == null) best = info;
                } catch (RuntimeException unavailable) {
                    // A missing MIME on an otherwise usable decoder is normal.
                }
            }
            return best;
        } catch (RuntimeException noList) {
            return null;
        }
    }

    static int preference(PreferenceConfiguration prefs) {
        if (prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_AV1) return 3;
        if (prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_HEVC) return 2;
        if (prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_H264 || prefs.enableUltraLowLatency)
            return 1;
        return 0;
    }

    public static String offer(VibeMediaCapCatalog.CatalogSnapshot caps, PreferenceConfiguration prefs,
            VibeStreamProfile requested, boolean regularSurface, Activity activity,
            List<VibeMediaCapCatalog.VideoProfileEntry> offered) {
        final Gson gson = new Gson();
        JsonObject json =
                gson.fromJson(caps.forStandaloneAvc().forLaunch(prefs, regularSurface, requested.height > requested.width), JsonObject.class);
        int options = regularSurface ? REGIONS | DETAIL : 0;
        if (regularSurface && Build.VERSION.SDK_INT >= 23) options |= MOVES;
        List<VibeMediaCapCatalog.VideoProfileEntry> formats = new ArrayList<>();
        List<Size> sizes = VspResizeProfiles.sizes(requested,
                new LocalDisplayOptions(activity).landscape, prefs.routeProfile);
        boolean hasAvc = false;
        boolean center = regularSurface && Build.VERSION.SDK_INT >= 23
                && Math.max(requested.width, requested.height) >= 1280
                && Math.min(requested.width, requested.height) >= 720;
        for (int id = 1; id <= 3; id++) {
            if (!regularSurface && id == 3) continue;
            int w = requested.width, h = requested.height;
            MediaCodecInfo info = find(id, w, h, requested.fpsX100);
            if (info == null) continue;
            if (id == 1) hasAvc = true;
            if (center && find(id, VspFixedCenter.coded(w), VspFixedCenter.coded(h), requested.fpsX100) == null)
                center = false;
            // Extend only the decoder selected for the launch mode. Do not
            // turn an unsupported launch codec into a candidate via a larger mode.
            boolean low = false;
            MediaCodecInfo.VideoCapabilities video = null;
            try {
                MediaCodecInfo.CodecCapabilities supported = info.getCapabilitiesForType(MIME[id]);
                video = supported.getVideoCapabilities();
                low = Build.VERSION.SDK_INT >= 30
                        && supported.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency);
            } catch (RuntimeException unavailable) {
                // find() already validated the launch combination.
            }
            VspResizeProfiles.append(formats, id, requested, low, sizes, VspResizeProfiles.limits(video));
        }
        if (hasAvc) {
            options |= CODEC;
            if (center) options |= CENTER;
            json.add("videoProfiles", gson.toJsonTree(formats));
            if (offered != null) offered.addAll(formats);
        }
        json.addProperty("preferredDesktopCodec", preference(prefs));
        json.addProperty("desktopOptions", options);
        return gson.toJson(json);
    }

    public static int format(int codec) {
        return codec == 3    ? MoonBridge.VIDEO_FORMAT_AV1_MAIN8
                : codec == 2 ? MoonBridge.VIDEO_FORMAT_H265
                             : MoonBridge.VIDEO_FORMAT_H264;
    }

    public static boolean select(MediaCodecDecoderRenderer renderer, int codec, int w, int h, int rate) {
        MediaCodecInfo info = find(codec, w, h, rate);
        if (info == null) return codec == 1 && renderer.isAvcSupported();
        if (codec == 3)
            renderer.av1Decoder = info;
        else if (codec == 2)
            renderer.hevcDecoder = info;
        else
            renderer.avcDecoder = info;
        return true;
    }

    public static boolean supports(int codec, int width, int height, int fps) {
        return find(codec, width, height, fps) != null;
    }
}
