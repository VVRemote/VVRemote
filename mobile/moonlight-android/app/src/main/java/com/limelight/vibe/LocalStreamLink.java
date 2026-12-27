package com.limelight.vibe;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import androidx.annotation.Nullable;
import com.limelight.utils.NetHelper;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.util.Enumeration;

/** Passive fallback for idle streams. Only called on the network worker after debounce. */
final class LocalStreamLink {
    private LocalStreamLink() {}

    static boolean sameSubnet(InetAddress a, InetAddress b, int prefix) {
        if (!(a instanceof Inet4Address) || !(b instanceof Inet4Address) || prefix < 8 || prefix > 30)
            return false;
        byte[] left = a.getAddress(), right = b.getAddress();
        for (int i = 0; i < 4 && prefix > 0; ++i, prefix -= 8) {
            int mask = 0xff & (0xff << (8 - Math.min(prefix, 8)));
            if (((left[i] ^ right[i]) & mask) != 0) return false;
        }
        return true;
    }

    static boolean independent(@Nullable Context context, String endpoint) {
        if (context == null || android.os.Build.VERSION.SDK_INT < 23) return false;
        String ip = NetHelper.extractCanonicalIpv4FromHost(VibeNetworkPolicy.extractBareHostFromEndpoint(endpoint));
        if (ip == null || !VibeHostDiscoveryBridge.isStrictPhysicalLanHost(ip)) return false;
        try {
            ConnectivityManager cm = (ConnectivityManager)context.getSystemService(Context.CONNECTIVITY_SERVICE);
            Network active = cm != null ? cm.getActiveNetwork() : null;
            LinkProperties main = active != null ? cm.getLinkProperties(active) : null;
            String mainIfName = (main != null && main.getInterfaceName() != null
                    && !VibeNetworkPolicy.isTunnelOrVpnInterfaceName(main.getInterfaceName()))
                    ? main.getInterfaceName() : null;
            InetAddress peer = InetAddress.getByName(ip); // canonical dotted IPv4 only
            if (mainIfName != null) {
                for (android.net.LinkAddress address : main.getLinkAddresses()) {
                    if (sameSubnet(peer,address.getAddress(),address.getPrefixLength())) return false;
                }
            }
            Enumeration<NetworkInterface> interfaces = NetworkInterface.getNetworkInterfaces();
            while (interfaces != null && interfaces.hasMoreElements()) {
                NetworkInterface nic = interfaces.nextElement();
                if ((mainIfName != null && mainIfName.equals(nic.getName())) || !nic.isUp() || nic.isLoopback()
                        || nic.isPointToPoint() || VibeNetworkPolicy.isTunnelOrVpnInterfaceName(nic.getName())) continue;
                for (InterfaceAddress address : nic.getInterfaceAddresses()) {
                    if (!peer.equals(address.getAddress()) && sameSubnet(peer,address.getAddress(),
                            address.getNetworkPrefixLength())) return true;
                }
            }
        } catch (Exception unavailable) {
            // Restricted interface enumeration must leave normal path recovery intact.
        }
        return false;
    }
}
