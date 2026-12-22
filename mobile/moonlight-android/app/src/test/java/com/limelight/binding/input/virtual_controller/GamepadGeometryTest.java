package com.limelight.binding.input.virtual_controller;

import org.junit.Test;
import static com.limelight.binding.input.virtual_controller.VirtualControllerElement.*;
import static org.junit.Assert.*;

public class GamepadGeometryTest {
    @Test public void largeTabletsUseTouchSizedButtonsAndKeepThumbClustersApart() {
        GamepadGeometry pad = new GamepadGeometry(3200,2136,2.75f);
        assertEquals(1265,pad.gridHeight);
        assertEquals(175,pad.units(10));
        assertEquals(456,pad.units(26));
        assertTrue(pad.units(30) < 540);
        assertTrue(pad.y(EID_DPAD,pad.units(41),pad.units(30)) > 1400);
    }
    @Test public void leftAndRightKeysDoNotCrossCenterOrCoverSticks() {
        for (int[] dimensions : new int[][]{{3200,2136},{2136,3200},{2560,1440},{1920,1080},{1200,1080}}) {
            GamepadGeometry pad = new GamepadGeometry(dimensions[0],dimensions[1],2.75f);
            int w = pad.units(12);
            int left = pad.x(EID_LSB,0,w), right = pad.x(EID_RSB,0,w);
            int center = pad.x(EID_TOUCHPAD,0,pad.units(20));
            assertTrue(pad.units(34) < left);
            assertTrue(left + w <= center);
            assertTrue(right >= center + pad.units(20));
            assertTrue(right + w < pad.screenWidth - pad.units(30));
            assertTrue(pad.y(EID_LSB,0,pad.units(9)) + pad.units(9)
                    <= pad.y(EID_BACK,pad.units(64),pad.units(7)));
        }
    }
}
