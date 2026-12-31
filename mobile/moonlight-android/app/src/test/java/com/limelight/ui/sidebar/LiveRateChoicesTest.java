package com.limelight.ui.sidebar;

import org.junit.Test;
import java.util.Arrays;
import java.util.List;
import static org.junit.Assert.*;
import static com.limelight.ui.sidebar.LiveRateChoices.Kind;
import static com.limelight.ui.sidebar.LiveRateChoices.Rate;

public class LiveRateChoicesTest {
    @Test public void tabletAt144CanChangeTo4kAt120WithoutAlteringFollowSettings() {
        Rate follow = new Rate(14400, Kind.LAN, "LAN");
        Rate host = new Rate(12000, Kind.HOST, "Host");
        Rate nativeRate = new Rate(14400, Kind.EXPLICIT, "144");
        Rate high = new Rate(12000, Kind.EXPLICIT, "120");
        List<Rate> choices = Arrays.asList(follow, new Rate(6000, Kind.EXPLICIT, "60"), high, nativeRate, host);
        LiveRateChoices uhd = new LiveRateChoices(choices, nativeRate, 12088);
        assertSame(high, uhd.selected);
        assertFalse(uhd.available.contains(nativeRate));
        assertFalse(uhd.available.contains(follow));
        assertSame(host, new LiveRateChoices(choices, host, 12088).selected);
        assertSame(follow, new LiveRateChoices(choices, follow, 14614).selected);
        assertSame(nativeRate, new LiveRateChoices(choices, nativeRate, 14614).selected);
        assertNull(new LiveRateChoices(choices, host, 0).selected);
    }
}
