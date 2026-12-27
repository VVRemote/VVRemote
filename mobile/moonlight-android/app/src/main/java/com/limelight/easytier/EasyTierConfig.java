package com.limelight.easytier;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.diagnostics.LogSanitizer;
import com.limelight.nvstream.StreamPortProfile;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Strongly typed Single Source of Truth (SSOT) configuration and operational timing policy for the
 * embedded EasyTier v2.7.2 Route A+ zero-TUN capability pipe.
 *
 * <h3>Zero-TUN Capability Pipe &amp; Clash/Mihomo Fake-IP Coexistence</h3>
 * <ul>
 *     <li><b>Zero {@code VpnService} / Zero {@code tun0}</b>: Android permits only one active
 *         {@code VpnService} per user profile. By running EasyTier as an in-process raw-frame
 *         capability pipe ({@code startPeerPipeJson}) with zero virtual NIC, zero {@code smoltcp},
 *         and zero {@code kcp_proxy} double encryption, VV Remote coexists seamlessly with system-wide
 *         Clash / Mihomo / Sing-box Fake-IP TUN proxies ({@code 198.18.0.0/15}).</li>
 *     <li><b>Centralized Policy Constants</b>: All default scheme ports, reconcile timeouts,
 *         post-stream one-shot relay revert grace windows, peer discovery cooldowns, and
 *         LAN-over-overlay priority grace windows live here so {@link EasyTierController},
 *         {@link EasyTierInputNormalizer}, {@link EasyTierTomlBuilder}, and {@link EasyTierPollHelper}
 *         share a single declarative policy table.</li>
 * </ul>
 */
public final class EasyTierConfig {
    public static final String PREFS_NAME = "easytier_config";
    public static final String INSTANCE_NAME = "vvremote-easytier";
    public static final int DEFAULT_PEER_PORT_TCP_UDP = 11010;
    public static final int DEFAULT_PEER_PORT_WG = 11011;
    public static final int DEFAULT_PEER_PORT_QUIC = 11012;
    public static final int DEFAULT_PEER_PORT_WS_HTTP = 80;
    public static final int DEFAULT_PEER_PORT_WSS_HTTPS = 443;
    public static final String DEFAULT_PUBLIC_SERVER = com.limelight.BuildConfig.VV_MESH_SEED;
    private static final String DEFAULT_TCP_SERVER = deriveTcpVariant(DEFAULT_PUBLIC_SERVER);
    private static final String OFFICIAL_SEED_HOST = extractServerHost(DEFAULT_PUBLIC_SERVER);
    private static final String OLD_PUBLIC_SERVER = "tcp://public.easytier.cn:11010";
    static final String KEY_SEED_VERSION = "et_vv_seed_version";
    public static final String DEFAULT_PROTOCOL = "udp";

    // ---- Centralized EasyTier Lifecycle, Reconcile & Discovery Timing Policy ----
    public static final long STREAM_END_RELOAD_GRACE_MS = 2_200L;
    public static final long PRE_STREAM_RELOAD_TIMEOUT_MS = 3_500L;
    public static final long STARTUP_HEALTH_SETTLE_MS = 2_500L;
    public static final long BLOCKING_RECONCILE_TIMEOUT_MS = 3_000L;
    public static final long DIAGNOSTIC_SNAPSHOT_TIMEOUT_MS = 1_500L;
    public static final long SNAPSHOT_COALESCE_TTL_MS = 250L;
    public static final long PEER_PROBE_RETRY_COOLDOWN_MS = 15_000L;
    public static final long PEER_PROBE_SUCCESS_COOLDOWN_MS = 120_000L;
    public static final long MIN_AUTO_DISCOVERY_INTERVAL_MS = 8_000L;
    public static final long OFF_SUBNET_LAN_GRACE_MS = 220L;
    public static final long SAME_SUBNET_LAN_GRACE_MS = 600L;

    public static final int MIN_USER_LISTEN_PORT = 1024;
    public static final int MAX_USER_LISTEN_PORT = 65534;

    // ---- SharedPreferences Keys ----
    public static final String KEY_ENABLED = "et_enabled";
    public static final String KEY_INSTANCE_ID = "et_instance_id";
    public static final String KEY_NETWORK_NAME = "et_network_name";
    public static final String KEY_NETWORK_SECRET = "et_network_secret";
    public static final String KEY_HOSTNAME = "et_hostname";
    public static final String KEY_USE_PUBLIC_SERVER = "et_use_public_server";
    public static final String KEY_PUBLIC_SERVER_URL = "et_public_server_url";
    public static final String KEY_PEER_URLS = "et_peer_urls";
    public static final String KEY_LISTEN_PORT = "et_listen_port";
    public static final String KEY_ENABLE_IPV6 = "et_enable_ipv6";
    public static final String KEY_NEED_P2P = "et_need_p2p";
    public static final String KEY_SYM_HOLE_PUNCHING = "et_sym_hole_punching";
    public static final String KEY_LATENCY_FIRST = "et_latency_first";
    public static final String KEY_STRICT_P2P_ONLY = "et_strict_p2p_only";
    public static final String KEY_AUTO_DISCOVER_PEERS = "et_auto_discover_peers";
    public static final String KEY_TRANSPORT_POLICY = "et_transport_policy";
    public static final String KEY_SERVER_RELAY_RULES = "et_server_relay_rules";

    public static final int POLICY_AUTO = 0;
    public static final int POLICY_STRICT_P2P = 1;
    public static final int POLICY_FORCE_RELAY = 2;

    private static final class ConfigSnapshot {
        final long revision;
        final SharedPreferences sourcePrefs;
        final EasyTierConfig config;

        ConfigSnapshot(long revision, SharedPreferences sourcePrefs, EasyTierConfig config) {
            this.revision = revision;
            this.sourcePrefs = sourcePrefs;
            this.config = config;
        }
    }

    private static final Object CACHE_LOCK = new Object();
    private static final AtomicLong CACHE_REVISION = new AtomicLong(1L);
    private static volatile ConfigSnapshot sCachedSnapshot = null;
    private static SharedPreferences sRegisteredPrefs = null;
    private static volatile String sLastSanitizerSecret = null;

    private static final SharedPreferences.OnSharedPreferenceChangeListener PREF_CHANGE_LISTENER =
            (sharedPreferences, key) -> invalidateCache();

    /** Invalidates the in-memory revisioned snapshot cache when any EasyTier preference changes. */
    public static void invalidateCache() {
        CACHE_REVISION.incrementAndGet();
        sCachedSnapshot = null;
    }

    public final boolean enabled;
    public final String instanceName;
    public final String instanceId;
    public final String networkName;
    public final String networkSecret;
    public final String hostname;
    public final boolean usePublicServer;
    public final String publicServerUrl;
    public final List<String> peerUrls;
    public final int listenPort;
    public final boolean enableIpv6;
    public final boolean enableUpnp;
    public final boolean needP2p;
    public final boolean symHolePunching;
    public final boolean latencyFirst;
    public final boolean strictP2pOnly;
    public final boolean autoDiscoverPeers;
    public final int transportPolicy;
    public final Map<String, Boolean> serverRelayRules;

    public EasyTierConfig(
            boolean enabled,
            String instanceName,
            String instanceId,
            String networkName,
            String networkSecret,
            String hostname,
            boolean usePublicServer,
            String publicServerUrl,
            List<String> peerUrls,
            int listenPort,
            boolean enableIpv6,
            boolean enableUpnp,
            boolean needP2p,
            boolean symHolePunching,
            boolean latencyFirst,
            boolean strictP2pOnly,
            boolean autoDiscoverPeers
    ) {
        this(
                enabled,
                instanceName,
                instanceId,
                networkName,
                networkSecret,
                hostname,
                usePublicServer,
                publicServerUrl,
                EasyTierInputNormalizer.normalizePeerCollection(peerUrls, DEFAULT_PROTOCOL),
                listenPort,
                enableIpv6,
                enableUpnp,
                needP2p,
                symHolePunching,
                latencyFirst,
                strictP2pOnly,
                autoDiscoverPeers,
                strictP2pOnly ? POLICY_STRICT_P2P : POLICY_AUTO,
                Collections.emptyMap(),
                true
        );
    }

    private EasyTierConfig(
            boolean enabled,
            String instanceName,
            String instanceId,
            String networkName,
            String networkSecret,
            String hostname,
            boolean usePublicServer,
            String publicServerUrl,
            @NonNull List<String> normalizedPeerUrls,
            int listenPort,
            boolean enableIpv6,
            boolean enableUpnp,
            boolean needP2p,
            boolean symHolePunching,
            boolean latencyFirst,
            boolean strictP2pOnly,
            boolean autoDiscoverPeers,
            int transportPolicy,
            @NonNull Map<String, Boolean> serverRelayRules,
            boolean preNormalizedPeers
    ) {
        this.enabled = enabled;
        this.instanceName = nonEmptyOrDefault(instanceName, INSTANCE_NAME);
        this.instanceId = normalizeUuidOrGenerate(instanceId);
        this.networkName = cleanTrim(networkName);
        this.networkSecret = trimPreservingSecretSymbols(networkSecret);
        String cleanedHost = cleanTrim(hostname);
        this.hostname = cleanedHost.isEmpty()
                ? defaultDeviceHostname()
                : EasyTierInputNormalizer.sanitizeHostname(cleanedHost, defaultDeviceHostname());
        this.usePublicServer = usePublicServer;
        this.publicServerUrl = EasyTierInputNormalizer.normalizePublicServerUri(publicServerUrl);
        this.peerUrls = Collections.unmodifiableList(preNormalizedPeers
                ? new ArrayList<>(normalizedPeerUrls)
                : EasyTierInputNormalizer.normalizePeerCollection(normalizedPeerUrls, DEFAULT_PROTOCOL));
        this.listenPort = sanitizeListenPort(listenPort);
        this.enableIpv6 = enableIpv6;
        this.enableUpnp = enableUpnp;
        this.needP2p = needP2p;
        this.symHolePunching = symHolePunching;
        this.latencyFirst = latencyFirst;
        this.strictP2pOnly = strictP2pOnly;
        this.autoDiscoverPeers = autoDiscoverPeers;
        this.transportPolicy = (transportPolicy >= POLICY_AUTO && transportPolicy <= POLICY_FORCE_RELAY)
                ? transportPolicy
                : (strictP2pOnly ? POLICY_STRICT_P2P : POLICY_AUTO);
        this.serverRelayRules = Collections.unmodifiableMap(new LinkedHashMap<>(serverRelayRules));
    }

    private static String deriveTcpVariant(@Nullable String seed) {
        if (seed == null) return "";
        int idx = seed.indexOf("://");
        return "tcp://" + (idx >= 0 ? seed.substring(idx + 3) : seed);
    }

    @NonNull
    private static String extractServerHost(@Nullable String rawUri) {
        if (rawUri == null) return "";
        String s = cleanTrim(rawUri);
        while (s.endsWith("/")) s = s.substring(0, s.length() - 1);
        int schemeIdx = s.indexOf("://");
        String authority = schemeIdx >= 0 ? s.substring(schemeIdx + 3) : s;
        int slash = authority.length();
        for (int i = 0; i < authority.length(); i++) {
            char c = authority.charAt(i);
            if (c == '/' || c == '?' || c == '#') {
                slash = i;
                break;
            }
        }
        authority = authority.substring(0, slash);
        int at = authority.lastIndexOf('@');
        if (at >= 0) authority = authority.substring(at + 1);
        String host;
        if (authority.startsWith("[")) {
            int close = authority.indexOf(']');
            host = close > 1 ? authority.substring(1, close) : authority;
        } else {
            int colon = authority.lastIndexOf(':');
            host = colon > 0 ? authority.substring(0, colon) : authority;
        }
        while (host.endsWith(".")) host = host.substring(0, host.length() - 1);
        return host.toLowerCase(java.util.Locale.ROOT);
    }

    // Per-server eligibility is independent of the currently selected transport policy.
    public static boolean isOfficialServer(@Nullable String uri) {
        if (uri == null) return false;
        String host = extractServerHost(uri);
        if (!OFFICIAL_SEED_HOST.isEmpty() && OFFICIAL_SEED_HOST.equals(host)) {
            return true;
        }
        String address = uri.trim().replace(".:11010", ":11010");
        return DEFAULT_PUBLIC_SERVER.equalsIgnoreCase(address) || DEFAULT_TCP_SERVER.equalsIgnoreCase(address);
    }

    public boolean hasRelayServer() {
        for (String server : resolvedPeerUrls()) {
            if (isRelayAllowedForServer(server)) return true;
        }
        return false;
    }

    public boolean isRelayAllowedForServer(@Nullable String serverUri) {
        if (serverUri == null || serverUri.isEmpty()) {
            return false;
        }
        if (isOfficialServer(serverUri)) return false;
        List<String> norm = EasyTierInputNormalizer.normalizePeerUriList(serverUri, DEFAULT_PROTOCOL);
        if (!norm.isEmpty()) {
            String canonical = norm.get(0);
            if (isOfficialServer(canonical)) return false;
            Boolean explicit = serverRelayRules.get(serverUri);
            if (explicit != null) return explicit;
            Boolean normExplicit = serverRelayRules.get(canonical);
            if (normExplicit != null) return normExplicit;
            for (Map.Entry<String, Boolean> entry : serverRelayRules.entrySet()) {
                if (canonical.equalsIgnoreCase(entry.getKey())) {
                    return Boolean.TRUE.equals(entry.getValue());
                }
            }
        }
        return serverRelayRules.isEmpty() && resolvedPeerUrls().contains(serverUri);
    }

    @NonNull
    public static String serializeServerRelayRules(@NonNull Map<String, Boolean> rules) {
        StringBuilder sb = new StringBuilder();
        for (Map.Entry<String, Boolean> entry : rules.entrySet()) {
            if (entry.getKey() == null || entry.getKey().isEmpty()) {
                continue;
            }
            if (sb.length() > 0) {
                sb.append('\n');
            }
            sb.append(entry.getKey()).append('\t').append(Boolean.TRUE.equals(entry.getValue()) ? '1' : '0');
        }
        return sb.toString();
    }

    @NonNull
    public static Map<String, Boolean> parseServerRelayRules(@Nullable String serialized) {
        Map<String, Boolean> out = new LinkedHashMap<>();
        if (serialized == null || serialized.trim().isEmpty()) {
            return out;
        }
        for (String line : serialized.split("\\r?\\n")) {
            int tab = line.lastIndexOf('\t');
            if (tab > 0 && tab < line.length() - 1) {
                String uri = line.substring(0, tab).trim();
                boolean allow = "1".equals(line.substring(tab + 1).trim());
                if (!uri.isEmpty()) {
                    out.put(uri, allow);
                }
            }
        }
        return out;
    }

    /** Returns the baseline Route A+ defaults (ephemeral port {@code 0}, IPv6 + P2P + latency-first on). */
    @NonNull
    public static EasyTierConfig defaults() {
        return new EasyTierConfig(
                false,
                INSTANCE_NAME,
                UUID.randomUUID().toString(),
                "",
                "",
                defaultDeviceHostname(),
                true,
                DEFAULT_PUBLIC_SERVER,
                Collections.emptyList(),
                0,
                true,
                false,
                true,
                true,
                true,
                false,
                true,
                POLICY_AUTO,
                Collections.emptyMap(),
                true
        );
    }

    /**
     * Lock-free fast-path reader backed by an atomic revisioned {@link SharedPreferences} snapshot,
     * registering {@code networkSecret} with {@link LogSanitizer} whenever the secret rotates.
     */
    @NonNull
    public static EasyTierConfig read(@NonNull Context context) {
        Context appCtx = context.getApplicationContext() != null ? context.getApplicationContext() : context;
        SharedPreferences prefs = appCtx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        ensurePrefsBoundAndInstanceIdInitialized(prefs);

        long rev = CACHE_REVISION.get();
        ConfigSnapshot cached = sCachedSnapshot;
        if (cached != null && cached.revision == rev && cached.sourcePrefs == prefs) {
            return cached.config;
        }

        synchronized (CACHE_LOCK) {
            ensurePrefsBoundAndInstanceIdInitialized(prefs);
            rev = CACHE_REVISION.get();
            cached = sCachedSnapshot;
            if (cached != null && cached.revision == rev && cached.sourcePrefs == prefs) {
                return cached.config;
            }
            EasyTierConfig loaded = loadFromPreferencesUnchecked(prefs);
            syncActiveSecretIfChanged(loaded.networkSecret);
            sCachedSnapshot = new ConfigSnapshot(rev, prefs, loaded);
            return loaded;
        }
    }

    private static void ensurePrefsBoundAndInstanceIdInitialized(@NonNull SharedPreferences prefs) {
        if (sRegisteredPrefs == prefs) {
            return;
        }
        synchronized (CACHE_LOCK) {
            if (sRegisteredPrefs != prefs) {
                if (sRegisteredPrefs != null) {
                    try {
                        sRegisteredPrefs.unregisterOnSharedPreferenceChangeListener(PREF_CHANGE_LISTENER);
                    } catch (Throwable ignored) {
                    }
                }
                sRegisteredPrefs = prefs;
                sCachedSnapshot = null;
                CACHE_REVISION.incrementAndGet();

                String rawId = prefs.getString(KEY_INSTANCE_ID, null);
                String normalizedId = normalizeUuidOrGenerate(rawId);
                if (!normalizedId.equals(rawId)) {
                    prefs.edit().putString(KEY_INSTANCE_ID, normalizedId).apply();
                }
                prefs.registerOnSharedPreferenceChangeListener(PREF_CHANGE_LISTENER);
            }
        }
    }

    private static void syncActiveSecretIfChanged(@Nullable String secret) {
        String clean = secret == null ? "" : secret;
        if (!Objects.equals(sLastSanitizerSecret, clean)) {
            sLastSanitizerSecret = clean;
            LogSanitizer.replaceActiveSecret(clean);
        }
    }

    @NonNull
    private static EasyTierConfig loadFromPreferencesUnchecked(@NonNull SharedPreferences prefs) {
        String rawId = prefs.getString(KEY_INSTANCE_ID, null);
        String instanceId = normalizeUuidOrGenerate(rawId);
        if (!instanceId.equals(rawId)) {
            prefs.edit().putString(KEY_INSTANCE_ID, instanceId).apply();
        }
        List<String> normalizedPeers = EasyTierInputNormalizer.normalizePeerUriList(
                prefs.getString(KEY_PEER_URLS, ""), DEFAULT_PROTOCOL);

        boolean usePublic = prefs.getBoolean(KEY_USE_PUBLIC_SERVER, true);
        String publicServer = prefs.getString(KEY_PUBLIC_SERVER_URL, DEFAULT_PUBLIC_SERVER);
        if (prefs.getInt(KEY_SEED_VERSION, 0) < 2) {
            SharedPreferences.Editor migrate = prefs.edit().putInt(KEY_SEED_VERSION, 2);
            // 1.0.2 put the first custom address in the public server slot.
            // Keep it and its relay rule. Explicit opt-outs and invitations own their list.
            if (usePublic) {
                Set<String> custom = new LinkedHashSet<>();
                String first = EasyTierInputNormalizer.normalizePublicServerUri(publicServer);
                if (!isOfficialServer(first) && !(normalizedPeers.isEmpty() && OLD_PUBLIC_SERVER.equals(first))) {
                    custom.add(first);
                }
                for (String url : normalizedPeers) if (!isOfficialServer(url)) custom.add(url);
                normalizedPeers = new ArrayList<>(custom);
                publicServer = DEFAULT_PUBLIC_SERVER;
                migrate.putString(KEY_PUBLIC_SERVER_URL, publicServer)
                        .putString(KEY_PEER_URLS, android.text.TextUtils.join("\n", normalizedPeers));
            }
            migrate.apply();
        }
        boolean strictP2p = prefs.getBoolean(KEY_STRICT_P2P_ONLY, false);
        int defaultPolicy = strictP2p ? POLICY_STRICT_P2P : POLICY_AUTO;
        int savedPolicy = prefs.getInt(KEY_TRANSPORT_POLICY, defaultPolicy);
        if (strictP2p && savedPolicy == POLICY_AUTO) {
            savedPolicy = POLICY_STRICT_P2P;
        }
        Map<String, Boolean> relayRules = parseServerRelayRules(prefs.getString(KEY_SERVER_RELAY_RULES, ""));
        return new EasyTierConfig(
                prefs.getBoolean(KEY_ENABLED, false),
                INSTANCE_NAME,
                instanceId,
                prefs.getString(KEY_NETWORK_NAME, ""),
                prefs.getString(KEY_NETWORK_SECRET, ""),
                nonEmptyOrDefault(prefs.getString(KEY_HOSTNAME, ""), defaultDeviceHostname()),
                usePublic,
                publicServer,
                normalizedPeers,
                prefs.getInt(KEY_LISTEN_PORT, 0),
                prefs.getBoolean(KEY_ENABLE_IPV6, true),
                false,
                prefs.getBoolean(KEY_NEED_P2P, true),
                prefs.getBoolean(KEY_SYM_HOLE_PUNCHING, true),
                prefs.getBoolean(KEY_LATENCY_FIRST, true),
                strictP2p || savedPolicy == POLICY_STRICT_P2P,
                prefs.getBoolean(KEY_AUTO_DISCOVER_PEERS, true),
                savedPolicy,
                relayRules,
                true
        );
    }

    /** Returns {@code true} iff EasyTier is enabled by the user and has a non-empty mesh network name. */
    public boolean isReadyToStart() {
        return enabled && !networkName.isEmpty();
    }

    /** Computes the 16-byte-aligned RTP payload ceiling ({@code 1312 B}) for legacy {@code NvConnection} over EasyTier. */
    public int optimalStreamPacketSize() {
        return StreamPortProfile.optimalEasyTierPacketSize(0, 400, true);
    }

    /** Deduplicates the optional public rendezvous server URI and user-configured bootstrap peer URIs. */
    @NonNull
    public List<String> resolvedPeerUrls() {
        Set<String> urls = new LinkedHashSet<>();
        if (usePublicServer && !publicServerUrl.isEmpty()) {
            urls.add(publicServerUrl);
        }
        for (String url : peerUrls) {
            if (!url.isEmpty()) {
                urls.add(url);
            }
        }
        return new ArrayList<>(urls);
    }

    private static String normalizeUuidOrGenerate(String candidate) {
        String cleaned = cleanTrim(candidate);
        if (!cleaned.isEmpty()) {
            try {
                return UUID.fromString(cleaned).toString();
            } catch (IllegalArgumentException ignored) {
            }
        }
        return UUID.randomUUID().toString();
    }

    @NonNull
    public static String defaultDeviceHostname() {
        try {
            String model = Build.MODEL;
            if (model != null && !model.trim().isEmpty()) {
                return EasyTierInputNormalizer.sanitizeHostname(model.trim(), "vvremote-android");
            }
        } catch (Throwable ignored) {
        }
        return "vvremote-android";
    }

    private static String cleanTrim(String value) {
        return EasyTierInputNormalizer.stripInvisibleAndFullWidth(value).trim();
    }

    private static String trimPreservingSecretSymbols(String value) {
        if (value == null) {
            return "";
        }
        return value.replace("\uFEFF", "").trim();
    }

    private static String nonEmptyOrDefault(String value, String fallback) {
        String trimmed = cleanTrim(value);
        return trimmed.isEmpty() ? fallback : trimmed;
    }

    private static int sanitizeListenPort(int port) {
        return (port >= MIN_USER_LISTEN_PORT && port <= MAX_USER_LISTEN_PORT) ? port : 0;
    }
}
