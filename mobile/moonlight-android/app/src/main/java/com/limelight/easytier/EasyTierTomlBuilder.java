package com.limelight.easytier;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.annotations.SerializedName;
import com.limelight.utils.NetHelper;
import com.limelight.vibe.VibeNetworkPolicy;

import java.net.InetAddress;
import java.net.NetworkInterface;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Enumeration;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

/**
 * Zero-concatenation Route A+ capability-pipe compiler serializing {@link EasyTierConfig} into a
 * strongly typed {@link PeerPipeConfigPayload} JSON document via {@link Gson} for
 * {@link com.easytier.jni.EasyTierJNI#startPeerPipeJson(String)}.
 *
 * <p>Enforces 1:1 bootstrap peer parity with Rust {@code easytier-ffi/src/pipe_config.rs} and
 * C++23 {@code Vibepollo/src/easytier/pipe_spec_compiler.cpp}: eliminates legacy v1.0 TOML
 * generation ({@code use_smoltcp}, {@code enable_kcp_proxy}, {@code [[port_forward]]}, and OS
 * {@code tun0} creation), restricts {@code bootstrap_peers} to the 8 Route A+ zero-TUN transport
 * schemes ({@code udp}, {@code tcp}, {@code ws}, {@code wss}, {@code http}, {@code https},
 * {@code txt}, {@code srv}), promotes schemeless {@code host[:port]} entries to {@code udp://...:11010},
 * canonicalizes lowercase scheme/authority and integer ports for deterministic deduplication,
 * strips trailing slashes on {@code txt/srv} and non-HTTP/WS schemes, brackets unbracketed IPv6
 * literals on {@code udp/tcp/txt/srv} while rejecting unbracketed IPv6 on {@code ws/wss/http/https}
 * and rejecting bracketed non-IPv6 hosts ({@code txt://[mesh.example.com]}), rejects interior
 * whitespace, empty DNS labels ({@code .example.com}, {@code foo..bar}), and non-IPv6 {@code %zone}
 * suffixes, and strips loopback, non-unicast, trailing-dot self/loopback aliases, WHATWG octal/hex
 * IPv4 aliases, VSP/1 synthetic overlay ({@code fd56:5350:0100::/48}, {@code 198.19.254.0/24}),
 * and canonicalized self-listen endpoints while preserving Clash/Mihomo {@code 198.18.0.0/15}
 * Fake-IP TUN compatibility.</p>
 */
public final class EasyTierTomlBuilder {

    private static final Gson GSON = new GsonBuilder().disableHtmlEscaping().create();
    private static final Gson GSON_PRETTY = new GsonBuilder().disableHtmlEscaping().setPrettyPrinting().create();

    /**
     * Strongly typed JSON schema consumed by Rust {@code easytier_pipe_start_json} (kept in
     * ProGuard/R8 via {@code @SerializedName}).
     */
    public static final class PeerPipeConfigPayload {
        @SerializedName("instance_name")
        public final String instanceName;

        @SerializedName("hostname")
        public final String hostname;

        @SerializedName("network_name")
        public final String networkName;

        @SerializedName("network_secret")
        public final String networkSecret;

        @SerializedName("bootstrap_peers")
        public final List<String> bootstrapPeers;

        @SerializedName("relay_peers")
        public final List<String> relayPeers;

        @SerializedName("listen_port")
        public final int listenPort;

        @SerializedName("enable_ipv6")
        public final boolean enableIpv6;

        @SerializedName("enable_upnp")
        public final boolean enableUpnp;

        @SerializedName("need_p2p")
        public final boolean needP2p;

        @SerializedName("sym_hole_punching")
        public final boolean symHolePunching;

        @SerializedName("latency_first")
        public final boolean latencyFirst;

        @SerializedName("strict_p2p_only")
        public final boolean strictP2pOnly;

        public PeerPipeConfigPayload(
                @NonNull String instanceName,
                @NonNull String hostname,
                @NonNull String networkName,
                @NonNull String networkSecret,
                @NonNull List<String> bootstrapPeers,
                @NonNull List<String> relayPeers,
                int listenPort,
                boolean enableIpv6,
                boolean enableUpnp,
                boolean needP2p,
                boolean symHolePunching,
                boolean latencyFirst,
                boolean strictP2pOnly
        ) {
            this.instanceName = instanceName;
            this.hostname = hostname;
            this.networkName = networkName;
            this.networkSecret = networkSecret;
            this.bootstrapPeers = Collections.unmodifiableList(new ArrayList<>(bootstrapPeers));
            this.relayPeers = Collections.unmodifiableList(new ArrayList<>(relayPeers));
            this.listenPort = listenPort;
            this.enableIpv6 = enableIpv6;
            this.enableUpnp = enableUpnp;
            this.needP2p = needP2p;
            this.symHolePunching = symHolePunching;
            this.latencyFirst = latencyFirst;
            this.strictP2pOnly = strictP2pOnly;
        }
    }

    /**
     * Immutable compilation result bundling the typed payload, exact wire JSON, SHA-256 idempotency
     * digest, secret-redacted diagnostic preview, and count of stripped self/loopback/unsupported URIs.
     */
    public static final class CompiledPlan {
        @NonNull public final PeerPipeConfigPayload payload;
        @NonNull public final String pipeConfigJson;
        @NonNull public final String configDigest;
        @NonNull public final String redactedPreview;
        public final int strippedLoopbackPeerCount;

        CompiledPlan(
                @NonNull PeerPipeConfigPayload payload,
                @NonNull String pipeConfigJson,
                @NonNull String configDigest,
                @NonNull String redactedPreview,
                int strippedLoopbackPeerCount
        ) {
            this.payload = payload;
            this.pipeConfigJson = pipeConfigJson;
            this.configDigest = configDigest;
            this.redactedPreview = redactedPreview;
            this.strippedLoopbackPeerCount = strippedLoopbackPeerCount;
        }
    }

    private static final class ParsedEndpoint {
        @Nullable final String scheme;
        @NonNull final String host;
        final int explicitPort;
        final int effectivePort;
        @NonNull final String userInfo;
        @NonNull final String suffix;
        final boolean unbracketedIpv6;

        ParsedEndpoint(
                @Nullable String scheme,
                @NonNull String host,
                int explicitPort,
                int effectivePort,
                @NonNull String userInfo,
                @NonNull String suffix,
                boolean unbracketedIpv6
        ) {
            this.scheme = scheme;
            this.host = host;
            this.explicitPort = explicitPort;
            this.effectivePort = effectivePort;
            this.userInfo = userInfo;
            this.suffix = suffix;
            this.unbracketedIpv6 = unbracketedIpv6;
        }
    }

    private EasyTierTomlBuilder() {
    }

    /**
     * Returns {@code true} iff {@code scheme} is one of the 8 Route A+ zero-TUN bootstrap schemes
     * accepted by Rust {@code easytier-ffi/src/pipe_config.rs::PeerPipeConfig::validate_and_sanitize}.
     */
    public static boolean isRouteAPlusSupportedPipeScheme(@Nullable String scheme) {
        if (scheme == null) {
            return false;
        }
        switch (scheme.toLowerCase(Locale.ROOT)) {
            case "udp":
            case "tcp":
            case "ws":
            case "wss":
            case "http":
            case "https":
            case "txt":
            case "srv":
                return true;
            default:
                return false;
        }
    }

    /**
     * Resolves the Route A+ default bootstrap port for {@code scheme} in 1:1 parity with Rust
     * {@code pipe_config.rs} ({@code DEFAULT_PEER_PORT_TCP_UDP = 11010} + WHATWG {@code port_or_known_default})
     * and C++23 {@code pipe_spec_compiler.cpp::default_port_for_scheme}.
     */
    public static int defaultPipePortForScheme(@Nullable String scheme) {
        if (scheme == null) {
            return -1;
        }
        String norm = scheme.toLowerCase(Locale.ROOT);
        switch (norm) {
            case "udp":
            case "tcp":
                return EasyTierConfig.DEFAULT_PEER_PORT_TCP_UDP;
            case "ws":
            case "http":
                return EasyTierConfig.DEFAULT_PEER_PORT_WS_HTTP;
            case "wss":
            case "https":
                return EasyTierConfig.DEFAULT_PEER_PORT_WSS_HTTPS;
            case "txt":
            case "srv":
                return 0;
            default:
                return EasyTierInputNormalizer.defaultPortForScheme(norm);
        }
    }

    /** Compiles {@code config} into an idempotent {@link CompiledPlan} under the active P2P/relay mode. */
    @NonNull
    public static CompiledPlan compile(@NonNull EasyTierConfig config, boolean relayOnlyOnce) {
        return compile(config, relayOnlyOnce, Collections.emptySet());
    }

    /**
     * Compiles {@code config} into a {@link CompiledPlan}, stripping loopback, non-unicast, VSP/1
     * synthetic, unsupported-scheme, unbracketed {@code ws/wss/http/https} IPv6, and self-listen
     * bootstrap peers against active local NIC addresses plus {@code extraKnownLocalIps}.
     * A one-session relay grant permits fallback while keeping direct discovery enabled.
     */
    @NonNull
    public static CompiledPlan compile(
            @NonNull EasyTierConfig config,
            boolean relayOnlyOnce,
            @Nullable Set<String> extraKnownLocalIps
    ) {
        String instanceName = config.instanceName.isEmpty()
                ? EasyTierConfig.INSTANCE_NAME
                : config.instanceName;
        String hostname = config.hostname.isEmpty()
                ? EasyTierConfig.defaultDeviceHostname()
                : config.hostname;
        Set<String> localIpKeys = collectLocalInterfaceIpKeys(extraKnownLocalIps);
        String normSelfHost = NetHelper.stripTrailingDots(hostname.toLowerCase(Locale.ROOT));

        Set<String> sanitizedPeers = new LinkedHashSet<>();
        int strippedCount = 0;
        for (String rawPeer : config.resolvedPeerUrls()) {
            if (rawPeer == null) {
                continue;
            }
            String trimmed = EasyTierInputNormalizer.stripInvisibleAndFullWidth(rawPeer).trim();
            if (trimmed.isEmpty()) {
                continue;
            }
            ParsedEndpoint ep = parseEndpointUri(trimmed);
            if (ep != null && ep.scheme == null) {
                trimmed = EasyTierConfig.DEFAULT_PROTOCOL + "://" + trimmed;
                ep = parseEndpointUri(trimmed);
            }
            if (ep == null || ep.scheme == null || !isRouteAPlusSupportedPipeScheme(ep.scheme)) {
                strippedCount++;
                continue;
            }
            boolean portlessDnsDiscovery = "txt".equals(ep.scheme) || "srv".equals(ep.scheme);
            if (ep.unbracketedIpv6 && !portlessDnsDiscovery
                    && !"udp".equals(ep.scheme) && !"tcp".equals(ep.scheme)) {
                strippedCount++;
                continue;
            }
            if (!portlessDnsDiscovery && ep.effectivePort <= 0) {
                strippedCount++;
                continue;
            }
            if (isForbiddenParsedEndpoint(ep, config.listenPort, normSelfHost, localIpKeys)) {
                strippedCount++;
                continue;
            }
            sanitizedPeers.add(formatCompiledPipePeerUri(trimmed, ep));
        }

        List<String> grants = new ArrayList<>();
        for (String candidate : sanitizedPeers) {
            if (config.isRelayAllowedForServer(candidate)) grants.add(candidate);
        }
        boolean canRelay = !grants.isEmpty();
        boolean forceRelay = canRelay && !relayOnlyOnce && config.transportPolicy == EasyTierConfig.POLICY_FORCE_RELAY;
        if (forceRelay || (canRelay && relayOnlyOnce)) sanitizedPeers.retainAll(grants);
        boolean effectiveNeedP2p = !canRelay || (!forceRelay && config.needP2p);
        boolean effectiveSymHolePunch = !forceRelay && config.symHolePunching;
        boolean effectiveStrictP2pOnly = !canRelay || MeshProbePolicy.directOnly(config, relayOnlyOnce);

        PeerPipeConfigPayload payload = new PeerPipeConfigPayload(
                instanceName,
                hostname,
                config.networkName,
                config.networkSecret,
                new ArrayList<>(sanitizedPeers),
                effectiveStrictP2pOnly ? Collections.emptyList() : grants,
                config.listenPort,
                config.enableIpv6,
                config.enableUpnp,
                effectiveNeedP2p,
                effectiveSymHolePunch,
                config.latencyFirst,
                effectiveStrictP2pOnly
        );

        String exactJson = GSON.toJson(payload);
        PeerPipeConfigPayload redactedPayload = new PeerPipeConfigPayload(
                payload.instanceName,
                payload.hostname,
                payload.networkName,
                payload.networkSecret.isEmpty() ? "" : "***",
                payload.bootstrapPeers,
                payload.relayPeers,
                payload.listenPort,
                payload.enableIpv6,
                payload.enableUpnp,
                payload.needP2p,
                payload.symHolePunching,
                payload.latencyFirst,
                payload.strictP2pOnly
        );
        String redactedJson = GSON_PRETTY.toJson(redactedPayload);

        return new CompiledPlan(
                payload,
                exactJson,
                NetHelper.fastSha256Hex(exactJson),
                redactedJson,
                strippedCount
        );
    }

    /**
     * Unconditionally emits the canonicalized bootstrap peer URI (lowercase scheme, preserved
     * {@code userInfo}, lowercase authority host with single-trailing-dot IPv4 canonicalization
     * and IPv6 brackets, canonical integer {@code :port}, and {@code ws/wss/http/https} path/query
     * suffix) in 1:1 parity with C++23 {@code pipe_spec_compiler.cpp::format_compiled_pipe_peer_uri}
     * and Rust {@code pipe_config.rs}, ensuring case- and slash-equivalent authorities deduplicate.
     */
    @NonNull
    private static String formatCompiledPipePeerUri(@NonNull String originalTrimmed, @NonNull ParsedEndpoint ep) {
        boolean needsDefaultTcpUdpPort =
                ("udp".equals(ep.scheme) || "tcp".equals(ep.scheme)) && ep.explicitPort <= 0;
        String dotStrippedHost = ep.host.indexOf(':') >= 0
                ? ep.host
                : NetHelper.stripTrailingDots(ep.host);
        boolean trailingDotIpv4 = dotStrippedHost.length() < ep.host.length()
                && NetHelper.parseIpv4ToLong(dotStrippedHost) >= 0L;
        String effectiveHost = trailingDotIpv4 ? dotStrippedHost : ep.host;
        String formattedHost = effectiveHost.indexOf(':') >= 0
                ? NetHelper.formatUriHost(effectiveHost)
                : effectiveHost;
        StringBuilder sb = new StringBuilder(originalTrimmed.length() + 16);
        sb.append(ep.scheme).append("://").append(ep.userInfo).append(formattedHost);
        int portToEmit = needsDefaultTcpUdpPort ? ep.effectivePort : ep.explicitPort;
        if (portToEmit > 0) {
            sb.append(':').append(portToEmit);
        }
        if ("ws".equals(ep.scheme) || "wss".equals(ep.scheme)
                || "http".equals(ep.scheme) || "https".equals(ep.scheme)) {
            sb.append(ep.suffix);
        }
        return sb.toString();
    }

    @NonNull
    public static String compilePipeJson(@NonNull EasyTierConfig config, boolean relayOnlyOnce) {
        return compile(config, relayOnlyOnce).pipeConfigJson;
    }

    /**
     * Zero-DNS anti-routing-loop predicate rejecting loopback, unspecified, link-local, multicast,
     * NAT64-embedded loopback, trailing-dot self/loopback aliases, WHATWG octal/hex IPv4 aliases,
     * VSP/1 synthetic overlay ({@code fd56:5350:0100::/48}, {@code 198.19.254.0/24}), and
     * local-NIC self-listen endpoints (including schemeless {@code host[:port]} entries promoted
     * onto {@code udp://...:11010}).
     */
    public static boolean isForbiddenLoopbackOrSelfEndpoint(
            @Nullable String peerUri,
            int localListenPort,
            @Nullable String selfHostname
    ) {
        String normSelf = selfHostname != null
                ? NetHelper.stripTrailingDots(selfHostname.trim().toLowerCase(Locale.ROOT))
                : "";
        return isForbiddenLoopbackOrSelfEndpoint(
                peerUri,
                localListenPort,
                normSelf,
                collectLocalInterfaceIpKeys(null)
        );
    }

    private static boolean isForbiddenLoopbackOrSelfEndpoint(
            @Nullable String peerUri,
            int localListenPort,
            @NonNull String normalizedSelfHostname,
            @NonNull Set<String> localIpKeys
    ) {
        if (peerUri == null || peerUri.trim().isEmpty()) {
            return true;
        }
        ParsedEndpoint ep = parseEndpointUri(peerUri);
        return ep == null || isForbiddenParsedEndpoint(ep, localListenPort, normalizedSelfHostname, localIpKeys);
    }

    private static boolean isForbiddenParsedEndpoint(
            @NonNull ParsedEndpoint ep,
            int localListenPort,
            @NonNull String normalizedSelfHostname,
            @NonNull Set<String> localIpKeys
    ) {
        String host = ep.host;
        if (host.isEmpty()
                || NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(host)
                || VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint(host)) {
            return true;
        }
        String hostNoDots = NetHelper.stripTrailingDots(host);
        if (localListenPort > 0 && ep.effectivePort == localListenPort) {
            if (!normalizedSelfHostname.isEmpty() && hostNoDots.equals(normalizedSelfHostname)) {
                return true;
            }
            String canonicalIpKey = NetHelper.canonicalizeIpLiteralKey(hostNoDots);
            if (canonicalIpKey != null && localIpKeys.contains(canonicalIpKey)) {
                return true;
            }
        }
        return false;
    }

    @Nullable
    private static ParsedEndpoint parseEndpointUri(@NonNull String rawUri) {
        String s = EasyTierInputNormalizer.stripInvisibleAndFullWidth(rawUri).trim();
        if (s.isEmpty() || containsAsciiControlOrWhitespace(s)) {
            return null;
        }
        String scheme = null;
        String rest = s;
        int schemeSep = s.indexOf("://");
        if (schemeSep >= 0) {
            if (schemeSep == 0 || !isValidRfc3986Scheme(s, schemeSep)) {
                return null;
            }
            scheme = s.substring(0, schemeSep).toLowerCase(Locale.ROOT);
            rest = s.substring(schemeSep + 3);
        }
        if (rest.isEmpty()) {
            return null;
        }

        if ("txt".equals(scheme) || "srv".equals(scheme)) {
            int end = rest.length();
            while (end > 0 && rest.charAt(end - 1) == '/') {
                end--;
            }
            String domain = rest.substring(0, end);
            if (domain.isEmpty() || domain.indexOf('/') >= 0
                    || domain.indexOf('?') >= 0 || domain.indexOf('#') >= 0
                    || domain.indexOf('@') >= 0 || hasEmptyZoneId(domain)) {
                return null;
            }
            final String unbracketed;
            final boolean wasBracketed;
            if (domain.startsWith("[")) {
                if (!domain.endsWith("]") || domain.length() <= 2) {
                    return null;
                }
                wasBracketed = true;
                unbracketed = domain.substring(1, domain.length() - 1);
            } else if (domain.indexOf('[') >= 0 || domain.indexOf(']') >= 0) {
                return null;
            } else {
                wasBracketed = false;
                unbracketed = domain;
            }
            if (hasNonIpv6ZoneId(unbracketed)) {
                return null;
            }
            String cleanHost = NetHelper.stripBracketsAndZone(unbracketed);
            if ((wasBracketed && (cleanHost == null || cleanHost.indexOf(':') < 0))
                    || !isStructurallyValidCleanHost(cleanHost)) {
                return null;
            }
            boolean unbracketedV6 = !wasBracketed && cleanHost.indexOf(':') >= 0;
            return new ParsedEndpoint(
                    scheme, cleanHost.toLowerCase(Locale.ROOT), -1, 0, "", "", unbracketedV6);
        }

        int authEnd = findAuthorityEnd(rest);
        String authority = rest.substring(0, authEnd);
        String suffix = rest.substring(authEnd);
        if (authority.isEmpty()) {
            return null;
        }

        int atIdx = authority.lastIndexOf('@');
        String userInfo = atIdx >= 0 ? authority.substring(0, atIdx + 1) : "";
        String hostPort = atIdx >= 0 ? authority.substring(atIdx + 1) : authority;
        if (hostPort.isEmpty() || hasEmptyZoneId(hostPort)
                || (!hostPort.startsWith("[") && (hostPort.indexOf('[') >= 0 || hostPort.indexOf(']') >= 0))) {
            return null;
        }

        String extractedHost = EasyTierInputNormalizer.extractEndpointHost(hostPort);
        if (extractedHost == null || extractedHost.isEmpty()
                || hasEmptyZoneId(extractedHost) || hasNonIpv6ZoneId(extractedHost)) {
            return null;
        }
        String cleanHost = NetHelper.stripBracketsAndZone(extractedHost);
        if ((hostPort.startsWith("[") && (cleanHost == null || cleanHost.indexOf(':') < 0))
                || !isStructurallyValidCleanHost(cleanHost)) {
            return null;
        }

        int explicitPort = EasyTierInputNormalizer.extractEndpointPort(hostPort);
        int effectivePort = explicitPort;
        if (effectivePort <= 0) {
            effectivePort = defaultPipePortForScheme(
                    scheme != null ? scheme : EasyTierConfig.DEFAULT_PROTOCOL);
        }
        boolean unbracketedIpv6 = !hostPort.startsWith("[") && cleanHost.indexOf(':') >= 0;
        return new ParsedEndpoint(
                scheme,
                cleanHost.toLowerCase(Locale.ROOT),
                explicitPort,
                effectivePort,
                userInfo,
                suffix,
                unbracketedIpv6
        );
    }

    private static boolean containsAsciiControlOrWhitespace(@NonNull String s) {
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c <= ' ' || c == 0x7F || Character.isWhitespace(c)) {
                return true;
            }
        }
        return false;
    }

    private static boolean hasEmptyZoneId(@NonNull String hostOrHostPort) {
        int pct = hostOrHostPort.indexOf('%');
        if (pct < 0) {
            return false;
        }
        if (pct == 0 || pct + 1 >= hostOrHostPort.length()) {
            return true;
        }
        char next = hostOrHostPort.charAt(pct + 1);
        return next == ']' || next == ':' || next <= ' ';
    }

    private static boolean hasNonIpv6ZoneId(@NonNull String extractedUnbracketedHost) {
        int pct = extractedUnbracketedHost.indexOf('%');
        if (pct < 0) {
            return false;
        }
        int colon = extractedUnbracketedHost.indexOf(':');
        return colon < 0 || colon > pct;
    }

    private static boolean isStructurallyValidCleanHost(@Nullable String cleanHost) {
        if (cleanHost == null || cleanHost.isEmpty()
                || cleanHost.indexOf('[') >= 0 || cleanHost.indexOf(']') >= 0) {
            return false;
        }
        if (cleanHost.indexOf(':') >= 0) {
            return NetHelper.parseIpv6To16Bytes(cleanHost) != null;
        }
        return !cleanHost.startsWith(".") && !cleanHost.contains("..");
    }

    private static boolean isValidRfc3986Scheme(@NonNull String s, int end) {
        char first = s.charAt(0);
        if (!((first >= 'A' && first <= 'Z') || (first >= 'a' && first <= 'z'))) {
            return false;
        }
        for (int i = 1; i < end; i++) {
            char c = s.charAt(i);
            boolean ok = (c >= 'A' && c <= 'Z')
                    || (c >= 'a' && c <= 'z')
                    || (c >= '0' && c <= '9')
                    || c == '+' || c == '-' || c == '.';
            if (!ok) {
                return false;
            }
        }
        return true;
    }

    private static int findAuthorityEnd(@NonNull String rest) {
        for (int i = 0; i < rest.length(); i++) {
            char c = rest.charAt(i);
            if (c == '/' || c == '?' || c == '#') {
                return i;
            }
        }
        return rest.length();
    }

    @NonNull
    private static Set<String> collectLocalInterfaceIpKeys(@Nullable Set<String> extraIps) {
        Set<String> out = new HashSet<>();
        if (extraIps != null) {
            for (String ip : extraIps) {
                String key = NetHelper.canonicalizeIpLiteralKey(ip);
                if (key != null) {
                    out.add(key);
                }
            }
        }
        try {
            Enumeration<NetworkInterface> nics = NetworkInterface.getNetworkInterfaces();
            while (nics != null && nics.hasMoreElements()) {
                NetworkInterface nic = nics.nextElement();
                Enumeration<InetAddress> addrs = nic.getInetAddresses();
                while (addrs.hasMoreElements()) {
                    InetAddress addr = addrs.nextElement();
                    String key = NetHelper.canonicalizeIpLiteralKey(addr.getHostAddress());
                    if (key != null) {
                        out.add(key);
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return out;
    }
}
