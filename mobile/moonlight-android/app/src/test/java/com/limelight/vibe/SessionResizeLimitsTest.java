package com.limelight.vibe;

import com.limelight.vibe.VibeMediaCapCatalog.VideoProfileEntry;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import org.junit.Test;
import static org.junit.Assert.*;

public class SessionResizeLimitsTest {
    private static VideoProfileEntry entry(int codec, int w, int h, int fps) {
        return new VideoProfileEntry(codec, 8, VibeMediaCapCatalog.CHROMA_420,
                VibeMediaCapCatalog.TRANSFER_SDR_BT709, w, h, fps, true, true);
    }

    @Test public void neverBorrowRatesFromAnotherCodecOrAnotherSize() {
        List<VideoProfileEntry> caps = Arrays.asList(entry(3, 3840, 2160, 12088),
                entry(3, 3200, 2136, 14614), entry(3, 2560, 1440, 24000), entry(2, 3840, 2160, 24000));
        assertEquals(12088, VibeVideoPlan.rateLimit(caps, 3, 3840, 2160));
        assertEquals(14614, VibeVideoPlan.rateLimit(caps, 3, 3200, 2136));
        assertEquals(24000, VibeVideoPlan.rateLimit(caps, 3, 2560, 1440));
        assertEquals(0, VibeVideoPlan.rateLimit(caps, 3, 2160, 3840));
        assertEquals(24000, VibeVideoPlan.rateLimit(Collections.emptyList(), 3, 3200, 2136));
    }
}
