package com.limelight.easytier;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nvstream.StreamPortProfile;
import com.limelight.utils.NetHelper;

import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Objects;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Per-host EasyTier peer virtual-IP and local loopback metadata registry.
 *
 * <p>In VSP/1 v1.2 Route A+ zero-TUN capability-pipe mode, streaming sessions target either a
 * peer's virtual IPv4 ({@code 10.144.144.x}) directly (resolved to VSP/1 QUIC UDP port {@code 47999}
 * and mapped to {@code [fd56:5350:0100:<epoch>::<peer_hi>:<peer_lo>]:47999} inside
 * {@code vibe-quic-core}) or an isolated {@code 127.26.x.y} loopback alias for legacy TCP/RTSP
 * compatibility. {@link #isManagedTunnelHost(String, boolean)} and
 * {@link #getByHostOrLoopbackIp(String)} unify lookup across both address representations so UI
 * route badges, {@code /serverinfo} {@code <LocalIP>} sanitizers, and tunnel session guards behave
 * identically in direct-pipe and loopback-alias modes.</p>
 */
public final class EasyTierLoopbackRegistry {
    public static final int DEFAULT_HTTP_PORT = StreamPortProfile.DEFAULT_HTTP_PORT;
    private static final String LOOPBACK_PREFIX = "127.26.";
    private static final String STANDARD_LOOPBACK = "127.0.0.1";

    private static volatile Boolean extendedLoopbackSupported = null;

    /** Immutable binding associating an EasyTier peer virtual IPv4 with its HTTP/HTTPS ports and loopback alias. */
    public static final class HostBinding {
        public final String virtualIp;
        public final String loopbackIp;
        public final int baseHttpPort;
        public final int httpsPort;

        public HostBinding(String virtualIp, String loopbackIp, int baseHttpPort, int httpsPort) {
            this.virtualIp = virtualIp;
            this.loopbackIp = loopbackIp;
            this.baseHttpPort = StreamPortProfile.normalizeHttpPort(baseHttpPort);
            this.httpsPort = Math.max(0, httpsPort);
        }

        public int portDelta() {
            return StreamPortProfile.portDelta(baseHttpPort);
        }

        @Override
        public boolean equals(Object o) {
            if (this == o) return true;
            if (!(o instanceof HostBinding)) return false;
            HostBinding that = (HostBinding) o;
            return baseHttpPort == that.baseHttpPort
                    && httpsPort == that.httpsPort
                    && virtualIp.equals(that.virtualIp)
                    && loopbackIp.equals(that.loopbackIp);
        }

        @Override
        public int hashCode() {
            return Objects.hash(virtualIp, loopbackIp, baseHttpPort, httpsPort);
        }
    }

    /** Deterministic port-mapping descriptor retained for multi-host port-family conflict inspection. */
    public static final class PortForwardRule {
        public final String proto;
        public final String bindAddr;
        public final String dstAddr;

        public PortForwardRule(@NonNull String proto, @NonNull String bindAddr, @NonNull String dstAddr) {
            this.proto = proto;
            this.bindAddr = bindAddr;
            this.dstAddr = dstAddr;
        }

        @Override
        public boolean equals(Object o) {
            if (this == o) return true;
            if (!(o instanceof PortForwardRule)) return false;
            PortForwardRule that = (PortForwardRule) o;
            return proto.equals(that.proto)
                    && bindAddr.equals(that.bindAddr)
                    && dstAddr.equals(that.dstAddr);
        }

        @Override
        public int hashCode() {
            return Objects.hash(proto, bindAddr, dstAddr);
        }
    }

    private static final class ForwardBindKey {
        final String proto;
        final String loopbackIp;
        final int port;

        ForwardBindKey(@NonNull String proto, @NonNull String loopbackIp, int port) {
            this.proto = proto;
            this.loopbackIp = loopbackIp;
            this.port = port;
        }

        @Override
        public boolean equals(Object o) {
            if (this == o) return true;
            if (!(o instanceof ForwardBindKey)) return false;
            ForwardBindKey that = (ForwardBindKey) o;
            return port == that.port
                    && proto.equals(that.proto)
                    && loopbackIp.equals(that.loopbackIp);
        }

        @Override
        public int hashCode() {
            return Objects.hash(proto, loopbackIp, port);
        }
    }

    private final Map<String, HostBinding> bindingsByVirtualIp = new ConcurrentHashMap<>();
    private final Map<String, HostBinding> bindingsByLoopbackIp = new ConcurrentHashMap<>();
    private final AtomicLong rulesRevision = new AtomicLong(0L);
    private volatile String activeFallbackVirtualIp = null;

    public long getRulesRevision() {
        return rulesRevision.get();
    }

    /** Preloads persisted peer virtual-IP metadata without overwriting an already-active runtime entry. */
    public synchronized void preloadHostMetadata(@Nullable String rawVirtualIp, int baseHttpPort, int httpsPort) {
        String cleanIp = normalizeIpv4Literal(rawVirtualIp);
        if (cleanIp == null || bindingsByVirtualIp.containsKey(cleanIp)) {
            return;
        }
        int normalizedHttp = StreamPortProfile.normalizeHttpPort(baseHttpPort);
        int normalizedHttps = Math.max(0, httpsPort);
        if (supportsExtendedLoopback()) {
            String loopbackIp = allocateExtendedLoopbackIp(cleanIp);
            HostBinding binding = new HostBinding(cleanIp, loopbackIp, normalizedHttp, normalizedHttps);
            bindingsByVirtualIp.put(cleanIp, binding);
            bindingsByLoopbackIp.put(loopbackIp, binding);
            rulesRevision.incrementAndGet();
        } else {
            HostBinding binding = new HostBinding(cleanIp, STANDARD_LOOPBACK, normalizedHttp, normalizedHttps);
            bindingsByVirtualIp.put(cleanIp, binding);
            if (activeFallbackVirtualIp == null) {
                activeFallbackVirtualIp = cleanIp;
                bindingsByLoopbackIp.put(STANDARD_LOOPBACK, binding);
                rulesRevision.incrementAndGet();
            }
        }
    }

    /** Registers or updates a peer virtual-IP binding and bumps {@link #getRulesRevision()} on mutation. */
    @Nullable
    public synchronized HostBinding registerHost(@Nullable String rawVirtualIp, int baseHttpPort, int httpsPort) {
        String cleanIp = normalizeIpv4Literal(rawVirtualIp);
        if (cleanIp == null) {
            return null;
        }
        int normalizedHttp = StreamPortProfile.normalizeHttpPort(baseHttpPort);
        HostBinding existing = bindingsByVirtualIp.get(cleanIp);
        String loopbackIp;
        if (existing != null && existing.loopbackIp.startsWith(LOOPBACK_PREFIX)) {
            loopbackIp = existing.loopbackIp;
        } else if (supportsExtendedLoopback()) {
            loopbackIp = allocateExtendedLoopbackIp(cleanIp);
        } else {
            loopbackIp = STANDARD_LOOPBACK;
        }

        boolean changed = false;
        if (STANDARD_LOOPBACK.equals(loopbackIp) && !cleanIp.equals(activeFallbackVirtualIp)) {
            activeFallbackVirtualIp = cleanIp;
            changed = true;
        }

        int mergedHttps = httpsPort > 0 ? httpsPort : (existing != null ? existing.httpsPort : 0);
        HostBinding updated = new HostBinding(cleanIp, loopbackIp, normalizedHttp, mergedHttps);
        if (!updated.equals(existing) || !updated.equals(bindingsByLoopbackIp.get(loopbackIp))) {
            changed = true;
        }
        bindingsByVirtualIp.put(cleanIp, updated);
        bindingsByLoopbackIp.put(loopbackIp, updated);
        if (changed) {
            rulesRevision.incrementAndGet();
        }
        return updated;
    }

    /** Removes a peer virtual-IP binding and rotates the {@code 127.0.0.1} fallback if needed. */
    public synchronized void unregisterHost(@Nullable String rawVirtualIp) {
        String cleanIp = normalizeIpv4Literal(rawVirtualIp);
        if (cleanIp == null) {
            return;
        }
        HostBinding removed = bindingsByVirtualIp.remove(cleanIp);
        if (removed != null) {
            bindingsByLoopbackIp.remove(removed.loopbackIp, removed);
            if (cleanIp.equals(activeFallbackVirtualIp)) {
                activeFallbackVirtualIp = null;
                if (!bindingsByVirtualIp.isEmpty()) {
                    HostBinding replacement = bindingsByVirtualIp.values().iterator().next();
                    activeFallbackVirtualIp = replacement.virtualIp;
                    bindingsByLoopbackIp.put(STANDARD_LOOPBACK, replacement);
                }
            }
            rulesRevision.incrementAndGet();
        }
    }

    /** Promotes {@code rawVirtualIp} as the active {@code 127.0.0.1} target on kernels lacking {@code 127.26.0.0/16}. */
    public synchronized void promoteActiveHost(@Nullable String rawVirtualIp) {
        String cleanIp = normalizeIpv4Literal(rawVirtualIp);
        if (cleanIp != null && bindingsByVirtualIp.containsKey(cleanIp)) {
            if (!supportsExtendedLoopback() && !cleanIp.equals(activeFallbackVirtualIp)) {
                activeFallbackVirtualIp = cleanIp;
                HostBinding b = bindingsByVirtualIp.get(cleanIp);
                if (b != null) {
                    bindingsByLoopbackIp.put(STANDARD_LOOPBACK, b);
                }
                rulesRevision.incrementAndGet();
            }
        }
    }

    @Nullable
    public HostBinding getByLoopbackIp(@Nullable String host) {
        if (host == null) {
            return null;
        }
        return bindingsByLoopbackIp.get(host.trim());
    }

    /**
     * Resolves a {@link HostBinding} whether {@code host} is a {@code 127.26.x.y} / {@code 127.0.0.1}
     * loopback alias or a Route A+ peer virtual IPv4 ({@code 10.144.144.x}).
     */
    @Nullable
    public HostBinding getByHostOrLoopbackIp(@Nullable String host) {
        if (host == null) {
            return null;
        }
        HostBinding byLoopback = bindingsByLoopbackIp.get(host.trim());
        if (byLoopback != null) {
            return byLoopback;
        }
        String cleanV4 = normalizeIpv4Literal(host);
        return cleanV4 != null ? bindingsByVirtualIp.get(cleanV4) : null;
    }

    /** Returns {@code true} iff {@code host} is an allocated {@code 127.26.x.y} or {@code 127.0.0.1} loopback literal. */
    public static boolean isLoopbackAddress(@Nullable String host) {
        if (host == null) {
            return false;
        }
        String trimmed = host.trim();
        return trimmed.startsWith(LOOPBACK_PREFIX) || STANDARD_LOOPBACK.equals(trimmed);
    }

    public boolean isManagedLoopback(@Nullable String host, boolean easyTierInstanceRunning) {
        if (host == null) {
            return false;
        }
        String trimmed = host.trim();
        if (trimmed.startsWith(LOOPBACK_PREFIX)) {
            return true;
        }
        if (STANDARD_LOOPBACK.equals(trimmed)) {
            return easyTierInstanceRunning && activeFallbackVirtualIp != null;
        }
        return easyTierInstanceRunning && bindingsByLoopbackIp.containsKey(trimmed);
    }

    /**
     * Unified Route A+ tunnel target check: matches both managed {@code 127.26.x.y} loopbacks and
     * registered EasyTier peer virtual IPv4 addresses when the capability pipe is running.
     */
    public boolean isManagedTunnelHost(@Nullable String host, boolean easyTierInstanceRunning) {
        if (isManagedLoopback(host, easyTierInstanceRunning)) {
            return true;
        }
        if (!easyTierInstanceRunning || host == null) {
            return false;
        }
        String cleanV4 = normalizeIpv4Literal(host);
        return cleanV4 != null && bindingsByVirtualIp.containsKey(cleanV4);
    }

    @NonNull
    public synchronized List<PortForwardRule> buildPortForwardRules() {
        if (bindingsByVirtualIp.isEmpty()) {
            return Collections.emptyList();
        }
        Map<ForwardBindKey, PortForwardRule> uniqueByBind = new LinkedHashMap<>();
        Collection<HostBinding> activeBindings;
        if (!supportsExtendedLoopback()) {
            if (activeFallbackVirtualIp == null) {
                return Collections.emptyList();
            }
            HostBinding primary = bindingsByVirtualIp.get(activeFallbackVirtualIp);
            activeBindings = primary != null
                    ? Collections.singletonList(primary)
                    : Collections.emptyList();
        } else {
            activeBindings = bindingsByVirtualIp.values();
        }

        for (HostBinding binding : activeBindings) {
            addHostPortFamily(uniqueByBind, binding);
        }
        return new ArrayList<>(uniqueByBind.values());
    }

    private static void addHostPortFamily(Map<ForwardBindKey, PortForwardRule> sink, HostBinding binding) {
        for (int port : StreamPortProfile.tcpForwardPorts(binding.baseHttpPort, binding.httpsPort)) {
            putRule(sink, "tcp", binding.loopbackIp, binding.virtualIp, port);
        }
        for (int port : StreamPortProfile.udpStreamPorts(binding.baseHttpPort)) {
            putRule(sink, "udp", binding.loopbackIp, binding.virtualIp, port);
        }
    }

    private static void putRule(
            Map<ForwardBindKey, PortForwardRule> sink,
            String proto,
            String loopbackIp,
            String virtualIp,
            int port
    ) {
        ForwardBindKey key = new ForwardBindKey(proto, loopbackIp, port);
        if (!sink.containsKey(key)) {
            sink.put(key, new PortForwardRule(
                    proto,
                    loopbackIp + ":" + port,
                    virtualIp + ":" + port
            ));
        }
    }

    @Nullable
    public static String rewriteRtspUrlHost(@Nullable String rtspUrl, @NonNull String targetLoopbackIp) {
        return rewriteRtspUrlHost(rtspUrl, targetLoopbackIp, DEFAULT_HTTP_PORT);
    }

    /**
     * Rewrites the host (and derives shifted RTSP ports when {@code baseHttpPort != 47989}) of an
     * RFC 3986 {@code rtsp://} or {@code rtspenc://} session URL while preserving userinfo and query tokens.
     */
    @Nullable
    public static String rewriteRtspUrlHost(
            @Nullable String rtspUrl,
            @NonNull String targetLoopbackIp,
            int baseHttpPort
    ) {
        if (rtspUrl == null || rtspUrl.trim().isEmpty() || targetLoopbackIp.isEmpty()) {
            return rtspUrl;
        }
        String trimmed = rtspUrl.trim();
        String lower = trimmed.toLowerCase(Locale.ROOT);
        final String schemePrefix;
        if (lower.startsWith("rtsp://")) {
            schemePrefix = trimmed.substring(0, 7);
        } else if (lower.startsWith("rtspenc://")) {
            schemePrefix = trimmed.substring(0, 10);
        } else {
            return rtspUrl;
        }

        String rest = trimmed.substring(schemePrefix.length());
        int authEnd = rest.length();
        for (int i = 0; i < rest.length(); i++) {
            char c = rest.charAt(i);
            if (c == '/' || c == '?' || c == '#') {
                authEnd = i;
                break;
            }
        }
        String authority = rest.substring(0, authEnd);
        String suffix = rest.substring(authEnd);

        String userInfoPrefix = "";
        int atIdx = authority.lastIndexOf('@');
        String hostPort = atIdx >= 0 ? authority.substring(atIdx + 1) : authority;
        if (atIdx >= 0) {
            userInfoPrefix = authority.substring(0, atIdx + 1);
        }

        String portPart = "";
        if (hostPort.startsWith("[")) {
            int closeBracket = hostPort.indexOf(']');
            if (closeBracket < 0) {
                return rtspUrl;
            }
            if (closeBracket + 1 < hostPort.length() && hostPort.charAt(closeBracket + 1) == ':') {
                int validPort = EasyTierInputNormalizer.parseStrictPort(hostPort.substring(closeBracket + 2));
                if (validPort <= 0) {
                    return rtspUrl;
                }
                portPart = ":" + validPort;
            }
        } else {
            int colonIdx = hostPort.lastIndexOf(':');
            if (colonIdx >= 0) {
                int validPort = EasyTierInputNormalizer.parseStrictPort(hostPort.substring(colonIdx + 1));
                if (validPort <= 0) {
                    return rtspUrl;
                }
                portPart = ":" + validPort;
            }
        }

        if (portPart.isEmpty() && StreamPortProfile.portDelta(baseHttpPort) != 0) {
            int customRtspPort = StreamPortProfile.deriveRtspPort(baseHttpPort);
            if (customRtspPort > 0) {
                portPart = ":" + customRtspPort;
            }
        }

        String formattedTarget = NetHelper.formatUriHost(targetLoopbackIp);
        return schemePrefix + userInfoPrefix + formattedTarget + portPart + suffix;
    }

    @Nullable
    public static String normalizeIpv4Literal(@Nullable String raw) {
        return EasyTierInputNormalizer.normalizeUnicastIpv4(raw);
    }

    @Nullable
    public static String normalizeIpv4Cidr(@Nullable String raw) {
        return EasyTierInputNormalizer.normalizeStaticVirtualIpv4Cidr(raw);
    }

    public static boolean isIpv4OnActiveLocalSubnet(@Nullable String rawAddress) {
        String clean = normalizeIpv4Literal(rawAddress);
        return clean != null && NetHelper.isIpv4OnActiveLocalSubnet(clean);
    }

    private String allocateExtendedLoopbackIp(String virtualIp) {
        long parsed = NetHelper.parseIpv4ToLong(virtualIp);
        int c = parsed >= 0L ? (int) ((parsed >>> 8) & 0xFF) : 0;
        int d = parsed >= 0L ? (int) (parsed & 0xFF) : 2;
        if (d == 0 || d == 255) {
            d = 2;
        }
        for (int attempt = 0; attempt < 512; attempt++) {
            int offset = (c * 256 + d + attempt) & 0xFFFF;
            int oc = (offset >> 8) & 0xFF;
            int od = offset & 0xFF;
            if (od == 0 || od == 255) {
                continue;
            }
            String candidate = LOOPBACK_PREFIX + oc + "." + od;
            if (!bindingsByLoopbackIp.containsKey(candidate)) {
                return candidate;
            }
        }
        return STANDARD_LOOPBACK;
    }

    static boolean supportsExtendedLoopback() {
        Boolean cached = extendedLoopbackSupported;
        if (cached != null) {
            return cached;
        }
        boolean supported = false;
        try (ServerSocket probe = new ServerSocket()) {
            probe.setReuseAddress(true);
            probe.bind(new InetSocketAddress(InetAddress.getByName("127.26.0.1"), 0));
            supported = true;
        } catch (IOException ignored) {
        }
        extendedLoopbackSupported = supported;
        return supported;
    }
}
