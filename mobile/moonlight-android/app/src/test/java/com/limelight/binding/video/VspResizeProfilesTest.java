package com.limelight.binding.video;

import android.util.Size;
import com.limelight.preferences.StreamRouteProfile;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeMediaCapCatalog.VideoProfileEntry;
import com.limelight.vibe.VibeStreamProfile;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import java.util.ArrayList;
import java.util.List;
import static com.limelight.preferences.StreamPrefContract.FOLLOW_HOST;
import static com.limelight.preferences.StreamPrefContract.FOLLOW_LAN;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class VspResizeProfilesTest {
    private final VibeStreamProfile start = new VibeStreamProfile(1280, 720, 6000, 25000);

    // Match the host's per-entry bounds check. No independent maxima across entries.
    private static boolean accepts(List<VideoProfileEntry> entries, int codec, int w, int h, int fps) {
        for (VideoProfileEntry p : entries)
            if (p.codec == codec && p.maxWidth >= w && p.maxHeight >= h && p.maxFpsX100 >= fps) return true;
        return false;
    }

    @Test public void launchAt720pAllowsRealUpgradesWithoutSynthesizing4k144() {
        List<VideoProfileEntry> profiles = new ArrayList<>();
        List<Size> sizes = VspResizeProfiles.sizes(start, new Size(3200, 2136), null);
        VspResizeProfiles.append(profiles, 3, start, true, sizes, (w, h) -> {
            if (w == 3840 && h == 2160) return 6000;
            if (w == 3200 && h == 2136) return 14400;
            if (w == 2136 && h == 3200) return 9000;
            if (w == 1920 && h == 1080) return 24000;
            return 0;
        });
        assertTrue(accepts(profiles, 3, 1280, 720, 6000));
        assertTrue(accepts(profiles, 3, 1920, 1080, 24000));
        assertTrue(accepts(profiles, 3, 3200, 2136, 14400));
        assertTrue(accepts(profiles, 3, 2136, 3200, 9000));
        assertTrue(accepts(profiles, 3, 3840, 2160, 6000));
        assertFalse(accepts(profiles, 3, 3840, 2160, 14400));
        assertFalse(accepts(profiles, 3, 2136, 3200, 14400));
        assertFalse(accepts(profiles, 3, 3840, 3200, 6000));
        assertFalse(accepts(profiles, 2, 1280, 720, 6000));
        assertEquals(4, profiles.size());
    }

    @Test public void routeCustomSizeAndRotationAreIncludedWithoutChangingLaunchFallback() {
        StreamRouteProfile routes = new StreamRouteProfile("1280x720", "60", 25000,
                "2800x1752", "120", 12000, "1160x720", "30", 5000);
        List<Size> sizes = VspResizeProfiles.sizes(start, new Size(3200, 2136), routes);
        assertTrue(sizes.contains(new Size(2800, 1752)));
        assertTrue(sizes.contains(new Size(1752, 2800)));
        assertTrue(sizes.contains(new Size(1160, 720)));
        List<VideoProfileEntry> profiles = new ArrayList<>();
        VspResizeProfiles.append(profiles, 1, start, false, sizes, (w, h) -> 0);
        VspResizeProfiles.append(profiles, 2, start, true, sizes, (w, h) -> w == 2800 ? 12000 : 0);
        assertTrue(accepts(profiles, 1, 1280, 720, 6000));
        assertFalse(accepts(profiles, 1, 2800, 1752, 12000));
        assertTrue(accepts(profiles, 2, 2800, 1752, 12000));
        assertEquals(2, profiles.size());
    }

    @Test public void lanDefaultsPreserveFollowFlagsEvenWhenNumbersHaveNotChanged() {
        StreamRouteProfile routes = new StreamRouteProfile(FOLLOW_HOST, FOLLOW_HOST, 25000,
                FOLLOW_LAN, FOLLOW_LAN, 0, FOLLOW_LAN, FOLLOW_LAN, 0);
        long host = (3200L << 32) | (2136L << 16) | 14400;
        VibeStreamProfile resolved = routes.resolveConnected(null, 0, host, start);
        assertTrue(resolved.followResolution);
        assertTrue(resolved.followFrameRate);
        assertEquals(3200, resolved.width);
        assertEquals(2136, resolved.height);
        assertEquals(14400, resolved.fpsX100);
        StreamRouteProfile fixed = new StreamRouteProfile("3200x2136", "144", 25000,
                FOLLOW_LAN, FOLLOW_LAN, 0, FOLLOW_LAN, FOLLOW_LAN, 0);
        VibeStreamProfile unchanged = fixed.resolveConnected(null, 0, (1920L << 32) | (1080L << 16) | 6000, resolved);
        assertFalse(unchanged.followResolution);
        assertFalse(unchanged.followFrameRate);
        assertEquals(3200, unchanged.width);
        assertEquals(14400, unchanged.fpsX100);
    }
}
