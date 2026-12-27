package com.limelight.nvstream;

import androidx.annotation.NonNull;

import java.util.LinkedHashSet;
import java.util.Set;

/**
 * Single Source of Truth for Moonlight / Vibepollo (VSP/1 v1.2 single-port QUIC) / EasyTier port
 * families and MTU packet geometry.
 *
 * <ul>
 *     <li><b>VSP/1 Single-Port QUIC ({@value #DEFAULT_VSP_QUIC_UDP_PORT})</b>: Derives UDP port
 *         {@code 47999 + (baseHttpPort - 47989)} via {@link #deriveVspQuicUdpPort(int)}.</li>
 *     <li><b>Overlay Tunnel vs. Direct LAN MTU</b>: Locks VSP/1 inner QUIC {@code max_udp_payload_size}
 *         to {@value #VSP1_TUNNEL_LOCKED_QUIC_MTU} B over EasyTier tunnels (where {@code 1120 B}
 *         Track B stripes produce {@code 1,176 B} max QUIC datagrams, leaving {@code 24 B} ACK
 *         headroom inside {@code 1200 B} and {@code >= 200 B} outer 5G IPv6 / PPPoE encapsulation
 *         headroom) and {@value #VSP1_DIRECT_LAN_MAX_QUIC_MTU} B on direct LAN paths.</li>
 * </ul>
 */
public final class StreamPortProfile {
    public static final int DEFAULT_HTTPS_PORT = 47984;
    public static final int DEFAULT_HTTP_PORT = 47989;
    public static final int DEFAULT_WEB_UI_PORT = 47990;
    public static final int DEFAULT_VIDEO_RTP_PORT = 47998;
    public static final int DEFAULT_CONTROL_PORT = 47999;
    public static final int DEFAULT_VSP_QUIC_UDP_PORT = 47999;
    public static final int DEFAULT_AUDIO_RTP_PORT = 48000;
    public static final int DEFAULT_MIC_PORT = 48002;
    public static final int DEFAULT_RTSP_PORT = 48010;

    public static final int[] WOL_STATIC_PORTS = new int[]{
            9,     // Standard WoL port
            47009  // Moonlight Internet Hosting Tool non-privileged WoL port
    };

    public static final int[] WOL_DYNAMIC_BASE_PORTS = new int[]{
            DEFAULT_VIDEO_RTP_PORT,
            DEFAULT_CONTROL_PORT,
            DEFAULT_AUDIO_RTP_PORT,
            DEFAULT_MIC_PORT,
            DEFAULT_RTSP_PORT
    };

    public static final int LAN_IPV4_MAX_PACKET_SIZE = 1392;
    public static final int WAN_SAFE_PACKET_SIZE = 1024;
    public static final int EASYTIER_DEFAULT_MTU_PLAINTEXT = 1380;
    public static final int EASYTIER_DEFAULT_MTU_ENCRYPTED = 1360;
    public static final int EASYTIER_OVERLAY_HEADER_OVERHEAD = 68;
    public static final int EASYTIER_MIN_STREAM_PACKET_SIZE = 512;
    public static final int VSP1_TUNNEL_LOCKED_QUIC_MTU = 1200;
    public static final int VSP1_DIRECT_LAN_MAX_QUIC_MTU = 1360;

    private StreamPortProfile() {
    }

    public static int normalizeHttpPort(int baseHttpPort) {
        return baseHttpPort > 0 ? baseHttpPort : DEFAULT_HTTP_PORT;
    }

    public static int portDelta(int baseHttpPort) {
        return normalizeHttpPort(baseHttpPort) - DEFAULT_HTTP_PORT;
    }

    public static int clampPort(int port) {
        return (port > 0 && port <= 65535) ? port : 0;
    }

    public static int deriveWebUiPort(int baseHttpPort) {
        return clampPort(DEFAULT_WEB_UI_PORT + portDelta(baseHttpPort));
    }

    public static int deriveRtspPort(int baseHttpPort) {
        return clampPort(DEFAULT_RTSP_PORT + portDelta(baseHttpPort));
    }

    public static int deriveVspQuicUdpPort(int baseHttpPort) {
        return clampPort(DEFAULT_VSP_QUIC_UDP_PORT + portDelta(baseHttpPort));
    }

    /** Convert the actual QUIC port advertised in a beacon or invitation to an AddressTuple base. */
    public static int baseHttpPortForVspQuic(int quicPort) {
        int base = quicPort - DEFAULT_VSP_QUIC_UDP_PORT + DEFAULT_HTTP_PORT;
        if (quicPort > 65535 || quicPort < 1 || base <= 0) {
            throw new IllegalArgumentException("Invalid VSP port");
        }
        return base;
    }

    public static int wolDynamicPort(int dynamicBasePort, int baseHttpPort) {
        return clampPort(dynamicBasePort + portDelta(baseHttpPort));
    }

    @NonNull
    public static Set<Integer> tcpForwardPorts(int baseHttpPort, int explicitHttpsPort) {
        int delta = portDelta(baseHttpPort);
        int defaultHttps = clampPort(DEFAULT_HTTPS_PORT + delta);
        Set<Integer> ports = new LinkedHashSet<>(5);
        if (defaultHttps > 0) {
            ports.add(defaultHttps);
        }
        int customHttps = clampPort(explicitHttpsPort);
        if (customHttps > 0 && customHttps != defaultHttps) {
            ports.add(customHttps);
        }
        addIfValid(ports, DEFAULT_HTTP_PORT + delta);
        addIfValid(ports, DEFAULT_WEB_UI_PORT + delta);
        addIfValid(ports, DEFAULT_RTSP_PORT + delta);
        return ports;
    }

    @NonNull
    public static Set<Integer> udpStreamPorts(int baseHttpPort) {
        int delta = portDelta(baseHttpPort);
        Set<Integer> ports = new LinkedHashSet<>(5);
        addIfValid(ports, DEFAULT_VIDEO_RTP_PORT + delta);
        addIfValid(ports, DEFAULT_VSP_QUIC_UDP_PORT + delta);
        addIfValid(ports, DEFAULT_AUDIO_RTP_PORT + delta);
        addIfValid(ports, DEFAULT_MIC_PORT + delta);
        addIfValid(ports, DEFAULT_RTSP_PORT + delta);
        return ports;
    }

    public static int optimalEasyTierPacketSize(int configuredMtu, int minMtu, boolean disableEncryption) {
        int tunnelMtu = configuredMtu >= minMtu
                ? configuredMtu
                : (disableEncryption ? EASYTIER_DEFAULT_MTU_PLAINTEXT : EASYTIER_DEFAULT_MTU_ENCRYPTED);
        return Math.max(EASYTIER_MIN_STREAM_PACKET_SIZE, ((tunnelMtu - EASYTIER_OVERLAY_HEADER_OVERHEAD) / 16) * 16);
    }

    /**
     * Returns the VSP/1 v1.2 RFC 9000 {@code max_udp_payload_size} ceiling: locked strictly to
     * {@code 1200 B} inside EasyTier capability pipes (leaving {@code >= 200 B} outer 5G IPv6/PPPoE
     * headroom and {@code 24 B} inner ACK headroom above {@code 1,176 B} Track B shard packets)
     * and {@code 1360 B} on direct LAN / IPv6 paths.
     */
    public static int optimalVsp1QuicMtu(boolean overOverlayTunnel) {
        return overOverlayTunnel ? VSP1_TUNNEL_LOCKED_QUIC_MTU : VSP1_DIRECT_LAN_MAX_QUIC_MTU;
    }

    private static void addIfValid(Set<Integer> sink, int port) {
        int clamped = clampPort(port);
        if (clamped > 0) {
            sink.add(clamped);
        }
    }
}
