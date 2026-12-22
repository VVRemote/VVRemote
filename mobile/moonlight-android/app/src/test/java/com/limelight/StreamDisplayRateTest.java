package com.limelight;

import org.junit.Test;

import static org.junit.Assert.assertEquals;

public class StreamDisplayRateTest {
    private static StreamDisplayRate choose(float fps, boolean reduce, float... modes) {
        StreamDisplayRate rate = new StreamDisplayRate(2136, 3200, 1, fps, reduce);
        for (int i = 0; i < modes.length; ++i) rate.consider(2136, 3200, i + 1, modes[i]);
        return rate;
    }

    @Test public void alwaysRequestPeakForSamePanelRegardlessOfVideoRate() {
        for (float fps : new float[]{24, 30, 50, 59.94f, 60, 72, 90, 100, 120, 144, 165, 240}) {
            StreamDisplayRate rate = choose(fps, false, 120.00001f, 144.00002f, 90, 60.000004f, 50, 48, 30);
            assertEquals(144.00002f, rate.hz(), 0);
            assertEquals(2, rate.modeId());
        }
    }

    @Test public void reductionUsesStrictlyNextTierWithPeakFallback() {
        float[] rates = {120.00001f, 144.00002f, 90, 60.000004f, 50, 48, 30};
        for (int[] pair : new int[][]{{24,30}, {30,48}, {48,50}, {50,60}, {60,90}, {72,90},
                {90,120}, {100,120}, {120,144}, {144,144}, {240,144}}) {
            assertEquals(pair[1], Math.round(choose(pair[0], true, rates).hz()));
        }
        assertEquals(90f, choose(59.94f, true, 60.000004f, 120, 90).hz(), 0);
        assertEquals(144f, choose(119.88f, true, 120, 144, 90).hz(), 0);
    }

    @Test public void neverTradeResolutionForRefreshRate() {
        StreamDisplayRate selected = choose(60, false, 60, 90, 120);
        selected.consider(1080, 1920, 4, 240);
        selected.consider(2160, 3840, 5, 165);
        selected.consider(2136, 3199, 6, 144);
        assertEquals(3, selected.modeId());
        assertEquals(120f, selected.hz(), 0);
    }

    @Test public void stableAcrossEnumerationOrderAndDuplicateModeIds() {
        assertEquals(120f, choose(90, true, 144, 60, 120, 165, 90).hz(), 0);
        assertEquals(120f, choose(90, true, 90, 165, 120, 60, 144).hz(), 0);
        assertEquals(1, choose(60, false, 144, 120, 144).modeId());
        StreamDisplayRate rate = new StreamDisplayRate(1920, 1080, 9, 60, false);
        rate.consider(1920, 1080, 2, 120);
        rate.consider(1920, 1080, 9, 120);
        assertEquals(9, rate.modeId());
    }

    @Test public void rejectsInvalidRatesAndDoesNotInventMissingModes() {
        assertEquals(59.94f, choose(144, false, Float.NaN, 59.94f, 0, -1, Float.POSITIVE_INFINITY).hz(), 0);
        assertEquals(0, choose(120, true, 0, -1, Float.NaN).modeId());
        assertEquals(120f, choose(0, true, 60, 120, 90).hz(), 0);
    }
}
