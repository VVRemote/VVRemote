package com.limelight.computers;

import com.limelight.R;
import com.limelight.easytier.EasyTierPeerInspector;
import com.limelight.grid.PcGridAdapter;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import java.util.Collections;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33,shadows={ShadowMoonBridge.class})
public class ComputerMeshRoutesTest {
    private static EasyTierPeerInspector.NetworkSnapshot live() {
        return new EasyTierPeerInspector.NetworkSnapshot(true, "", Collections.emptyList(), null);
    }

    @Test public void visibleComputerUpdatesFromRelayToP2pWithoutLaunching() {
        ComputerDetails details = new ComputerDetails();
        details.state = ComputerDetails.State.ONLINE;
        details.activeAddress = details.easyTierAddress = new ComputerDetails.AddressTuple("10.144.8.1",47989);
        details.meshRouteCost = 2;
        assertEquals(R.string.vibe_route_relay,PcGridAdapter.resolveRouteDisplaySpec(details)[0]);
        assertTrue(ComputerMeshRoutes.apply(details,live(),1,false,false));
        assertEquals(R.string.vibe_route_easytier,PcGridAdapter.resolveRouteDisplaySpec(details)[0]);
        assertFalse(ComputerMeshRoutes.apply(details,live(),1,false,false));
        assertTrue(ComputerMeshRoutes.apply(details,live(),2,false,false));
        assertEquals(R.string.vibe_route_relay,PcGridAdapter.resolveRouteDisplaySpec(details)[0]);
    }

    @Test public void physicalLanWinsAndSocketIsNotProofOfHostAvailability() {
        ComputerDetails details = new ComputerDetails();
        details.state = ComputerDetails.State.ONLINE;
        details.activeAddress = details.localAddress = new ComputerDetails.AddressTuple("192.168.10.22",47989);
        details.easyTierAddress = new ComputerDetails.AddressTuple("10.144.7.12",47989);
        assertFalse(ComputerMeshRoutes.apply(details,live(),1,false,false));
        assertEquals(R.string.vibe_route_lan,PcGridAdapter.resolveRouteDisplaySpec(details)[0]);
        details.state = ComputerDetails.State.UNKNOWN;
        details.activeAddress = details.easyTierAddress;
        assertTrue(ComputerMeshRoutes.apply(details,live(),1,false,false));
        assertEquals(ComputerDetails.State.UNKNOWN, details.state);
        assertEquals(R.string.vibe_route_easytier,PcGridAdapter.resolveRouteDisplaySpec(details)[0]);
        details.state = ComputerDetails.State.OFFLINE;
        assertFalse(ComputerMeshRoutes.apply(details,live(),1,false,false));
        assertEquals(ComputerDetails.State.OFFLINE, details.state);
    }

    @Test public void callingHomeAndWaitingForRoutesNeverLooksLikeHostOffline() {
        ComputerDetails d = new ComputerDetails();
        d.easyTierAddress = new ComputerDetails.AddressTuple("10.144.1.4",47989);
        d.state = ComputerDetails.State.OFFLINE;
        var connecting = EasyTierPeerInspector.parse("{\"fixture\":{\"running\":true,"
                + "\"bootstrap_connected\":false,\"reachable_peers\":[]}}","fixture");
        var routing = EasyTierPeerInspector.parse("{\"fixture\":{\"running\":true,\"bootstrap_connected\":true,"
                + "\"route_sync_pending\":true,\"reachable_peers\":[]}}","fixture");
        assertTrue(ComputerMeshRoutes.apply(d,connecting,0,false,true));
        assertEquals(R.string.mesh_server_wait,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        assertTrue(ComputerMeshRoutes.apply(d,routing,0,false,true));
        assertEquals(R.string.mesh_route_wait,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        var stalled = EasyTierPeerInspector.parse("{\"fixture\":{\"running\":true,\"bootstrap_connected\":true,"
                + "\"route_sync_pending\":true,\"route_sync_stalled\":true,\"reachable_peers\":[]}}","fixture");
        assertTrue(ComputerMeshRoutes.apply(d,stalled,0,false,true));
        assertEquals(R.string.mesh_route_timeout,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        assertFalse(ComputerMeshRoutes.apply(d,stalled,0,false,true));
        assertEquals(ComputerDetails.State.OFFLINE,d.state);
        assertTrue(ComputerMeshRoutes.apply(d,live(),2,false,false));
        assertEquals(R.string.vibe_route_relay,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        assertEquals(ComputerDetails.State.OFFLINE,d.state);
        assertTrue(ComputerMeshRoutes.apply(d,live(),2,false,true));
        assertEquals(R.string.mesh_service_unavailable,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        assertTrue(ComputerMeshRoutes.apply(d,live(),0,false,true));
        assertEquals(R.string.vibe_route_offline,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
    }

    @Test public void returningToTheSameNetworkRechecksHostWithoutDiscardingRoute() {
        ComputerDetails d = new ComputerDetails();
        d.easyTierAddress = d.activeAddress = new ComputerDetails.AddressTuple("10.144.1.4",47989);
        d.meshRouteCost = 1;
        d.state = ComputerDetails.State.ONLINE;
        PollingTuple p = new PollingTuple(d,null);
        p.recheck(70_000, true, true);
        assertEquals(ComputerDetails.State.UNKNOWN, d.state);
        assertEquals(R.string.vibe_route_easytier,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        p.recheck(71_000, false, true);
        assertEquals(0,d.meshRouteCost);
        d.state = ComputerDetails.State.OFFLINE;
        ComputerMeshRoutes.apply(d, live(),0,p.awaitingDiscovery(75_999),true);
        assertEquals(R.string.vibe_route_probing, PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        ComputerMeshRoutes.apply(d, live(),0,p.awaitingDiscovery(76_000),true);
        assertEquals(R.string.vibe_route_offline, PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
    }

    @Test public void verifiedHostRemainsLaunchableWhileDirectOnlyWaitsForPunch() {
        var d = new ComputerDetails();
        d.activeAddress = d.easyTierAddress = new ComputerDetails.AddressTuple("10.144.1.4",47989);
        d.state = ComputerDetails.State.ONLINE;
        assertTrue(ComputerMeshRoutes.apply(d, live(), 2, false, false, true));
        assertEquals(ComputerDetails.State.ONLINE, d.state);
        assertEquals(R.string.mesh_direct_wait, PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        assertFalse(ComputerMeshRoutes.apply(d, live(), 2, false, false, true));
        assertTrue(ComputerMeshRoutes.apply(d, live(), 1, false, false, true));
        assertEquals(R.string.vibe_route_easytier, PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
    }

    @Test public void policyBlockedRelayWaitsForDirectAndDoesNotBlameTheHost() {
        var d = new ComputerDetails();
        d.activeAddress = d.easyTierAddress = new ComputerDetails.AddressTuple("10.144.1.4",47989);
        d.state = ComputerDetails.State.OFFLINE;
        assertTrue(ComputerMeshRoutes.apply(d,live(),2,false,true,true));
        assertEquals(R.string.mesh_direct_wait,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        assertTrue(ComputerMeshRoutes.apply(d,live(),1,false,false,true));
        assertEquals(R.string.vibe_route_easytier,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
        assertEquals(ComputerDetails.State.OFFLINE,d.state);
    }

    @Test public void routeDiscoveryWaitsForVerificationAndReportsFailuresAfterGrace() {
        var d = new ComputerDetails();
        d.activeAddress = d.easyTierAddress = new ComputerDetails.AddressTuple("10.144.1.4",47989);
        d.state = ComputerDetails.State.OFFLINE;
        ComputerMeshRoutes.apply(d,live(),2,true,true,false);
        assertEquals(ComputerDetails.MeshStage.VERIFYING,d.meshStage);
        ComputerMeshRoutes.apply(d,live(),2,false,true,false);
        assertEquals(R.string.mesh_service_unavailable,PcGridAdapter.resolveRouteDisplaySpec(d)[0]);
    }
}
