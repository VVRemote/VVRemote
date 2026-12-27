package com.limelight.vibe;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.IpPrefix;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.RouteInfo;

import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.IOException;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import org.mockito.InOrder;
import java.util.Collections;

import static android.net.NetworkCapabilities.*;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertThrows;
import static org.mockito.Mockito.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class LanPairingRouteTest {
    private static final String HOST = "192.168.11.35:47999";
    private Context app;
    private ConnectivityManager manager;
    private Network cell;
    private Network wifi;
    private Network wired;

    @Test public void pinUsesThePortFromTheSameLiveAnnouncement() {
        VibeHostDiscoveryBridge.LanHostAnnouncement announcement =
                new VibeHostDiscoveryBridge.LanHostAnnouncement();
        announcement.ed25519PubkeyHex = "ce".repeat(32);
        announcement.quicPort = 45000;
        LanPairTarget target = new LanPairTarget(HOST, announcement.ed25519PubkeyHex, announcement, 17L);
        assertEquals("192.168.11.35:45000", target.endpoint);
        assertEquals(17L, target.network);
        assertEquals(announcement.ed25519PubkeyHex, target.expected);
        com.limelight.nvstream.http.ComputerDetails details = new com.limelight.nvstream.http.ComputerDetails();
        target.rememberVerifiedPort(details, "192.168.11.35");
        assertEquals(target.endpoint, VibeNetworkPolicy.resolveVspQuicEndpoint(
                details.localAddress.address, details.localAddress.port, null));
        assertThrows(EnrollmentFailure.class, () -> new LanPairTarget(HOST, "cb".repeat(32), announcement, 17L));
    }

    @Test public void missingBeaconDoesNotEraseAPreviouslyKnownIdentity() {
        String expected = "ef".repeat(32);
        LanPairTarget target = new LanPairTarget(HOST, expected, null, 0);
        assertEquals(expected, target.expected);
        assertEquals(HOST, target.endpoint);
        assertEquals(0L, target.network);
    }

    @Before public void setup() throws Exception {
        app = mock(Context.class);
        manager = mock(ConnectivityManager.class);
        when(app.getSystemService(Context.CONNECTIVITY_SERVICE)).thenReturn(manager);
        cell = network(TRANSPORT_CELLULAR, 101L, 0);
        wifi = network(TRANSPORT_WIFI, 202L, 24);
        wired = network(TRANSPORT_ETHERNET, 303L, 16);
        when(manager.getActiveNetwork()).thenReturn(cell);
        when(manager.getAllNetworks()).thenReturn(new Network[]{cell, wired, wifi});
    }

    private Network network(int transport, long handle, int prefix) throws Exception {
        Network network = mock(Network.class);
        when(network.getNetworkHandle()).thenReturn(handle);
        NetworkCapabilities caps = mock(NetworkCapabilities.class);
        when(caps.hasTransport(transport)).thenReturn(true);
        when(caps.hasCapability(NET_CAPABILITY_NOT_VPN)).thenReturn(transport != TRANSPORT_VPN);
        when(caps.hasCapability(NET_CAPABILITY_NOT_RESTRICTED)).thenReturn(true);
        when(caps.hasCapability(NET_CAPABILITY_NOT_SUSPENDED)).thenReturn(true);
        when(manager.getNetworkCapabilities(network)).thenReturn(caps);
        LinkProperties properties = mock(LinkProperties.class);
        RouteInfo route = mock(RouteInfo.class);
        when(route.getType()).thenReturn(RouteInfo.RTN_UNICAST);
        when(route.matches(any(InetAddress.class))).thenReturn(true);
        when(route.isDefaultRoute()).thenReturn(prefix == 0);
        IpPrefix destination = mock(IpPrefix.class);
        when(destination.getPrefixLength()).thenReturn(prefix);
        when(route.getDestination()).thenReturn(destination);
        when(properties.getRoutes()).thenReturn(Collections.singletonList(route));
        when(manager.getLinkProperties(network)).thenReturn(properties);
        return network;
    }

    @Test public void directWifiBeatsCellDefaultAndSharesOneHandleWithTheProbe() throws Exception {
        DatagramSocket probe = mock(DatagramSocket.class);
        LanPairingRoute selected = LanPairingRoute.forHost(app, HOST);
        InetSocketAddress target = beaconTarget();
        selected.prepareUnicast(probe, target);
        InOrder order = inOrder(wifi, probe);
        order.verify(wifi).bindSocket(probe);
        order.verify(probe).connect(target);
        assertEquals(202L, selected.handle());
        verify(manager, never()).bindProcessToNetwork(any());
    }

    @Test public void routeChangeIsSeenOnNextAttemptAndGoneNetworkIsNotReused() throws Exception {
        LanPairingRoute prior = LanPairingRoute.forHost(app, HOST);
        DatagramSocket probe = mock(DatagramSocket.class);
        doThrow(new IOException()).when(wifi).bindSocket(probe);
        prior.prepareUnicast(probe, beaconTarget());
        verify(probe).connect(beaconTarget());
        assertEquals(0L, prior.handle());
        when(manager.getAllNetworks()).thenReturn(new Network[]{cell, wired});
        assertEquals(303L, LanPairingRoute.forHost(app, HOST).handle());
    }

    private static InetSocketAddress beaconTarget() throws Exception {
        return new InetSocketAddress(InetAddress.getByAddress(new byte[]{(byte)192,(byte)168,11,35}), 47998);
    }

    @Test public void unicastRetainsTheExactBeaconPeerOnSystemRouting() throws Exception {
        DatagramSocket socket = mock(DatagramSocket.class);
        when(manager.getActiveNetwork()).thenReturn(null);
        LanPairingRoute route = LanPairingRoute.forHost(app, HOST);
        route.prepareUnicast(socket, beaconTarget());
        verify(socket).connect(beaconTarget());
        verifyNoMoreInteractions(socket);
        assertEquals(0L, route.handle());
    }

    @Test public void groupDestinationsDoNotBecomeConnectedPeers() throws Exception {
        DatagramSocket socket = mock(DatagramSocket.class);
        when(manager.getActiveNetwork()).thenReturn(null);
        LanPairingRoute route = LanPairingRoute.forHost(app, HOST);
        for (byte[] group : new byte[][]{{(byte)239,1,2,3},{-1,-1,-1,-1},{(byte)192,(byte)168,11,-1},{0,0,0,0}}) {
            route.prepareUnicast(socket, new InetSocketAddress(InetAddress.getByAddress(group),47998));
        }
        route.prepareUnicast(socket, InetSocketAddress.createUnresolved("pc.local",47998));
        verifyNoInteractions(socket);
    }

    @Test public void vpnRestrictedNetworksAndRemoteAddressesUseSystemPolicy() throws Exception {
        for (String host : new String[]{"10.144.0.2", "10.126.0.2", "100.64.0.5", "pc.local",
                "[fd56:5350:100::1]:47999", "203.0.113.10"}) {
            assertEquals(0L, LanPairingRoute.forHost(app, host).handle());
        }
        Network vpn = network(TRANSPORT_VPN, 404L, 24);
        when(manager.getActiveNetwork()).thenReturn(vpn);
        assertEquals(0L, LanPairingRoute.forHost(app, HOST).handle());
        when(manager.getActiveNetwork()).thenReturn(cell);
        when(manager.getAllNetworks()).thenReturn(new Network[]{wifi, vpn});
        assertEquals(0L, LanPairingRoute.forHost(app, HOST).handle());
        when(manager.getAllNetworks()).thenReturn(new Network[]{wifi});
        when(manager.getNetworkCapabilities(wifi).hasCapability(NET_CAPABILITY_NOT_RESTRICTED)).thenReturn(false);
        assertEquals(0L, LanPairingRoute.forHost(app, HOST).handle());
    }

    @Test public void gatewayUnmatchedAndAmbiguousRoutesDoNotOverrideSystemRouting() throws Exception {
        RouteInfo route = manager.getLinkProperties(wifi).getRoutes().get(0);
        when(manager.getAllNetworks()).thenReturn(new Network[]{wifi});
        when(route.hasGateway()).thenReturn(true);
        assertEquals(0L, LanPairingRoute.forHost(app, HOST).handle());
        when(route.hasGateway()).thenReturn(false);
        when(route.matches(any(InetAddress.class))).thenReturn(false);
        assertEquals(0L, LanPairingRoute.forHost(app, HOST).handle());
        when(route.matches(any(InetAddress.class))).thenReturn(true);
        Network other = network(TRANSPORT_ETHERNET, 505L, 24);
        when(manager.getAllNetworks()).thenReturn(new Network[]{wifi, other});
        assertEquals(0L, LanPairingRoute.forHost(app, HOST).handle());
        when(manager.getActiveNetwork()).thenReturn(other);
        assertEquals(505L, LanPairingRoute.forHost(app, HOST).handle());
    }
}
