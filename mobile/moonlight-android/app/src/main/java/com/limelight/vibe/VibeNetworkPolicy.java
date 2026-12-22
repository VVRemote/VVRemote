package com.limelight.vibe;

import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nvstream.StreamPortProfile;
import com.limelight.utils.NetHelper;

import java.util.Locale;

/**
 * Unified network-layer transport, endpoint-resolution, signed-64-bit path-handover handle,
 * self-loopback anti-avalanche guard, Direct-First Happy-Eyeballs candidate classification, and
 * Fake-IP TUN compatibility policy shared across {@code com.limelight.vibe.*} and
 * {@code com.limelight.easytier.*}.
 *
 * <h3>1. Direct-First Zero-Relay Invariant &amp; Physical {@code NET_CAPABILITY_NOT_VPN} Bypass</h3>
 * <p>Media NEVER starts over a relay at {@code t = 0 ms}. {@link VibeDirectRaceCoordinator} binds
 * STUN probe sockets directly to Android's physical {@code NET_CAPABILITY_NOT_VPN} interface
 * (excluding all 15 virtual tunnel/proxy interface families in 1:1 parity with
 * {@code vibe-quic-core/src/phys_net.rs} plus {@code 198.18.0.0/15} Fake-IP link addresses) and
 * races only zero-relay direct candidates (Tier 0 cached direct, Tier 1 LAN IPv4/ULA/mDNS + Public
 * IPv6, Tier 2 globally routable WAN IPv4/FQDN). Relay routes ({@code routeCost >= 2}) remain
 * strictly blocked by {@link #isRelayPathPermitted(boolean, boolean, int)} unless 100% of direct
 * and EasyTier P2P ({@code routeCost == 1}) paths fail AND single-session relay is authorized.</p>
 *
 * <h3>2. {@code 80 ms} Trailing-Edge Path-Handover Sequence ({@code 5G <-> Wi-Fi LAN})</h3>
 * <p>{@link NetworkHandoverCoordinator} coalesces transient interface flaps across an
 * {@value VibeProtocolConstants#DEFAULT_HANDOVER_DEBOUNCE_MS} ms quiet window and executes
 * {@code refreshEasyTierRoutes} &rarr; {@code notifyVspPathHandover} (preserving bit 63
 * {@link VibeProtocolConstants#NETWORK_HINT_CELLULAR_OR_METERED}) &rarr; {@code onHandoverCompleted}.</p>
 */
public final class VibeNetworkPolicy {

    private static final String[] TUNNEL_OR_VPN_IF_PREFIXES = new String[]{
            "tun", "utun", "tap", "ppp", "pptp", "l2tp", "ipsec",
            "wg", "wireguard", "tailscale", "zerotier", "easytier",
            "clash", "mihomo", "meta tunnel", "sing", "vti"
    };

    private VibeNetworkPolicy() {
    }

    /**
     * Multi-layer self-loopback anti-avalanche guard ({@code -409L}): returns {@code true} iff both
     * {@code clientEd25519PubHex} and {@code serverEd25519PubHex} are valid 64-character hex keys
     * representing the exact same local Ed25519 device identity.
     */
    public static boolean isSelfEd25519Loopback(
            @Nullable String clientEd25519PubHex,
            @Nullable String serverEd25519PubHex
    ) {
        if (clientEd25519PubHex == null || serverEd25519PubHex == null) {
            return false;
        }
        String c = clientEd25519PubHex.trim();
        String s = serverEd25519PubHex.trim();
        return VibeEd25519IdentityManager.isValidHex64(c)
                && VibeEd25519IdentityManager.isValidHex64(s)
                && c.equalsIgnoreCase(s);
    }

    /**
     * Strict Zero-Relay-By-Default gate: direct ({@code routeCost <= 0}) and EasyTier P2P
     * ({@code routeCost == 1}) paths are always permitted, whereas any relay route
     * ({@code routeCost >= 2}) is blocked whenever {@code anyDirectOrEasyTierP2pAlive} is true OR
     * {@code singleSessionRelayAuthorized} is false.
     */
    public static boolean isRelayPathPermitted(
            boolean anyDirectOrEasyTierP2pAlive,
            boolean singleSessionRelayAuthorized,
            int routeCost
    ) {
        if (routeCost <= VibeProtocolConstants.ROUTE_COST_EASYTIER_P2P) {
            return true;
        }
        return !anyDirectOrEasyTierP2pAlive && singleSessionRelayAuthorized;
    }

    /**
     * Returns {@code true} when an OS interface name belongs to a virtual VPN/TUN/overlay/proxy
     * adapter in exact 1:1 parity with {@code vibe-quic-core/src/phys_net.rs::is_tunnel_or_vpn_interface_name}.
     */
    public static boolean isTunnelOrVpnInterfaceName(@Nullable String ifName) {
        if (ifName == null) {
            return false;
        }
        int nulIdx = ifName.indexOf('\0');
        String slice = (nulIdx >= 0 ? ifName.substring(0, nulIdx) : ifName).trim().toLowerCase(Locale.ROOT);
        if (slice.isEmpty()) {
            return false;
        }
        for (String prefix : TUNNEL_OR_VPN_IF_PREFIXES) {
            if (slice.startsWith(prefix)) {
                return true;
            }
        }
        return false;
    }

    /**
     * Validates a Tier-2 gateway-mapped WAN IPv4 literal ({@code NAT-PMP / PCP / UPnP}),
     * rejecting RFC 6598 CGNAT ({@code 100.64.0.0/10}), RFC 1918 private ranges, loopback,
     * link-local, {@code 0.0.0.0/8}, IETF/TEST-NET blocks, {@code 198.18.0.0/15} Fake-IP / VSP
     * overlay bus, and multicast/reserved/broadcast ({@code >= 224.0.0.0}).
     */
    public static boolean isGloballyRoutableWanIpv4(@Nullable String rawHost) {
        String v4 = NetHelper.extractCanonicalIpv4FromHost(extractBareHostFromEndpoint(rawHost));
        long ip = NetHelper.parseIpv4ToLong(v4);
        if (ip < 0L) {
            return false;
        }
        if ((ip & 0xFF00_0000L) == 0x0000_0000L) return false; // 0.0.0.0/8
        if ((ip & 0xFF00_0000L) == 0x0A00_0000L) return false; // 10.0.0.0/8 RFC 1918
        if ((ip & 0xFFC0_0000L) == 0x6440_0000L) return false; // 100.64.0.0/10 CGNAT
        if ((ip & 0xFF00_0000L) == 0x7F00_0000L) return false; // 127.0.0.0/8 Loopback
        if ((ip & 0xFFFF_0000L) == 0xA9FE_0000L) return false; // 169.254.0.0/16 Link-local
        if ((ip & 0xFFF0_0000L) == 0xAC10_0000L) return false; // 172.16.0.0/12 RFC 1918
        if ((ip & 0xFFFF_FF00L) == 0xC000_0000L) return false; // 192.0.0.0/24 IETF
        if ((ip & 0xFFFF_FF00L) == 0xC000_0200L) return false; // 192.0.2.0/24 TEST-NET-1
        if ((ip & 0xFFFF_0000L) == 0xC0A8_0000L) return false; // 192.168.0.0/16 RFC 1918
        if ((ip & VibeProtocolConstants.CLASH_FAKE_IP_TUN_IPV4_MASK)
                == VibeProtocolConstants.CLASH_FAKE_IP_TUN_IPV4_PREFIX) return false;
        if ((ip & 0xFFFF_FF00L) == 0xC633_6400L) return false; // 198.51.100.0/24 TEST-NET-2
        if ((ip & 0xFFFF_FF00L) == 0xCB00_7100L) return false; // 203.0.113.0/24 TEST-NET-3
        return (ip & 0xE000_0000L) != 0xE000_0000L;            // 224.0.0.0/3 Multicast + Reserved
    }

    /**
     * Validates a Global Unicast Public IPv6 direct literal ({@code 2000::/3}), excluding
     * {@code 2001:db8::/32} documentation, {@code 2001:0000::/32} Teredo, {@code 64:ff9b::/96},
     * {@code fc00::/7} ULA, {@code fe80::/10} link-local, and {@code ff00::/8}.
     */
    public static boolean isGloballyRoutablePublicIpv6(@Nullable String rawHost) {
        String bare = extractBareHostFromEndpoint(rawHost);
        if (bare.indexOf(':') < 0) {
            return false;
        }
        byte[] v6 = NetHelper.parseIpv6To16Bytes(bare);
        if (v6 == null || (v6[0] & 0xE0) != 0x20) {
            return false;
        }
        int seg0 = ((v6[0] & 0xFF) << 8) | (v6[1] & 0xFF);
        int seg1 = ((v6[2] & 0xFF) << 8) | (v6[3] & 0xFF);
        if (seg0 == 0x2001 && (seg1 == 0x0db8 || seg1 == 0x0000)) {
            return false;
        }
        return !(seg0 == 0x0064 && seg1 == 0xff9b);
    }

    private static boolean isValidRfc1123DnsHostname(@NonNull String bareLower) {
        if (bareLower.isEmpty() || bareLower.length() > 253 || bareLower.indexOf(':') >= 0) {
            return false;
        }
        String dotStripped = NetHelper.stripTrailingDots(bareLower);
        if (dotStripped.isEmpty()
                || NetHelper.extractCanonicalIpv4FromHost(dotStripped) != null
                || NetHelper.isNonCanonicalWhatwgIpv4Alias(dotStripped)
                || "localhost".equals(dotStripped)
                || dotStripped.endsWith(".localhost")
                || dotStripped.endsWith(".invalid")) {
            return false;
        }
        String candidate = bareLower.endsWith(".")
                ? bareLower.substring(0, bareLower.length() - 1) : bareLower;
        if (candidate.isEmpty() || candidate.startsWith(".") || candidate.endsWith(".")) {
            return false;
        }
        boolean hasAlpha = false;
        boolean sawDot = false;
        boolean currentLabelHasNonDigit = false;
        int labelLen = 0;
        for (int i = 0; i < candidate.length(); i++) {
            char c = candidate.charAt(i);
            if (c == '.') {
                if (labelLen == 0 || candidate.charAt(i - 1) == '-') return false;
                sawDot = true;
                currentLabelHasNonDigit = false;
                labelLen = 0;
            } else if ((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-') {
                if (labelLen == 0 && c == '-') return false;
                if (c >= 'a' && c <= 'z') hasAlpha = true;
                if (c < '0' || c > '9') currentLabelHasNonDigit = true;
                if (++labelLen > 63) return false;
            } else {
                return false;
            }
        }
        if (sawDot && !currentLabelHasNonDigit) {
            return false; // RFC 3696 §2: multi-label DNS TLD must never be all-numeric
        }
        return hasAlpha && labelLen > 0 && candidate.charAt(candidate.length() - 1) != '-';
    }

    /** Returns {@code true} for local mDNS / LAN DNS hostnames ({@code *.local}, {@code *.lan}, {@code *.home.arpa}, or single-label). */
    public static boolean isValidLocalLanHostname(@Nullable String rawHost) {
        String bare = extractBareHostFromEndpoint(rawHost);
        if (!isValidRfc1123DnsHostname(bare)) {
            return false;
        }
        String clean = bare.endsWith(".") ? bare.substring(0, bare.length() - 1) : bare;
        return clean.indexOf('.') < 0
                || clean.endsWith(".local")
                || clean.endsWith(".lan")
                || clean.endsWith(".home.arpa");
    }

    /** Returns {@code true} for multi-label public FQDN hostnames (resolved via non-VPN DNS with Fake-IP rejection). */
    public static boolean isValidPublicWanHostname(@Nullable String rawHost) {
        String bare = extractBareHostFromEndpoint(rawHost);
        if (!isValidRfc1123DnsHostname(bare)) {
            return false;
        }
        String clean = bare.endsWith(".") ? bare.substring(0, bare.length() - 1) : bare;
        return clean.indexOf('.') > 0
                && !clean.endsWith(".local")
                && !clean.endsWith(".lan")
                && !clean.endsWith(".home.arpa");
    }

    /** Validates a Tier-2 direct WAN candidate (globally routable WAN IPv4 literal or public WAN FQDN). */
    public static boolean isValidWanDirectCandidate(@Nullable String rawHost) {
        return !isOsForbiddenSyntheticEndpoint(rawHost)
                && (isGloballyRoutableWanIpv4(rawHost) || isValidPublicWanHostname(rawHost));
    }

    /**
     * Validates a Tier-1 direct LAN or Global Public IPv6 candidate (RFC 1918 LAN IPv4, non-synthetic
     * LAN ULA IPv6, Global Unicast Public IPv6, or local mDNS/LAN hostname), rejecting loopback,
     * unspecified, multicast, {@code 198.18.0.0/15} Fake-IP/overlay bus, and {@code fd56:5350:0100::/48}.
     */
    public static boolean isValidLanOrPublicIpv6DirectCandidate(@Nullable String rawHost) {
        if (isOsForbiddenSyntheticEndpoint(rawHost)) {
            return false;
        }
        String bare = extractBareHostFromEndpoint(rawHost);
        if (bare.isEmpty()) {
            return false;
        }
        String canonicalV4 = NetHelper.extractCanonicalIpv4FromHost(bare);
        if (canonicalV4 != null) {
            long ip = NetHelper.parseIpv4ToLong(canonicalV4);
            return (ip & 0xFF00_0000L) == 0x0A00_0000L
                    || (ip & 0xFFF0_0000L) == 0xAC10_0000L
                    || (ip & 0xFFFF_0000L) == 0xC0A8_0000L;
        }
        if (bare.indexOf(':') >= 0) {
            if (isGloballyRoutablePublicIpv6(bare)) {
                return true;
            }
            byte[] v6 = NetHelper.parseIpv6To16Bytes(bare);
            return v6 != null && (v6[0] & 0xFE) == 0xFC;
        }
        return isValidLocalLanHostname(bare);
    }

    public static boolean hasCellularOrMeteredHint(long networkHandle) {
        return (networkHandle & VibeProtocolConstants.NETWORK_HINT_CELLULAR_OR_METERED) != 0L;
    }

    public static long canonicalizeRawNetworkHandle(long networkHandle) {
        if (networkHandle == 0L) {
            return 0L;
        }
        long stripped = networkHandle & VibeProtocolConstants.NETWORK_RAW_HANDLE_MASK;
        return stripped != 0L ? stripped : 1L;
    }

    public static long encodeHintedNetworkHandle(long rawOrHintedHandle, boolean isCellularOrMetered) {
        long canonical = canonicalizeRawNetworkHandle(rawOrHintedHandle);
        if (canonical == 0L) {
            return 0L;
        }
        return isCellularOrMetered
                ? (canonical | VibeProtocolConstants.NETWORK_HINT_CELLULAR_OR_METERED)
                : canonical;
    }

    public static boolean isCellularOrMeteredCapabilities(@Nullable NetworkCapabilities nc) {
        return nc != null
                && (nc.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
                         || !nc.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED));
    }

    public static boolean isCellularOrMeteredNetwork(
            @NonNull ConnectivityManager cm,
            @NonNull Network network
    ) {
        try {
            return isCellularOrMeteredCapabilities(cm.getNetworkCapabilities(network));
        } catch (Throwable ignored) {
            return false;
        }
    }

    @NonNull
    public static String stripBrackets(@Nullable String rawHost) {
        if (rawHost == null) {
            return "";
        }
        String trimmed = rawHost.trim();
        if (trimmed.startsWith("[") && trimmed.endsWith("]") && trimmed.length() > 2) {
            return trimmed.substring(1, trimmed.length() - 1).trim();
        }
        return trimmed;
    }

    /**
     * Parses an explicit {@code 1..65535} decimal port from {@code [ipv6]:port} or single-colon
     * {@code host:port}, returning {@code -1} for unbracketed multi-colon IPv6 or bare hosts.
     */
    public static int parseExplicitPort(@Nullable String endpoint) {
        if (endpoint == null) {
            return -1;
        }
        String trimmed = endpoint.trim();
        if (trimmed.isEmpty()) {
            return -1;
        }
        String portSlice = null;
        if (trimmed.startsWith("[")) {
            int closeIdx = trimmed.indexOf(']');
            if (closeIdx > 1 && closeIdx + 1 < trimmed.length() && trimmed.charAt(closeIdx + 1) == ':') {
                portSlice = trimmed.substring(closeIdx + 2).trim();
            }
        } else {
            int firstColon = trimmed.indexOf(':');
            if (firstColon > 0 && firstColon == trimmed.lastIndexOf(':')) {
                portSlice = trimmed.substring(firstColon + 1).trim();
            }
        }
        if (portSlice == null || portSlice.isEmpty()) {
            return -1;
        }
        int acc = 0;
        for (int i = 0; i < portSlice.length(); i++) {
            char c = portSlice.charAt(i);
            if (c < '0' || c > '9') {
                return -1;
            }
            acc = acc * 10 + (c - '0');
            if (acc > 65535) {
                return -1;
            }
        }
        return StreamPortProfile.clampPort(acc);
    }

    public static boolean hasExplicitPort(@Nullable String endpoint) {
        return parseExplicitPort(endpoint) > 0;
    }

    @NonNull
    public static String extractBareHostPreservingCase(@Nullable String endpoint) {
        if (endpoint == null) {
            return "";
        }
        String trimmed = endpoint.trim();
        if (trimmed.isEmpty()) {
            return "";
        }
        if (trimmed.startsWith("[")) {
            int closeIdx = trimmed.indexOf(']');
            if (closeIdx > 1) {
                return stripBrackets(trimmed.substring(1, closeIdx));
            }
        }
        int firstColon = trimmed.indexOf(':');
        if (firstColon > 0 && firstColon == trimmed.lastIndexOf(':')) {
            return trimmed.substring(0, firstColon).trim();
        }
        return stripBrackets(trimmed);
    }

    @NonNull
    public static String extractBareHostFromEndpoint(@Nullable String endpoint) {
        return extractBareHostPreservingCase(endpoint).toLowerCase(Locale.ROOT);
    }

    /**
     * Formats {@code hostOrEndpoint} (bare IPv4, unbracketed/bracketed IPv6, DNS hostname, or
     * pre-ported {@code host:port} / {@code [ipv6]:port}) onto the specified UDP/TCP {@code port}
     * without double-bracketing or duplicating {@code :port}.
     */
    @NonNull
    public static String formatSocketEndpoint(@Nullable String hostOrEndpoint, int port) {
        String cleanHost = extractBareHostPreservingCase(hostOrEndpoint);
        if (cleanHost.isEmpty()) {
            return "";
        }
        int effectivePort = StreamPortProfile.clampPort(port);
        if (effectivePort <= 0) {
            effectivePort = VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT;
        }
        boolean rawIpv6 = cleanHost.indexOf(':') >= 0;
        return String.format(Locale.ROOT, rawIpv6 ? "[%s]:%d" : "%s:%d", cleanHost, effectivePort);
    }

    /**
     * Canonicalizes any endpoint input ({@code "hostname:47999"}, {@code "[240e:...]:47999"},
     * {@code "240e:...:4799"}, {@code "192.168.1.10:47999"}, {@code "192.168.1.10"}), preserving
     * an explicit valid {@code 1..65535} port when present or applying {@code defaultPort} otherwise.
     */
    @NonNull
    public static String normalizeSocketEndpoint(@Nullable String rawHostOrEndpoint, int defaultPort) {
        int explicitPort = parseExplicitPort(rawHostOrEndpoint);
        return formatSocketEndpoint(rawHostOrEndpoint, explicitPort > 0 ? explicitPort : defaultPort);
    }

    @NonNull
    public static String resolveVspQuicEndpoint(
            @Nullable String host,
            int baseHttpPort,
            @Nullable String pinnedHostId
    ) {
        String cleanHost = extractBareHostPreservingCase(host);
        int derivedVspPort = StreamPortProfile.deriveVspQuicUdpPort(baseHttpPort);
        if (pinnedHostId != null) {
            int pinnedPort = parseExplicitPort(pinnedHostId);
            if (pinnedPort > 0
                    && (cleanHost.isEmpty() || cleanHost.equalsIgnoreCase(extractBareHostFromEndpoint(pinnedHostId)))) {
                return formatSocketEndpoint(
                        cleanHost.isEmpty() ? pinnedHostId : cleanHost,
                        pinnedPort);
            }
        }
        if (cleanHost.isEmpty()) {
            return "";
        }
        return formatSocketEndpoint(cleanHost, derivedVspPort);
    }

    public static boolean isVspSyntheticTunnelUla(@Nullable String rawHost) {
        String bare = extractBareHostFromEndpoint(rawHost);
        byte[] v6 = NetHelper.parseIpv6To16Bytes(bare);
        if (v6 == null) {
            return false;
        }
        int seg0 = ((v6[0] & 0xFF) << 8) | (v6[1] & 0xFF);
        int seg1 = ((v6[2] & 0xFF) << 8) | (v6[3] & 0xFF);
        int seg2 = ((v6[4] & 0xFF) << 8) | (v6[5] & 0xFF);
        return seg0 == VibeProtocolConstants.VSP_SYNTHETIC_ULA_SEG0
                && seg1 == VibeProtocolConstants.VSP_SYNTHETIC_ULA_SEG1
                && seg2 == VibeProtocolConstants.VSP_SYNTHETIC_ULA_SEG2;
    }

    public static boolean isVspSyntheticOverlayBusIpv4(@Nullable String rawHost) {
        String bare = NetHelper.stripTrailingDots(extractBareHostFromEndpoint(rawHost));
        String v4 = NetHelper.extractCanonicalIpv4FromHost(bare);
        long ip = NetHelper.parseIpv4ToLong(v4);
        return ip >= 0L
                && (ip & VibeProtocolConstants.VSP_SYNTHETIC_OVERLAY_BUS_IPV4_MASK)
                        == VibeProtocolConstants.VSP_SYNTHETIC_OVERLAY_BUS_IPV4_PREFIX;
    }

    public static boolean isOsForbiddenSyntheticEndpoint(@Nullable String rawHost) {
        return isVspSyntheticTunnelUla(rawHost) || isVspSyntheticOverlayBusIpv4(rawHost);
    }

    public static boolean isClashFakeIpTunCompatIpv4(@Nullable String rawHost) {
        String bare = NetHelper.stripTrailingDots(extractBareHostFromEndpoint(rawHost));
        String v4 = NetHelper.extractCanonicalIpv4FromHost(bare);
        long ip = NetHelper.parseIpv4ToLong(v4);
        if (ip < 0L) {
            return false;
        }
        boolean in198_18_slash15 = (ip & VibeProtocolConstants.CLASH_FAKE_IP_TUN_IPV4_MASK)
                == VibeProtocolConstants.CLASH_FAKE_IP_TUN_IPV4_PREFIX;
        boolean inReservedBus = (ip & VibeProtocolConstants.VSP_SYNTHETIC_OVERLAY_BUS_IPV4_MASK)
                == VibeProtocolConstants.VSP_SYNTHETIC_OVERLAY_BUS_IPV4_PREFIX;
        return in198_18_slash15 && !inReservedBus;
    }

    /**
     * Zero-packet pre-bind physical STUN target firewall in 1:1 parity with Rust
     * {@code stun_mux.rs::ensure_physical_stun_target_allowed}: rejects explicit {@code :0} or
     * out-of-range ports, malformed brackets, empty DNS labels ({@code .example.com}, {@code foo..bar}),
     * WHATWG octal/hex/dword IPv4 aliases, VSP/1 synthetic ULA/overlay bus, {@code 198.18.0.0/15}
     * Fake-IP TUN addresses (including IPv4-mapped / NAT64), and unspecified ({@code 0.0.0.0/8},
     * {@code ::}) or multicast/Class-E ({@code >= 224.0.0.0}, {@code ff00::/8}) targets.
     */
    public static boolean isForbiddenPhysicalStunTarget(@Nullable String rawEndpoint) {
        if (rawEndpoint == null) {
            return true;
        }
        String trimmed = rawEndpoint.trim();
        if (trimmed.isEmpty()) {
            return true;
        }
        if (trimmed.startsWith("[")) {
            int closeIdx = trimmed.indexOf(']');
            if (closeIdx <= 1 || NetHelper.parseIpv6To16Bytes(trimmed.substring(1, closeIdx)) == null) {
                return true;
            }
            if (closeIdx + 1 < trimmed.length() && parseExplicitPort(trimmed) <= 0) {
                return true;
            }
        } else {
            if (trimmed.indexOf('[') >= 0 || trimmed.indexOf(']') >= 0) {
                return true;
            }
            int firstColon = trimmed.indexOf(':');
            if (firstColon == 0) {
                return true;
            }
            if (firstColon > 0) {
                if (firstColon == trimmed.lastIndexOf(':')) {
                    if (parseExplicitPort(trimmed) <= 0) {
                        return true;
                    }
                } else if (NetHelper.parseIpv6To16Bytes(trimmed) == null) {
                    return true;
                }
            }
        }
        String clean = NetHelper.stripBracketsAndZone(extractBareHostFromEndpoint(trimmed));
        if (clean == null || clean.isEmpty()
                || clean.startsWith(".") || clean.contains("..")
                || NetHelper.isNonCanonicalWhatwgIpv4Alias(clean)
                || isOsForbiddenSyntheticEndpoint(clean)
                || isClashFakeIpTunCompatIpv4(clean)) {
            return true;
        }
        String dotStripped = clean.indexOf(':') < 0 ? NetHelper.stripTrailingDots(clean) : clean;
        String v4 = NetHelper.extractCanonicalIpv4FromHost(dotStripped);
        if (v4 != null) {
            long ip = NetHelper.parseIpv4ToLong(v4);
            int firstOctet = (int) ((ip >>> 24) & 0xFF);
            return ip < 0L || firstOctet == 0 || firstOctet >= 224;
        }
        byte[] v6 = NetHelper.parseIpv6To16Bytes(dotStripped);
        if (v6 != null) {
            if ((v6[0] & 0xFF) == 0xFF) {
                return true;
            }
            for (byte b : v6) {
                if (b != 0) {
                    return false;
                }
            }
            return true;
        }
        return false;
    }
}
