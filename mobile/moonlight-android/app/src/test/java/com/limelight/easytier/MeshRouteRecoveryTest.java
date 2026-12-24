package com.limelight.easytier;

import org.junit.Test;
import static org.junit.Assert.*;

public class MeshRouteRecoveryTest {
    private final MeshRouteRecovery state = new MeshRouteRecovery();
    private EasyTierPeerInspector.NetworkSnapshot snapshot(boolean server, boolean pending, boolean device) {
        return EasyTierPeerInspector.parse("{\"fixture\":{\"running\":true,\"bootstrap_connected\":"+server
                +",\"route_sync_pending\":"+pending+",\"local_virtual_ipv4\":\"10.144.8.1\",\"reachable_peers\":["
                + (device ? "{\"route_kind\":\"Relay\",\"virtual_ipv4\":\"10.144.8.2\"}" : "") + "]}}","fixture");
    }

    @Test public void nativeRetriesNeverCompeteWithTheWholeInstanceRejoin() {
        var managed = EasyTierPeerInspector.parse("{\"fixture\":{\"running\":true,"
                + "\"bootstrap_connected\":true,\"route_sync_pending\":true,\"route_sync_stalled\":true,"
                + "\"route_retry_managed\":true,\"reachable_peers\":[]}}", "fixture");
        assertTrue(managed.routeSyncStalled);
        assertTrue(managed.routeRetryManaged);
        for (long t = 0; t <= 600_000; t += 5000) {
            var current = t % 65_000 == 0 ? snapshot(false, false, false) : managed;
            assertFalse(state.due(t, current, false));
        }
    }

    @Test public void establishedServerWithNoRouteEventuallyRejoinsButNotContinuously() {
        var pending = snapshot(true,true,false);
        var reconnect = snapshot(false,false,false);
        for (long t=0; t<45000; t+=5000)
            assertFalse(state.due(t,t == 25000 ? reconnect : pending,false));
        assertTrue(state.due(45000,pending,false));
        for (long t=50000; t<170000; t+=5000) assertFalse(state.due(t,pending,false));
        assertTrue(state.due(170000,pending,false));
        for (long t=175000; t<475000; t+=5000) assertFalse(state.due(t,pending,false));
        assertTrue(state.due(475000,pending,false));
        for (long t=480000; t<780000; t+=5000) assertFalse(state.due(t,pending,false));
        assertTrue(state.due(780000,pending,false));
        assertFalse(state.due(785000,snapshot(true,false,true),false));
        for (long t=790000; t<835000; t+=5000) assertFalse(state.due(t,pending,false));
        assertTrue(state.due(835000,pending,false));
    }

    @Test public void activeStreamsAndSuspendedProcessesNeverUseAStaleDeadline() {
        var pending = snapshot(true,true,false);
        for(long t=0; t<45000; t+=5000) assertFalse(state.due(t,pending,false));
        assertFalse(state.due(45000,pending,true));
        assertFalse(state.due(50000,pending,false));
        assertFalse(state.due(120000,pending,false));
        for(long t=125000; t<165000; t+=5000) assertFalse(state.due(t,pending,false));
        assertTrue(state.due(165000,pending,false));
    }

    @Test public void noRejoinIfServerDownOrNoOtherComputerInRoomOrRoutePresent() {
        for (var sample : new EasyTierPeerInspector.NetworkSnapshot[]{
                snapshot(false,false,false), snapshot(true,false,false), snapshot(true,true,true)}) {
            for (long t=0; t<600000; t+=5000) assertFalse(state.due(t,sample,false));
        }
    }
}
