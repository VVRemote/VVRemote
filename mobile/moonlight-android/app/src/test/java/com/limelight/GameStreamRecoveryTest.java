package com.limelight;

import org.junit.Test;
import static com.limelight.GameStreamRecovery.Step.*;
import static org.junit.Assert.assertEquals;

public class GameStreamRecoveryTest {
    @Test public void idleLocalPatchesAreNotALostConnection() {
        assertEquals(IDLE, GameStreamRecovery.decide(0, false, false, false, false));
        assertEquals(IDLE, GameStreamRecovery.decide(1, false, false, false, false));
        assertEquals(IDLE, GameStreamRecovery.decide(66, true, true, true, true));
        assertEquals(REQUEST_PICTURE, GameStreamRecovery.decide(5, false, false, false, false));
        assertEquals(IDLE, GameStreamRecovery.decide(5, true, false, false, false));
        assertEquals(REBUILD_OUTPUT, GameStreamRecovery.decide(5, true, false, true, false));
        assertEquals(RECONNECT, GameStreamRecovery.decide(9, true, false, false, true));
    }
}
