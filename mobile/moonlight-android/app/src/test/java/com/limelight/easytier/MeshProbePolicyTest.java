package com.limelight.easytier;

import org.junit.Test;
import static org.junit.Assert.*;

public class MeshProbePolicyTest {
    private static final String TARGET = "10.144.4.5";

    private static EasyTierPeerInspector.NetworkSnapshot sample(int hops, double rtt, double server) {
        return EasyTierPeerInspector.parse("{\"e\":{\"running\":true,\"bootstrap_connected\":true,"
                + "\"bootstrap_rtt_us\":" + Math.round(1000*server) + ",\"reachable_peers\":[{"
                + "\"virtual_ipv4\":\"" + TARGET + "\",\"cost\":" + hops + ",\"rtt_us\":" + Math.round(rtt*1000)
                + "}]}}","e");
    }

    @Test public void respondsToActualRelayDelayWithoutExtendingDirectLanOrUnrelatedProbes() {
        var relay = sample(2,702,305);
        assertEquals(1654,MeshProbePolicy.timeoutMs(relay,TARGET));
        assertEquals(900,MeshProbePolicy.timeoutMs(relay,"10.144.4.6"));
        assertEquals(900,MeshProbePolicy.timeoutMs(sample(1,35,305),TARGET));
        assertEquals(900,MeshProbePolicy.timeoutMs(null,TARGET));
    }

    @Test public void missingOrExtremeLatencyHasBoundedBudget() {
        assertEquals(1350,MeshProbePolicy.timeoutMs(sample(2,0,0),TARGET));
        assertEquals(1690,MeshProbePolicy.timeoutMs(sample(2,0,360),TARGET));
        assertEquals(2400,MeshProbePolicy.timeoutMs(sample(2,8600,300),TARGET));
    }
}
