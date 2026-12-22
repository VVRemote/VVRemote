package com.limelight.easytier;

import org.junit.Test;

import static org.junit.Assert.*;

public class EasyTierNetworkRecoveryTest {
    @Test public void newestNetworkRebuildsOnceAndAnOldWorkerCannotRestartIt() {
        EasyTierNetworkRecovery recovery = new EasyTierNetworkRecovery();
        assertEquals(0, recovery.observe(12));
        assertEquals(0, recovery.observe(12 | Long.MIN_VALUE));
        assertFalse(recovery.claim(0));
        long cellular = recovery.observe(13);
        long hotspot = recovery.observe(14);
        assertFalse(recovery.claim(cellular));
        assertTrue(recovery.claim(hotspot));
        assertFalse(recovery.claim(hotspot));
        assertEquals(0, recovery.observe(0));
        long wifi = recovery.observe(12);
        assertTrue(recovery.claim(0));
        assertFalse(recovery.claim(wifi));
    }
}
