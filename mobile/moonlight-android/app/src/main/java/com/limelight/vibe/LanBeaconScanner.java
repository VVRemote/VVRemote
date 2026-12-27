package com.limelight.vibe;

import android.content.Context;
import android.net.Network;
import android.text.TextUtils;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierPeerInspector;
import com.limelight.utils.NetHelper;

import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Enumeration;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

/**
 * Multi-interface LAN & Wi-Fi Hotspot beacon scanner ({@code 47998/udp}).
 *
 * <p>Binds a dedicated {@link DatagramSocket} on each active physical RFC 1918 interface
 * (including Android's local hotspot AP interface {@code ap0}/{@code wlan1}/{@code swlan0}/{@code rndis0},
 * which {@code ConnectivityManager} excludes from the default cellular internet route), and also
 * unicast-probes any RFC 1918 {@code underlayLanIpv4} observed on active EasyTier direct UDP peers
 * so hotspots with L2 broadcast/multicast client isolation still discover native LAN routes.</p>
 */
final class LanBeaconScanner {
    interface PacketConsumer {
        void onResponse(@NonNull String sourceHost, @NonNull byte[] payload, int length);
    }

    private LanBeaconScanner() {
    }

    static void scan(
            @NonNull Context context,
            @Nullable Network network,
            @NonNull byte[] discoverMagic,
            int beaconPort,
            @NonNull String multicastIpv4,
            int timeoutMs,
            @NonNull PacketConsumer consumer
    ) {
        List<DatagramSocket> sockets = new ArrayList<>();
        try {
            int sliceMs = Math.max(20, Math.min(50, timeoutMs / 3));
            Set<InetAddress> globalTargets = new LinkedHashSet<>();
            InetAddress mcast = InetAddress.getByName(multicastIpv4);
            globalTargets.add(mcast);
            globalTargets.add(InetAddress.getByName("255.255.255.255"));

            Set<InetAddress> unicastLanPeers = collectEasyTierUnderlayLanPeers(context);
            globalTargets.addAll(unicastLanPeers);

            DatagramSocket fallback = new DatagramSocket();
            if (network != null) {
                try {
                    network.bindSocket(fallback);
                } catch (Exception ignored) {
                }
            }
            fallback.setBroadcast(true);
            fallback.setSoTimeout(sliceMs);
            sockets.add(fallback);

            Enumeration<NetworkInterface> ifaces = NetworkInterface.getNetworkInterfaces();
            if (ifaces != null) {
                for (NetworkInterface nif : Collections.list(ifaces)) {
                    if (!nif.isUp() || nif.isLoopback() || nif.isVirtual()
                            || VibeNetworkPolicy.isTunnelOrVpnInterfaceName(nif.getName())) {
                        continue;
                    }
                    for (InterfaceAddress link : nif.getInterfaceAddresses()) {
                        InetAddress addr = link.getAddress();
                        if (!(addr instanceof Inet4Address)) continue;
                        String hostAddr = addr.getHostAddress();
                        if (TextUtils.isEmpty(hostAddr) || !VibeHostDiscoveryBridge.isStrictPhysicalLanHost(hostAddr)) {
                            continue;
                        }
                        InetAddress bcast = link.getBroadcast();
                        if (bcast instanceof Inet4Address) {
                            globalTargets.add(bcast);
                        }
                        try {
                            DatagramSocket ifSock = new DatagramSocket(new InetSocketAddress(addr, 0));
                            ifSock.setBroadcast(true);
                            ifSock.setSoTimeout(15);
                            sockets.add(ifSock);
                            if (bcast instanceof Inet4Address) {
                                sendQuietly(ifSock, discoverMagic, bcast, beaconPort);
                            }
                            sendQuietly(ifSock, discoverMagic, mcast, beaconPort);
                            for (InetAddress uni : unicastLanPeers) {
                                sendQuietly(ifSock, discoverMagic, uni, beaconPort);
                            }
                        } catch (Exception ignored) {
                        }
                    }
                }
            }

            for (InetAddress target : globalTargets) {
                sendQuietly(fallback, discoverMagic, target, beaconPort);
            }

            long deadline = System.nanoTime() + Math.max(60, timeoutMs) * 1_000_000L;
            byte[] buf = new byte[2048];
            while (System.nanoTime() < deadline && !Thread.currentThread().isInterrupted()) {
                for (DatagramSocket s : sockets) {
                    if (System.nanoTime() >= deadline) break;
                    DatagramPacket resp = new DatagramPacket(buf, buf.length);
                    try {
                        s.receive(resp);
                    } catch (java.net.SocketTimeoutException timeout) {
                        continue;
                    } catch (Exception ignored) {
                        continue;
                    }
                    String srcHost = resp.getAddress() != null ? resp.getAddress().getHostAddress() : null;
                    if (TextUtils.isEmpty(srcHost) || NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(srcHost)) {
                        continue;
                    }
                    consumer.onResponse(srcHost, buf, resp.getLength());
                }
            }
        } catch (Exception ignored) {
        } finally {
            for (DatagramSocket s : sockets) {
                try {
                    s.close();
                } catch (Exception ignored) {
                }
            }
        }
    }

    private static void sendQuietly(DatagramSocket sock, byte[] payload, InetAddress target, int port) {
        try {
            sock.send(new DatagramPacket(payload, payload.length, target, port));
        } catch (Exception ignored) {
        }
    }

    @NonNull
    private static Set<InetAddress> collectEasyTierUnderlayLanPeers(@NonNull Context context) {
        Set<InetAddress> out = new LinkedHashSet<>();
        try {
            EasyTierPeerInspector.NetworkSnapshot routes = EasyTierController.getInstance(context).currentRoutes();
            if (routes == null) return out;
            for (EasyTierPeerInspector.PeerSnapshot p : routes.peers) {
                if (!TextUtils.isEmpty(p.underlayLanIpv4)
                        && VibeHostDiscoveryBridge.isStrictPhysicalLanHost(p.underlayLanIpv4)) {
                    out.add(InetAddress.getByName(p.underlayLanIpv4));
                }
            }
        } catch (Exception ignored) {
        }
        return out;
    }
}
