package com.limelight;

import org.junit.Test;
import static org.junit.Assert.assertEquals;

public class RelayConsentWatchTest {
    @Test public void canWaitBeyondDeadlineAndStillRecoverOrTimeoutOnARealFailure() {
        VspFirstFrameWatch watch = new VspFirstFrameWatch(0);
        assertEquals(VspFirstFrameWatch.Action.START_DECODER, watch.poll(5, 7, false, false, false));
        for (long t = 100; t <= 30_000; t += 100) {
            watch.holdForDecision(t);
            assertEquals(VspFirstFrameWatch.Action.WAIT, watch.poll(t, 7, true, false, false));
        }
        assertEquals(VspFirstFrameWatch.Action.REPAIR, watch.poll(31_000, 7, true, false, false));
        assertEquals(VspFirstFrameWatch.Action.READY, watch.poll(31_100, 7, true, true, false));
        assertEquals(VspFirstFrameWatch.Action.FIRST_FRAME_TIMEOUT, watch.poll(36_600, 7, true, false, false));
    }
}
