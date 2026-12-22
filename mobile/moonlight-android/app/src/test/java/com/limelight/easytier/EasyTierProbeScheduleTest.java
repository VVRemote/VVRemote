package com.limelight.easytier;

import org.junit.Test;
import java.util.Collections;
import static org.junit.Assert.*;

public class EasyTierProbeScheduleTest {
    private static final String IP = "10.144.53.127";
    private final EasyTierProbeSchedule plan = new EasyTierProbeSchedule();

    private void route(boolean direct) {
        plan.observe(Collections.singletonList(IP), Collections.singletonList(
                new EasyTierPeerInspector.PeerSnapshot("fixture", IP, direct, 11, direct ? 1 : 2)));
    }

    @Test public void p2pBecomingReadyImmediatelyRetriesEvenAfterAnEarlierFailure() {
        route(false);
        assertTrue(plan.claim(IP, 1000));
        route(false);
        assertFalse(plan.claim(IP, 1100));
        route(true);
        assertTrue(plan.claim(IP, 1200));
        route(true);
        assertFalse(plan.claim(IP, 1300));
        assertTrue(plan.claim(IP, 2700));
    }

    @Test public void missingThenReappearingPeerDoesNotInheritLongCooldown() {
        route(true);
        assertTrue(plan.claim(IP, 100));
        plan.accepted(IP, 200);
        route(true);
        assertFalse(plan.claim(IP, 30000));
        plan.observe(Collections.emptyList(), Collections.emptyList());
        route(true);
        assertTrue(plan.claim(IP, 31000));
    }

    @Test public void failedProbesBackOffAndHealthyPeersStayQuiet() {
        route(true);
        long now = 0;
        for (long delay : new long[]{1500, 3000, 6000, 12000, 15000, 15000}) {
            assertTrue(plan.claim(IP, now));
            now += delay;
            assertFalse(plan.claim(IP, now - 1));
        }
        plan.accepted(IP, now);
        assertFalse(plan.claim(IP, now + 119999));
        assertTrue(plan.claim(IP, now + 120000));
    }
}
