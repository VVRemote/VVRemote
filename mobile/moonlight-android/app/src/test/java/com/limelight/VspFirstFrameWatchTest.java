package com.limelight;

import static com.limelight.VspFirstFrameWatch.Action.*;
import static org.junit.Assert.assertEquals;
import org.junit.Test;

public class VspFirstFrameWatchTest {
    @Test public void staticLaunchRepairsAreBoundedAndStartOnlyAfterDecoderAttachment() {
        VspFirstFrameWatch watch = new VspFirstFrameWatch(0);
        assertEquals(WAIT, watch.poll(6400, 0, false, false, false));
        assertEquals(START_DECODER, watch.poll(6450, 11, false, false, false));
        assertEquals(WAIT, watch.poll(7400, 11, false, false, false));
        assertEquals(WAIT, watch.poll(7500, 11, true, false, false));
        assertEquals(WAIT, watch.poll(8399, 11, true, false, false));
        assertEquals(REPAIR, watch.poll(8400, 11, true, false, false));
        assertEquals(WAIT, watch.poll(8435, 11, true, false, false));
        assertEquals(REPAIR, watch.poll(9800, 11, true, false, false));
        assertEquals(REPAIR, watch.poll(12000, 11, true, false, false));
        assertEquals(WAIT, watch.poll(12949, 11, true, false, false));
        assertEquals(FIRST_FRAME_TIMEOUT, watch.poll(12950, 11, true, false, false));
    }

    @Test public void overdueTimerDoesNotBurstAndNewHandleDoesNotStartSecondDecoder() {
        VspFirstFrameWatch watch = new VspFirstFrameWatch(0);
        assertEquals(START_DECODER, watch.poll(0, 1, false, false, false));
        assertEquals(WAIT, watch.poll(1, 1, true, false, false));
        assertEquals(REPAIR, watch.poll(5100, 1, true, false, false));
        assertEquals(WAIT, watch.poll(5150, 1, true, false, false));
        assertEquals(WAIT, watch.poll(6700, 0, true, false, true));
        assertEquals(WAIT, watch.poll(6800, 2, true, false, false));
        assertEquals(READY, watch.poll(7700, 2, true, true, false));
        assertEquals(CONNECT_TIMEOUT, new VspFirstFrameWatch(0).poll(6500, 0, false, false, false));
    }
}
