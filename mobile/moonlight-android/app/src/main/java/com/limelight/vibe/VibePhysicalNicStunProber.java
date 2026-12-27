package com.limelight.vibe;

import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.utils.NetHelper;

import java.io.IOException;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.NetworkInterface;
import java.nio.ByteBuffer;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.List;
import java.util.zip.CRC32;

/**
 * Physical non-VPN {@link Network} ({@code NET_CAPABILITY_NOT_VPN}) discovery, Android {@code netd}
 * {@code fwmark} socket-binding bypass, non-VPN DNS resolution, and RFC 5389 STUN single-port
 * ({@code 47999}) UDP prober supporting {@link VibeDirectRaceCoordinator}.
 *
 * <h3>Non-VPN Native Delegation vs. Active-VPN {@code netd} {@code fwmark} Bypass</h3>
 * <ul>
 *     <li><b>Non-VPN Fast-Path Delegation to Rust {@code stun_mux.rs}</b>:
 *         Whenever no system {@code TRANSPORT_VPN} is active ({@code nic == null || !nic.vpnActiveOnSystem}),
 *         {@link #probeViaNativeOrPhysicalStunUdp} delegates directly to
 *         {@link VibeQuicNativeBridge#probeDirectStunEndpoint(String, int, int)}
 *         ({@code vibe_probe_direct_stun_endpoint} &rarr; {@code stun_mux::probe_stun_binding_sync}
 *         with {@code IP_UNICAST_IF / IPV6_UNICAST_IF} {@code physicalIfIndex}), falling back to the
 *         Java socket prober only when {@code libeasytier_android_jni.so} is absent in isolated JVM tests.</li>
 *     <li><b>Active-VPN Unrooted Android {@code netd} {@code fwmark} Priority</b>:
 *         When {@code nic.vpnActiveOnSystem == true}, native {@code IP_UNICAST_IF} alone cannot set
 *         Android {@code netd}'s {@code explicitlySelected} socket {@code fwmark} without {@code CAP_NET_RAW},
 *         causing VPN UID routing rules ({@code tun0}) to hijack un-fwmarked native sockets. In that mode,
 *         this prober binds via {@link Network#bindSocket(DatagramSocket)} + {@link Network#getByName(String)}
 *         (failing closed to {@code -1L} if no physical non-VPN {@link Network} exists) and rejects any
 *         pre- or post-DNS {@code 198.18.0.0/15} Fake-IP, synthetic ULA, unspecified, or {@code :0} target.</li>
 *     <li><b>Byte-Exact {@code stun_mux.rs} Validation</b>: Enforces {@code (pkt[0] & 0xC0) == 0},
 *         4-byte-aligned {@code msg_len}, {@code 20 + msg_len <= len}, optional IEEE 802.3 CRC-32
 *         {@code FINGERPRINT (0x8028 ^ 0x5354554E)}, and {@code XOR-MAPPED-ADDRESS (0x0020)} /
 *         {@code MAPPED-ADDRESS (0x0001)} IPv4 &amp; IPv6 decoding using {@link VibeProtocolConstants}.</li>
 * </ul>
 */
final class VibePhysicalNicStunProber {

    private static final SecureRandom CSPRNG = new SecureRandom();
    private static final java.util.concurrent.ConcurrentHashMap<String, byte[]> PAIRED_PUNCH_SECRETS =
            new java.util.concurrent.ConcurrentHashMap<>();

    static final VibeDirectRaceCoordinator.DirectCandidateProber DEFAULT_PROBER =
            new VibeDirectRaceCoordinator.DirectCandidateProber() {
                @Override
                public long probeRttUs(
                        @NonNull String endpoint,
                        @Nullable VibeDirectRaceCoordinator.PhysicalNicSnapshot nic,
                        int timeoutMs
                ) {
                    return probeViaNativeOrPhysicalStunUdp(endpoint, nic, timeoutMs, null);
                }

                @Override
                public long probeRttUs(
                        @NonNull String endpoint,
                        @Nullable VibeDirectRaceCoordinator.PhysicalNicSnapshot nic,
                        int timeoutMs,
                        @Nullable String serverEd25519Hex
                ) {
                    return probeViaNativeOrPhysicalStunUdp(endpoint, nic, timeoutMs, serverEd25519Hex);
                }
            };

    private VibePhysicalNicStunProber() {
    }

    static void registerPairedPunchSecret(@NonNull String serverEd25519Hex, @NonNull byte[] pairPunchSecret32) {
        if (pairPunchSecret32.length != 32) {
            throw new IllegalArgumentException("pairPunchSecret32 must be 32 bytes");
        }
        String norm = serverEd25519Hex.trim().toLowerCase(java.util.Locale.ROOT);
        if (VibeEd25519IdentityManager.isValidHex64(norm)) {
            PAIRED_PUNCH_SECRETS.put(norm, pairPunchSecret32.clone());
        }
    }

    @Nullable
    @SuppressWarnings("deprecation")
    static VibeDirectRaceCoordinator.PhysicalNicSnapshot discoverActivePhysicalNonVpnNetwork(
            @NonNull ConnectivityManager cm
    ) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            return null;
        }
        List<Network> ordered = new ArrayList<>(4);
        boolean vpnActive = false;
        try {
            Network active = cm.getActiveNetwork();
            if (active != null) {
                ordered.add(active);
                if (isVpnTransportNetwork(cm, active)) {
                    vpnActive = true;
                }
            }
            for (Network n : cm.getAllNetworks()) {
                if (n != null) {
                    if (!ordered.contains(n)) {
                        ordered.add(n);
                    }
                    if (!vpnActive && isVpnTransportNetwork(cm, n)) {
                        vpnActive = true;
                    }
                }
            }
        } catch (Throwable ignored) {
            return null;
        }
        VibeDirectRaceCoordinator.PhysicalNicSnapshot cellularFallback = null;
        for (Network net : ordered) {
            VibeDirectRaceCoordinator.PhysicalNicSnapshot snap =
                    inspectPhysicalCandidate(cm, net, vpnActive);
            if (snap == null) {
                continue;
            }
            if (!snap.cellularOrMetered) {
                return snap;
            }
            if (cellularFallback == null) {
                cellularFallback = snap;
            }
        }
        return cellularFallback;
    }

    private static boolean isVpnTransportNetwork(@NonNull ConnectivityManager cm, @NonNull Network net) {
        try {
            NetworkCapabilities caps = cm.getNetworkCapabilities(net);
            if (caps != null && (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                    || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN))) {
                return true;
            }
            LinkProperties lp = cm.getLinkProperties(net);
            return lp != null && VibeNetworkPolicy.isTunnelOrVpnInterfaceName(lp.getInterfaceName());
        } catch (Throwable ignored) {
            return false;
        }
    }

    @Nullable
    private static VibeDirectRaceCoordinator.PhysicalNicSnapshot inspectPhysicalCandidate(
            @NonNull ConnectivityManager cm,
            @NonNull Network net,
            boolean vpnActiveOnSystem
    ) {
        try {
            NetworkCapabilities caps = cm.getNetworkCapabilities(net);
            if (caps == null
                    || caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                    || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                    || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) {
                return null;
            }
            LinkProperties lp = cm.getLinkProperties(net);
            String ifName = lp != null ? lp.getInterfaceName() : null;
            if (VibeNetworkPolicy.isTunnelOrVpnInterfaceName(ifName)) {
                return null;
            }
            String subnetTag = ifName != null ? ifName : "nic";
            if (lp != null) {
                for (LinkAddress la : lp.getLinkAddresses()) {
                    InetAddress addr = la != null ? la.getAddress() : null;
                    String hostAddr = addr != null ? addr.getHostAddress() : null;
                    if (VibeNetworkPolicy.isClashFakeIpTunCompatIpv4(hostAddr)
                            || VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint(hostAddr)) {
                        return null;
                    }
                    if (hostAddr != null && hostAddr.indexOf('.') > 0) {
                        subnetTag = hostAddr.substring(0, hostAddr.lastIndexOf('.'));
                    }
                }
            }
            int ifIdx = 0;
            if (ifName != null && !ifName.isEmpty()) {
                try {
                    NetworkInterface nif = NetworkInterface.getByName(ifName);
                    if (nif != null) {
                        ifIdx = Math.max(0, nif.getIndex());
                    }
                } catch (Throwable ignored) {
                }
            }
            boolean cellular = VibeNetworkPolicy.isCellularOrMeteredCapabilities(caps);
            long rawHandle = Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                    ? net.getNetworkHandle() : (net.hashCode() & 0xFFFF_FFFFL);
            long hinted = VibeNetworkPolicy.encodeHintedNetworkHandle(rawHandle, cellular);
            return new VibeDirectRaceCoordinator.PhysicalNicSnapshot(
                    net, hinted, ifIdx, cellular, vpnActiveOnSystem,
                    (cellular ? "cell:" : "lan:") + subnetTag);
        } catch (Throwable ignored) {
            return null;
        }
    }

    static boolean bindPhysicalNonVpnSocket(
            @Nullable Network notVpnNetwork,
            @NonNull DatagramSocket socket
    ) {
        if (notVpnNetwork == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.LOLLIPOP_MR1) {
            return false;
        }
        try {
            notVpnNetwork.bindSocket(socket);
            return true;
        } catch (IOException ignored) {
            return false;
        }
    }

    private static final byte[] VP01_KDF_DOMAIN_UTF8 =
            "VSP1-VP01-PRFLX-TOKEN-v1".getBytes(java.nio.charset.StandardCharsets.US_ASCII);
    private static final byte[] ZERO_AMP_SOFTWARE_PAD_24B =
            "VSP/1.2-ZEROAMP-PRFLX-V1".getBytes(java.nio.charset.StandardCharsets.US_ASCII);

    /**
     * Derives the rolling 300-second non-zero 64-bit {@code VP01} {@code punch_token} using
     * {@code secretKey32} (steady-state non-public {@code pair_punch_secret}, or {@code PK_host}
     * strictly during an open user-armed pairing window).
     */
    static long deriveVp01PunchToken(@NonNull byte[] secretKey32, long unixSlot300s) {
        if (secretKey32.length != 32) {
            throw new IllegalArgumentException("secretKey32 must be 32 bytes");
        }
        try {
            javax.crypto.Mac mac = javax.crypto.Mac.getInstance("HmacSHA256");
            mac.init(new javax.crypto.spec.SecretKeySpec(secretKey32, "HmacSHA256"));
            mac.update(VP01_KDF_DOMAIN_UTF8);
            byte[] slotBe = new byte[8];
            ByteBuffer.wrap(slotBe).putLong(unixSlot300s);
            byte[] tag = mac.doFinal(slotBe);
            long raw = ByteBuffer.wrap(tag, 0, 8).getLong();
            return raw == 0L ? 1L : raw;
        } catch (Exception e) {
            throw new IllegalStateException("HmacSHA256 unavailable", e);
        }
    }

    @NonNull
    static byte[] buildStunBindingRequest20B(@NonNull byte[] txId12) {
        if (txId12.length != VibeProtocolConstants.STUN_TRANSACTION_ID_BYTES) {
            throw new IllegalArgumentException("STUN transaction_id must be 12 bytes");
        }
        byte[] pkt = new byte[VibeProtocolConstants.STUN_HEADER_BYTES];
        ByteBuffer buf = ByteBuffer.wrap(pkt);
        buf.putShort((short) VibeProtocolConstants.STUN_BINDING_REQUEST);
        buf.putShort((short) 0);
        buf.putInt(VibeProtocolConstants.STUN_MAGIC_COOKIE);
        buf.put(txId12);
        return pkt;
    }

    /**
     * Builds a 76-byte strict zero-amplification ({@code resp_len <= req_len} across IPv4 &amp; IPv6)
     * RFC 5389 STUN Binding Request carrying comprehension-optional {@code 0x8056 ("VP01")} +
     * {@code 0x8022} pad + IEEE CRC-32 {@code 0x8028 FINGERPRINT} in 1:1 byte parity with Rust
     * {@code stun_mux::encode_vsp_zero_amp_stun_request_stack}.
     */
    @NonNull
    static byte[] buildVspZeroAmpStunRequest76B(@NonNull byte[] txId12, long punchToken) {
        if (txId12.length != VibeProtocolConstants.STUN_TRANSACTION_ID_BYTES) {
            throw new IllegalArgumentException("STUN transaction_id must be 12 bytes");
        }
        byte[] pkt = new byte[VibeProtocolConstants.STUN_VSP_ZERO_AMP_REQUEST_BYTES];
        ByteBuffer buf = ByteBuffer.wrap(pkt);
        buf.putShort((short) VibeProtocolConstants.STUN_BINDING_REQUEST);
        buf.putShort((short) 56);
        buf.putInt(VibeProtocolConstants.STUN_MAGIC_COOKIE);
        buf.put(txId12);
        // 1. 0x8056 VP01 (20B total: 4B attr hdr + 16B payload)
        buf.putShort((short) VibeProtocolConstants.STUN_ATTR_VSP_PRFLX);
        buf.putShort((short) 16);
        buf.put((byte) 'V').put((byte) 'P').put((byte) '0').put((byte) '1');
        buf.putLong(punchToken);
        buf.put((byte) 0).put((byte) 1).putShort((short) 0);
        // 2. 0x8022 SOFTWARE anti-amplification pad (28B total: 4B attr hdr + 24B ASCII)
        buf.putShort((short) VibeProtocolConstants.STUN_ATTR_SOFTWARE);
        buf.putShort((short) 24);
        buf.put(ZERO_AMP_SOFTWARE_PAD_24B);
        // 3. 0x8028 IEEE CRC-32 FINGERPRINT (8B total)
        CRC32 crc = new CRC32();
        crc.update(pkt, 0, 68);
        int fp = ((int) crc.getValue()) ^ VibeProtocolConstants.STUN_FINGERPRINT_XOR;
        buf.putShort((short) VibeProtocolConstants.STUN_ATTR_FINGERPRINT);
        buf.putShort((short) 4);
        buf.putInt(fp);
        return pkt;
    }

    static boolean isValidStunBindingSuccessResponse(
            @NonNull byte[] pkt,
            int len,
            @NonNull byte[] expectedTxId12
    ) {
        return parseStunResponseInternal(pkt, len, expectedTxId12, false) != INVALID_STUN_SENTINEL;
    }

    @Nullable
    static InetSocketAddress decodeStunMappedEndpoint(
            @NonNull byte[] pkt,
            int len,
            @NonNull byte[] expectedTxId12
    ) {
        Object parsed = parseStunResponseInternal(pkt, len, expectedTxId12, true);
        return (parsed instanceof InetSocketAddress) ? (InetSocketAddress) parsed : null;
    }

    private static final Object INVALID_STUN_SENTINEL = new Object();
    private static final Object VALID_HEADER_NO_ADDR_SENTINEL = new Object();

    @NonNull
    private static Object parseStunResponseInternal(
            @NonNull byte[] pkt,
            int len,
            @NonNull byte[] expectedTxId12,
            boolean decodeAddress
    ) {
        int effectiveLen = Math.min(len, pkt.length);
        if (effectiveLen < VibeProtocolConstants.STUN_HEADER_BYTES
                || (pkt[0] & 0xC0) != 0
                || expectedTxId12.length != VibeProtocolConstants.STUN_TRANSACTION_ID_BYTES) {
            return INVALID_STUN_SENTINEL;
        }
        ByteBuffer hdr = ByteBuffer.wrap(pkt, 0, VibeProtocolConstants.STUN_HEADER_BYTES);
        int msgType = hdr.getShort() & 0xFFFF;
        int msgLen = hdr.getShort() & 0xFFFF;
        int magic = hdr.getInt();
        if (msgType != VibeProtocolConstants.STUN_BINDING_SUCCESS_RESPONSE
                || (msgLen & 3) != 0
                || VibeProtocolConstants.STUN_HEADER_BYTES + msgLen > effectiveLen
                || magic != VibeProtocolConstants.STUN_MAGIC_COOKIE) {
            return INVALID_STUN_SENTINEL;
        }
        int diff = 0;
        for (int i = 0; i < VibeProtocolConstants.STUN_TRANSACTION_ID_BYTES; i++) {
            diff |= (pkt[8 + i] ^ expectedTxId12[i]);
        }
        if (diff != 0) {
            return INVALID_STUN_SENTINEL;
        }

        final int end = VibeProtocolConstants.STUN_HEADER_BYTES + msgLen;
        int pos = VibeProtocolConstants.STUN_HEADER_BYTES;
        InetSocketAddress xorMapped = null;
        InetSocketAddress plainMapped = null;

        while (pos + 4 <= end) {
            int attrStart = pos;
            int atype = ((pkt[pos] & 0xFF) << 8) | (pkt[pos + 1] & 0xFF);
            int alen = ((pkt[pos + 2] & 0xFF) << 8) | (pkt[pos + 3] & 0xFF);
            pos += 4;
            if (pos + alen > end) {
                return INVALID_STUN_SENTINEL;
            }
            if (atype == VibeProtocolConstants.STUN_ATTR_FINGERPRINT) {
                if (alen != 4) {
                    return INVALID_STUN_SENTINEL;
                }
                CRC32 crc = new CRC32();
                crc.update(pkt, 0, attrStart);
                int expectedFp = ((int) crc.getValue()) ^ VibeProtocolConstants.STUN_FINGERPRINT_XOR;
                int wireFp = ByteBuffer.wrap(pkt, pos, 4).getInt();
                if (wireFp != expectedFp) {
                    return INVALID_STUN_SENTINEL;
                }
            } else if (decodeAddress && atype == VibeProtocolConstants.STUN_ATTR_XOR_MAPPED_ADDRESS && alen >= 8) {
                InetSocketAddress decoded = decodeMappedAttr(pkt, pos, alen, expectedTxId12, true);
                if (decoded != null) {
                    xorMapped = decoded;
                }
            } else if (decodeAddress && atype == VibeProtocolConstants.STUN_ATTR_MAPPED_ADDRESS && alen >= 8) {
                InetSocketAddress decoded = decodeMappedAttr(pkt, pos, alen, expectedTxId12, false);
                if (decoded != null) {
                    plainMapped = decoded;
                }
            }
            pos += (alen + 3) & ~3;
        }
        if (pos != end) {
            return INVALID_STUN_SENTINEL;
        }
        InetSocketAddress chosen = xorMapped != null ? xorMapped : plainMapped;
        return chosen != null ? chosen : VALID_HEADER_NO_ADDR_SENTINEL;
    }

    @Nullable
    private static InetSocketAddress decodeMappedAttr(
            @NonNull byte[] pkt, int valOffset, int alen, @NonNull byte[] txId12, boolean xor
    ) {
        try {
            int fam = pkt[valOffset + 1] & 0xFF;
            int rawPort = ((pkt[valOffset + 2] & 0xFF) << 8) | (pkt[valOffset + 3] & 0xFF);
            int port = xor ? (rawPort ^ VibeProtocolConstants.STUN_MAGIC_COOKIE_HI16) : rawPort;
            if (port <= 0 || port > 65535) {
                return null;
            }
            if (fam == VibeProtocolConstants.STUN_FAMILY_IPV4 && alen >= 8) {
                byte[] v4 = new byte[4];
                int cookie = xor ? VibeProtocolConstants.STUN_MAGIC_COOKIE : 0;
                v4[0] = (byte) (pkt[valOffset + 4] ^ ((cookie >>> 24) & 0xFF));
                v4[1] = (byte) (pkt[valOffset + 5] ^ ((cookie >>> 16) & 0xFF));
                v4[2] = (byte) (pkt[valOffset + 6] ^ ((cookie >>> 8) & 0xFF));
                v4[3] = (byte) (pkt[valOffset + 7] ^ (cookie & 0xFF));
                return new InetSocketAddress(InetAddress.getByAddress(v4), port);
            }
            if (fam == VibeProtocolConstants.STUN_FAMILY_IPV6 && alen >= 20) {
                byte[] v6 = new byte[16];
                if (xor) {
                    int c = VibeProtocolConstants.STUN_MAGIC_COOKIE;
                    v6[0] = (byte) (pkt[valOffset + 4] ^ ((c >>> 24) & 0xFF));
                    v6[1] = (byte) (pkt[valOffset + 5] ^ ((c >>> 16) & 0xFF));
                    v6[2] = (byte) (pkt[valOffset + 6] ^ ((c >>> 8) & 0xFF));
                    v6[3] = (byte) (pkt[valOffset + 7] ^ (c & 0xFF));
                    for (int i = 0; i < 12; i++) {
                        v6[4 + i] = (byte) (pkt[valOffset + 8 + i] ^ txId12[i]);
                    }
                } else {
                    System.arraycopy(pkt, valOffset + 4, v6, 0, 16);
                }
                return new InetSocketAddress(InetAddress.getByAddress(v6), port);
            }
        } catch (Throwable ignored) {
        }
        return null;
    }

    static long probeViaNativeOrPhysicalStunUdp(
            @NonNull String endpoint,
            @Nullable VibeDirectRaceCoordinator.PhysicalNicSnapshot nic,
            int timeoutMs
    ) {
        return probeViaNativeOrPhysicalStunUdp(endpoint, nic, timeoutMs, null);
    }

    @Nullable
    static Inet4Address findOnLinkLocalIpv4(@Nullable String endpointOrHost) {
        if (endpointOrHost == null) return null;
        String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(endpointOrHost);
        String ipv4 = NetHelper.extractCanonicalIpv4FromHost(bare);
        if (ipv4 == null || !VibeHostDiscoveryBridge.isStrictPhysicalLanHost(ipv4)) return null;
        long parsed = NetHelper.parseIpv4ToLong(ipv4);
        if (!NetHelper.isUnicastIpv4Long(parsed)) return null;
        int targetInt = (int) parsed;
        try {
            java.util.Enumeration<NetworkInterface> ifaces = NetworkInterface.getNetworkInterfaces();
            while (ifaces != null && ifaces.hasMoreElements()) {
                NetworkInterface iface = ifaces.nextElement();
                if (!iface.isUp() || iface.isLoopback() || iface.isPointToPoint()
                        || VibeNetworkPolicy.isTunnelOrVpnInterfaceName(iface.getName())) continue;
                for (java.net.InterfaceAddress ifAddr : iface.getInterfaceAddresses()) {
                    InetAddress addr = ifAddr.getAddress();
                    if (!(addr instanceof Inet4Address)) continue;
                    short pfx = ifAddr.getNetworkPrefixLength();
                    if (pfx <= 0 || pfx > 30) continue;
                    int mask = NetHelper.ipv4PrefixMask(pfx);
                    if ((targetInt & mask) == (NetHelper.ipv4BytesToInt(addr.getAddress()) & mask)) {
                        return (Inet4Address) addr;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return null;
    }

    static long probeViaNativeOrPhysicalStunUdp(
            @NonNull String endpoint,
            @Nullable VibeDirectRaceCoordinator.PhysicalNicSnapshot nic,
            int timeoutMs,
            @Nullable String serverEd25519Hex
    ) {
        if (Thread.currentThread().isInterrupted()
                || VibeNetworkPolicy.isForbiddenPhysicalStunTarget(endpoint)) {
            return -1L;
        }
        String canonicalEndpoint = VibeNetworkPolicy.normalizeSocketEndpoint(
                endpoint, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        if (canonicalEndpoint.isEmpty()) {
            return -1L;
        }
        String normHex = serverEd25519Hex != null
                ? serverEd25519Hex.trim().toLowerCase(java.util.Locale.ROOT) : "";
        boolean hasValidHex = VibeEd25519IdentityManager.isValidHex64(normHex);
        int clampedTimeoutMs = clampProbeTimeoutMs(timeoutMs);
        int ifIdx = nic != null ? nic.physicalIfIndex : 0;
        boolean hasTestInterceptor = VibeQuicNativeBridge.hasDirectStunProbeInterceptorForTest();
        Inet4Address onLinkLocal = !hasTestInterceptor ? findOnLinkLocalIpv4(canonicalEndpoint) : null;
        // On a tethering device the default NIC is often cellular or VPN. Bind or
        // route on-link private destinations directly over the local LAN/hotspot subnet.
        if (onLinkLocal != null && (nic == null || !nic.vpnActiveOnSystem)) {
            ifIdx = 0;
            nic = null;
        }
        boolean requireAndroidFwmarkVpnBypass = !hasTestInterceptor
                && nic != null
                && nic.vpnActiveOnSystem;

        if (!requireAndroidFwmarkVpnBypass) {
            int nativeRttUs = VibeQuicNativeBridge.probeDirectStunEndpoint(
                    canonicalEndpoint, ifIdx, clampedTimeoutMs, hasValidHex ? normHex : null);
            if (nativeRttUs >= 0) {
                return nativeRttUs;
            }
            if (nativeRttUs != VibeProtocolConstants.ERR_SYMBOL_UNAVAILABLE) {
                return -1L;
            }
        }
        return probeViaAndroidPhysicalSocket(
                canonicalEndpoint, nic, clampedTimeoutMs, hasValidHex ? normHex : null, onLinkLocal);
    }

    static long probeViaAndroidPhysicalSocket(
            @NonNull String endpoint,
            @Nullable VibeDirectRaceCoordinator.PhysicalNicSnapshot nic,
            int timeoutMs
    ) {
        return probeViaAndroidPhysicalSocket(endpoint, nic, timeoutMs, null, null);
    }

    static long probeViaAndroidPhysicalSocket(
            @NonNull String endpoint,
            @Nullable VibeDirectRaceCoordinator.PhysicalNicSnapshot nic,
            int timeoutMs,
            @Nullable String normServerEd25519Hex
    ) {
        return probeViaAndroidPhysicalSocket(
                endpoint, nic, timeoutMs, normServerEd25519Hex, findOnLinkLocalIpv4(endpoint));
    }

    private static long probeViaAndroidPhysicalSocket(
            @NonNull String endpoint,
            @Nullable VibeDirectRaceCoordinator.PhysicalNicSnapshot nic,
            int timeoutMs,
            @Nullable String normServerEd25519Hex,
            @Nullable Inet4Address onLinkLocal
    ) {
        if (VibeNetworkPolicy.isForbiddenPhysicalStunTarget(endpoint)) {
            return -1L;
        }
        String host = VibeNetworkPolicy.extractBareHostPreservingCase(endpoint);
        if (host.isEmpty() || (onLinkLocal == null && nic != null && nic.vpnActiveOnSystem && nic.network == null)) {
            return -1L;
        }
        int port = parseExplicitPortOrDefault(endpoint, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        byte[] txId = new byte[VibeProtocolConstants.STUN_TRANSACTION_ID_BYTES];
        CSPRNG.nextBytes(txId);
        long punchToken = resolveJavaFallbackVp01Token(normServerEd25519Hex);
        byte[] req = buildVspZeroAmpStunRequest76B(txId, punchToken);
        byte[] rx = new byte[VibeProtocolConstants.STUN_MAX_RESPONSE_BYTES];

        try (DatagramSocket sock = new DatagramSocket((java.net.SocketAddress) null)) {
            sock.setReuseAddress(true);
            if (onLinkLocal != null) {
                sock.bind(new InetSocketAddress(onLinkLocal, 0));
            } else {
                sock.bind(new InetSocketAddress(0));
                if (nic != null && nic.network != null) {
                    boolean bound = bindPhysicalNonVpnSocket(nic.network, sock);
                    if (!bound && nic.vpnActiveOnSystem) {
                        return -1L;
                    }
                }
            }
            InetAddress targetAddr = resolvePhysicalTargetAddress(host, nic);
            if (targetAddr == null) {
                return -1L;
            }
            int boundedTimeoutMs = clampProbeTimeoutMs(timeoutMs);
            InetSocketAddress dst = new InetSocketAddress(targetAddr, port);
            String expectedIp = canonicalPeerIpKey(targetAddr);
            long t0 = System.nanoTime();
            long deadlineNs = t0 + (boundedTimeoutMs * 1_000_000L);
            sock.send(new DatagramPacket(req, req.length, dst));
            DatagramPacket resp = new DatagramPacket(rx, rx.length);
            while (!Thread.currentThread().isInterrupted()) {
                long remNs = deadlineNs - System.nanoTime();
                if (remNs <= 0L) {
                    return -1L;
                }
                sock.setSoTimeout((int) Math.max(1L, (remNs + 999_999L) / 1_000_000L));
                resp.setLength(rx.length);
                sock.receive(resp);
                InetAddress senderAddr = resp.getAddress();
                if (resp.getPort() != port
                        || senderAddr == null
                        || !expectedIp.equals(canonicalPeerIpKey(senderAddr))) {
                    continue;
                }
                if (isValidStunBindingSuccessResponse(rx, resp.getLength(), txId)) {
                    return Math.max(1L, (System.nanoTime() - t0) / 1_000L);
                }
            }
            return -1L;
        } catch (Throwable ignored) {
            return -1L;
        }
    }

    @Nullable
    static InetAddress resolvePhysicalTargetAddress(
            @NonNull String bareHost,
            @Nullable VibeDirectRaceCoordinator.PhysicalNicSnapshot nic
    ) throws IOException {
        String cleanHost = NetHelper.stripBracketsAndZone(bareHost);
        if (cleanHost == null
                || VibeNetworkPolicy.isForbiddenPhysicalStunTarget(cleanHost)) {
            return null;
        }
        if (cleanHost.indexOf(':') < 0 && cleanHost.endsWith(".")) {
            String singleDotStripped = cleanHost.substring(0, cleanHost.length() - 1);
            if (NetHelper.parseIpv4ToLong(singleDotStripped) >= 0L) {
                cleanHost = singleDotStripped;
            }
        }
        InetAddress resolved;
        if (nic != null && nic.network != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            resolved = nic.network.getByName(cleanHost);
        } else {
            if (nic != null && nic.vpnActiveOnSystem
                    && NetHelper.extractCanonicalIpv4FromHost(cleanHost) == null
                    && NetHelper.parseIpv6To16Bytes(cleanHost) == null) {
                return null;
            }
            resolved = InetAddress.getByName(cleanHost);
        }
        if (resolved == null || resolved.isAnyLocalAddress() || resolved.isMulticastAddress()) {
            return null;
        }
        String resolvedIp = resolved.getHostAddress();
        if (VibeNetworkPolicy.isForbiddenPhysicalStunTarget(resolvedIp)) {
            return null;
        }
        return resolved;
    }

    static int clampProbeTimeoutMs(int timeoutMs) {
        return VibeProtocolConstants.clampStunProbeTimeoutMs(timeoutMs);
    }

    @NonNull
    static String canonicalPeerIpKey(@NonNull InetAddress addr) {
        String hostAddr = addr.getHostAddress();
        String key = NetHelper.canonicalizeIpLiteralKey(hostAddr);
        return key != null ? key : (hostAddr != null ? hostAddr : "");
    }


    private static long resolveJavaFallbackVp01Token(@Nullable String normServerEd25519Hex) {
        if (normServerEd25519Hex == null || normServerEd25519Hex.length() != 64) {
            return 0L;
        }
        long slot = (System.currentTimeMillis() / 1000L) / 300L;
        byte[] pairedSecret = PAIRED_PUNCH_SECRETS.get(normServerEd25519Hex);
        if (pairedSecret != null && pairedSecret.length == 32) {
            return deriveVp01PunchToken(pairedSecret, slot);
        }
        byte[] pk = new byte[32];
        for (int i = 0; i < 32; i++) {
            int hi = Character.digit(normServerEd25519Hex.charAt(i * 2), 16);
            int lo = Character.digit(normServerEd25519Hex.charAt(i * 2 + 1), 16);
            if (hi < 0 || lo < 0) {
                return 0L;
            }
            pk[i] = (byte) ((hi << 4) | lo);
        }
        return deriveVp01PunchToken(pk, slot);
    }

    static int parseExplicitPortOrDefault(@NonNull String endpoint, int fallback) {
        int explicit = VibeNetworkPolicy.parseExplicitPort(endpoint);
        return explicit > 0 ? explicit : fallback;
    }
}
