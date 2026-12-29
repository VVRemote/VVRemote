package com.limelight.binding.video;

import android.media.MediaCodecInfo;
import android.util.Size;

import com.limelight.preferences.LocalDisplayOptions;
import com.limelight.preferences.StreamRouteProfile;
import com.limelight.vibe.VibeMediaCapCatalog;
import com.limelight.vibe.VibeMediaCapCatalog.VideoProfileEntry;
import com.limelight.vibe.VibeStreamProfile;

import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;

/** A profile is one supported size/rate combination, never independent decoder maxima. */
final class VspResizeProfiles {
    private VspResizeProfiles() {}

    interface RateLimit {
        int fpsX100(int width, int height);
    }

    static RateLimit limits(MediaCodecInfo.VideoCapabilities decoder) {
        return (w, h) -> {
            if (decoder == null) return 0;
            try {
                int top = (int) Math.min(24000, decoder.getSupportedFrameRatesFor(w, h).getUpper() * 100);
                if (top >= 1500 && decoder.areSizeAndRateSupported(w, h, top / 100.0)) return top;
                // Some devices round non-integral limits up during validation.
                top -= top % 100;
                return top >= 1500 && decoder.areSizeAndRateSupported(w, h, top / 100.0) ? top : 0;
            } catch (RuntimeException unavailable) {
                return 0;
            }
        };
    }

    private static void include(LinkedHashSet<Size> sizes, int width, int height) {
        if (width < 320 || height < 240 || width > 4096 || height > 4096 || ((width | height) & 1) != 0) return;
        sizes.add(new Size(width, height));
        if (height >= 320) sizes.add(new Size(height, width));
    }

    static List<Size> sizes(VibeStreamProfile start, Size local, StreamRouteProfile routes) {
        LinkedHashSet<Size> sizes = new LinkedHashSet<>();
        for (Size s : LocalDisplayOptions.resolutions(new Size(start.width, start.height)))
            include(sizes, s.getWidth(), s.getHeight());
        include(sizes, local.getWidth(), local.getHeight());
        if (routes != null) {
            for (int tier = StreamRouteProfile.TIER_LAN; tier <= StreamRouteProfile.TIER_RELAY; tier++) {
                VibeStreamProfile route = routes.resolveProfileForTier(tier, false);
                include(sizes, route.width, route.height);
            }
        }
        return new ArrayList<>(sizes);
    }

    static void append(List<VideoProfileEntry> entries, int codec, VibeStreamProfile start,
                       boolean lowLatency, List<Size> sizes, RateLimit decoder) {
        // find() has already verified the starting tuple even if optional range queries fail.
        int first = entries.size();
        entries.add(entry(codec, start.width, start.height, start.fpsX100, lowLatency));
        for (Size size : sizes) {
            int w = size.getWidth(), h = size.getHeight();
            int fps = decoder.fpsX100(w, h);
            if (fps < 1500) continue;
            // The host accepts a request only if a single entry covers all three
            // dimensions. Remove redundant entries within this decoder only.
            boolean covered = false;
            for (int i = entries.size() - 1; i >= first; i--) {
                VideoProfileEntry p = entries.get(i);
                if (p.maxWidth >= w && p.maxHeight >= h && p.maxFpsX100 >= fps) {
                    covered = true;
                    break;
                }
                if (p.maxWidth <= w && p.maxHeight <= h && p.maxFpsX100 <= fps) entries.remove(i);
            }
            if (!covered) entries.add(entry(codec, w, h, fps, lowLatency));
        }
    }

    private static VideoProfileEntry entry(int codec, int w, int h, int fps, boolean lowLatency) {
        return new VideoProfileEntry(codec, 8, VibeMediaCapCatalog.CHROMA_420,
                VibeMediaCapCatalog.TRANSFER_SDR_BT709, w, h, fps, true, lowLatency);
    }
}
