package com.limelight.vibe;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertTrue;

public class VspSyntheticFixtureMatrixTest {

    @Test
    public void testRoutingSeparatesClashFakeIpFromSyntheticBus() {
        String[] routableTargets = {
                "198.18.0.1:47999",
                "198.18.128.42:47999",
                "198.18.255.254:47999",
                "203.0.113.77:47999"
        };
        for (String ep : routableTargets) {
            assertFalse("Expected routable endpoint: " + ep,
                    VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint(ep));
        }

        String[] syntheticTargets = {
                "198.19.254.0:47999",
                "198.19.254.1:47999",
                "198.19.254.255:47999",
                "[::ffff:198.19.254.88]:47999"
        };
        for (String ep : syntheticTargets) {
            assertTrue("Expected synthetic bus rejection: " + ep,
                    VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint(ep));
        }
    }

    @Test
    public void testVp01ProbeBuilds76ByteFrames() {
        for (int hostIdx = 0; hostIdx < 8; hostIdx++) {
            byte[] pk = new byte[32];
            byte[] txId = new byte[12];
            for (int i = 0; i < 32; i++) {
                pk[i] = (byte) ((hostIdx * 37 + i * 13 + 7) & 0xFF);
            }
            for (int i = 0; i < 12; i++) {
                txId[i] = (byte) ((hostIdx * 19 + i + 0x30) & 0x7F);
            }
            long tWindowA = VibePhysicalNicStunProber.deriveVp01PunchToken(pk, 6_000_000L + hostIdx);
            long tWindowB = VibePhysicalNicStunProber.deriveVp01PunchToken(pk, 6_000_100L + hostIdx);
            assertNotEquals(tWindowA, tWindowB);

            byte[] req = VibePhysicalNicStunProber.buildVspZeroAmpStunRequest76B(txId, tWindowA);
            assertEquals(76, req.length);
        }
    }
}
