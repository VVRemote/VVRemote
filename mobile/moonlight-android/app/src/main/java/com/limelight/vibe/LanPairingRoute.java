package com.limelight.vibe;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.RouteInfo;
import android.os.Build;

import androidx.annotation.Nullable;

import com.limelight.utils.NetHelper;

import java.io.IOException;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InetSocketAddress;

/** One discovery or pairing attempt. Never binds the process or caches an Android network. */
public final class LanPairingRoute {
    @Nullable private Network network;

    private LanPairingRoute(@Nullable Network network) {
        this.network = network;
    }

    public static LanPairingRoute forHost(Context context, String endpoint) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M || !VibeHostDiscoveryBridge.isStrictPhysicalLanHost(endpoint)) {
            return new LanPairingRoute(null);
        }
        String host = VibeNetworkPolicy.extractBareHostFromEndpoint(endpoint);
        long ip = NetHelper.parseIpv4ToLong(host);
        if (ip < 0) return new LanPairingRoute(null);
        try {
            InetAddress target = InetAddress.getByAddress(new byte[]{
                    (byte)(ip >>> 24), (byte)(ip >>> 16), (byte)(ip >>> 8), (byte)ip});
            ConnectivityManager cm = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
            return new LanPairingRoute(cm == null ? null : select(cm, target));
        } catch (IOException | RuntimeException unavailable) {
            return new LanPairingRoute(null);
        }
    }

    @Nullable
    private static Network select(ConnectivityManager cm, InetAddress target) {
        Network active = cm.getActiveNetwork();
        if (active == null || !outsideVpn(cm.getNetworkCapabilities(active))) return null;
        Network best = null;
        int longest = 0;
        boolean ambiguous = false;
        for (Network candidate : cm.getAllNetworks()) {
            NetworkCapabilities caps = cm.getNetworkCapabilities(candidate);
            if (caps == null) continue;
            if (!outsideVpn(caps)) return null;
            if ((!caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                    && !caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))
                    || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_RESTRICTED)
                    || (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                    && !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_SUSPENDED))) continue;
            LinkProperties lp = cm.getLinkProperties(candidate);
            if (lp == null || VibeNetworkPolicy.isTunnelOrVpnInterfaceName(lp.getInterfaceName())) continue;
            for (RouteInfo route : lp.getRoutes()) {
                if (route.isDefaultRoute() || !route.matches(target) ||
                        (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                                && route.getType() != RouteInfo.RTN_UNICAST)) continue;
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q ? route.hasGateway()
                        : route.getGateway() != null && !route.getGateway().isAnyLocalAddress()) continue;
                int prefix = route.getDestination().getPrefixLength();
                if (prefix > longest || (prefix == longest && candidate.equals(active))) {
                    best = candidate;
                    longest = prefix;
                    ambiguous = false;
                } else if (prefix == longest && !active.equals(best) && !candidate.equals(best)) {
                    ambiguous = true;
                }
            }
        }
        return ambiguous ? null : best;
    }

    private static boolean outsideVpn(@Nullable NetworkCapabilities caps) {
        return caps != null && !caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN);
    }

    void prepareUnicast(DatagramSocket socket, InetSocketAddress target) throws IOException {
        if (network != null) {
            try {
                network.bindSocket(socket);
            } catch (IOException | RuntimeException unavailable) {
                // The interface disappeared before the first packet. Keep the
                // unbound socket and the subsequent PIN request on system routing.
                network = null;
            }
        }
        // Replies to a unicast beacon must come from the requested IP and
        // port. Broadcast and multicast discovery use separate sockets.
        InetAddress ip = target.getAddress();
        if (ip == null || ip.isMulticastAddress() || ip.isAnyLocalAddress() || ip.isLoopbackAddress()) return;
        byte[] address = ip.getAddress();
        if (address.length == 4 && (address[3] & 255) == 255) return;
        socket.connect(target);
    }

    public long handle() {
        return network != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                ? network.getNetworkHandle() : 0L;
    }
}
