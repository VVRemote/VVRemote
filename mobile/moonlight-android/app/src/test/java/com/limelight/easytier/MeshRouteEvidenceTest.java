package com.limelight.easytier;

import android.content.Context;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import androidx.test.core.app.ApplicationProvider;

import com.limelight.R;
import com.limelight.grid.PcGridAdapter;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.shadows.ShadowGameManager;
import org.junit.Before;
import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, qualifiers="zh-rCN-w1164dp-h776dp-land-night",
        shadows={ShadowMoonBridge.class, ShadowGameManager.class})
public class MeshRouteEvidenceTest {
    private Context app;
    private static final String LINK = "{\"running\":true,\"bootstrap_connected\":true,"
            + "\"local_virtual_ipv4\":\"10.144.11.5\",\"bootstrap_rtt_us\":167700,";
    private static final String PC = "{\"hostname\":\"test-pc\",\"virtual_ipv4\":\"10.144.9.2\","
            + "\"rtt_us\":14000,\"route_kind\":\"%s\"}";

    @Before public void prepare() {
        app = ApplicationProvider.getApplicationContext();
        app.getSharedPreferences(EasyTierConfig.PREFS_NAME,Context.MODE_PRIVATE).edit().clear()
                .putBoolean(EasyTierConfig.KEY_ENABLED, false).apply();
        EasyTierConfig.invalidateCache();
    }
    @After public void reset() {
        app.getSharedPreferences(EasyTierConfig.PREFS_NAME,Context.MODE_PRIVATE).edit().clear().apply();
        EasyTierConfig.invalidateCache();
    }

    private EasyTierPeerInspector.NetworkSnapshot snapshot(String object) {
        return EasyTierPeerInspector.parse("{\"fixture\":" + object + "}", "fixture");
    }

    @Test public void serverRoundTripIsSeparateFromDeviceDiscovery() {
        var peers = snapshot(LINK + "\"route_sync_pending\":true,\"reachable_peers\":[]}");
        assertTrue(peers.bootstrapConnected);
        assertTrue(peers.routeSyncPending);
        assertEquals(167.7, peers.bootstrapRttMs, 0.001);
        assertTrue(peers.discoverablePeerVirtualIps().isEmpty());
        assertTrue(peers.peers.isEmpty());
    }

    @Test public void serverRowShowsLatencyWithoutP2pBadgeOrDeviceCount() {
        try (var activity = Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            var ctx = activity.get();
            app.getSharedPreferences(EasyTierConfig.PREFS_NAME,Context.MODE_PRIVATE).edit()
                    .putString(EasyTierConfig.KEY_NETWORK_NAME,"fixture")
                    .putBoolean(EasyTierConfig.KEY_ENABLED,true)
                    .putBoolean(EasyTierConfig.KEY_USE_PUBLIC_SERVER,false)
                    .putString(EasyTierConfig.KEY_PEER_URLS,"wss://test.invalid:443").apply();
            EasyTierConfig.invalidateCache();
            var data = snapshot(LINK + "\"route_sync_pending\":true,\"reachable_peers\":[]}");
            LinearLayout list = new LinearLayout(ctx);
            TextView count = new TextView(ctx);
            EasyTierMeshModalHelper.populateMeshNodesList(ctx,list,count,EasyTierConfig.read(app),data,()->{},()->{});
            assertEquals(ctx.getString(R.string.mesh_group_count,1,0),count.getText().toString());
            assertEquals(2, list.getChildCount());
            View server = list.getChildAt(1);
            TextView role = server.findViewById(R.id.etPeerRouteLabel);
            TextView stats = server.findViewById(R.id.etPeerIpAndRtt);
            assertEquals(ctx.getString(R.string.mesh_server_role),role.getText().toString());
            assertEquals(ctx.getString(R.string.mesh_server_latency,167.7),stats.getText().toString());
        }
    }

    @Test public void cardTracksPendingThenRelayThenDirectAndLostNetwork() {
        ComputerDetails details = new ComputerDetails();
        details.uuid = "fixture";
        details.activeAddress = details.easyTierAddress = new ComputerDetails.AddressTuple("10.144.9.2",47989);
        details.state = ComputerDetails.State.OFFLINE;
        details.meshStage = ComputerDetails.MeshStage.ROUTES;
        assertEquals(R.string.mesh_route_wait,PcGridAdapter.resolveRouteDisplaySpec(details)[0]);
        assertEquals(ComputerDetails.MeshStage.ROUTES, new ComputerDetails(details).meshStage);
        details.meshStage = ComputerDetails.MeshStage.NONE;
        details.meshRouteCost = 1;
        assertEquals(R.string.mesh_service_unavailable,PcGridAdapter.resolveRouteDisplaySpec(details)[0]);
        for (String route : new String[]{"Relay","Direct"}) {
            var data = snapshot(LINK + "\"reachable_peers\":[" + String.format(PC,route) + "]}");
            assertEquals(1, data.discoverablePeerVirtualIps().size());
            assertEquals(14, data.peers.get(0).latencyMs, 0.001);
            assertEquals(167.7, data.bootstrapRttMs, 0.001);
            assertFalse(data.routeSyncPending);
            details.meshRouteCost = data.peers.get(0).cost;
            details.state = ComputerDetails.State.ONLINE;
            assertEquals(route.equals("Relay") ? R.string.vibe_route_relay : R.string.vibe_route_easytier,
                    PcGridAdapter.resolveRouteDisplaySpec(details)[0]);
        }
        details.state = ComputerDetails.State.OFFLINE;
        details.meshRouteCost = 0;
        assertEquals(R.string.vibe_route_offline, PcGridAdapter.resolveRouteDisplaySpec(details)[0]);
    }

    @Test public void stoppedPipeCannotClaimLiveBootstrapRtt() {
        var snap = snapshot("{\"running\":false,\"bootstrap_connected\":false,"
                + "\"route_sync_pending\":true,\"bootstrap_rtt_us\":167700,\"reachable_peers\":[]}");
        assertFalse(snap.routeSyncPending);
        assertTrue(snap.bootstrapRttMs < 0);
    }
}
