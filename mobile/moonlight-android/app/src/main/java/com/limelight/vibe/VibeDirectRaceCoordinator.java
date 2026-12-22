package com.limelight.vibe;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.net.DatagramSocket;
import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CompletionService;
import java.util.concurrent.ExecutorCompletionService;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;

/**
 * Direct-First (Zero-Relay-By-Default) {@code NET_CAPABILITY_NOT_VPN} physical-NIC Happy-Eyeballs
 * racer and bounded {@link CachedDirectRouteHint} LRU store for VSP/1 v1.2 single-port ({@code 47999})
 * QUIC sessions. Relay endpoints ({@code cost >= 2}) are never probed at {@code t = 0 ms}; physical
 * non-VPN socket {@code fwmark} binding delegates to {@link VibePhysicalNicStunProber}; and
 * {@link #cancelActiveRaces()} aborts all in-flight STUN probe pools immediately on session close.
 */
public final class VibeDirectRaceCoordinator {

    private static final int MAX_ROUTE_CACHE_ENTRIES = 32;

    public enum CandidateTier {
        TIER_0_CACHED_DIRECT,
        TIER_1_LAN_OR_PUBLIC_IPV6,
        TIER_2_GATEWAY_MAPPED_WAN
    }

    /** Pluggable direct-endpoint STUN prober returning {@code >= 0} RTT (µs) on success or {@code < 0} on failure. */
    public interface DirectCandidateProber {
        long probeRttUs(@NonNull String endpoint, @Nullable PhysicalNicSnapshot nic, int timeoutMs);

        default long probeRttUs(@NonNull String ep, @Nullable PhysicalNicSnapshot nic, int ms, @Nullable String srvHex) { return probeRttUs(ep, nic, ms); }
    }

    public static final class PhysicalNicSnapshot {
        @Nullable public final Network network;
        public final long hintedNetworkHandle;
        public final int physicalIfIndex;
        public final boolean cellularOrMetered;
        public final boolean vpnActiveOnSystem;
        @NonNull public final String networkSignature;

        public PhysicalNicSnapshot(@Nullable Network network, long hintedNetworkHandle,
                int physicalIfIndex, boolean cellularOrMetered, @NonNull String networkSignature) {
            this(network, hintedNetworkHandle, physicalIfIndex, cellularOrMetered, false, networkSignature);
        }

        public PhysicalNicSnapshot(@Nullable Network network, long hintedNetworkHandle,
                int physicalIfIndex, boolean cellularOrMetered, boolean vpnActiveOnSystem,
                @NonNull String networkSignature) {
            this.network = network;
            this.hintedNetworkHandle = hintedNetworkHandle;
            this.physicalIfIndex = physicalIfIndex;
            this.cellularOrMetered = cellularOrMetered;
            this.vpnActiveOnSystem = vpnActiveOnSystem;
            this.networkSignature = networkSignature;
        }
    }

    public static final class DirectCandidate {
        @NonNull public final String endpoint;
        @NonNull public final CandidateTier tier;
        public final long staggerDelayMs;

        public DirectCandidate(@NonNull String endpoint, @NonNull CandidateTier tier, long staggerDelayMs) {
            this.endpoint = endpoint;
            this.tier = tier;
            this.staggerDelayMs = Math.max(0L, staggerDelayMs);
        }
    }

    public static final class CachedDirectRouteHint {
        @NonNull public final String winningEndpoint;
        @NonNull public final CandidateTier winningTier;
        public final long measuredRttUs;
        public final long updatedAtMs;

        public CachedDirectRouteHint(@NonNull String winningEndpoint, @NonNull CandidateTier winningTier,
                long measuredRttUs, long updatedAtMs) {
            this.winningEndpoint = winningEndpoint;
            this.winningTier = winningTier;
            this.measuredRttUs = measuredRttUs;
            this.updatedAtMs = updatedAtMs;
        }
    }

    public static final class DirectRaceResult {
        public final boolean directWon;
        @NonNull public final String winningEndpoint;
        @Nullable public final CandidateTier winningTier;
        public final long winningRttUs;
        public final long hintedPhysicalNetworkHandle;

        private DirectRaceResult(boolean directWon, @NonNull String winningEndpoint,
                @Nullable CandidateTier winningTier, long winningRttUs, long hintedPhysicalNetworkHandle) {
            this.directWon = directWon;
            this.winningEndpoint = winningEndpoint;
            this.winningTier = winningTier;
            this.winningRttUs = winningRttUs;
            this.hintedPhysicalNetworkHandle = hintedPhysicalNetworkHandle;
        }

        @NonNull
        public static DirectRaceResult winner(@NonNull String endpoint, @NonNull CandidateTier tier,
                long rttUs, long hintedHandle) {
            return new DirectRaceResult(true, endpoint, tier, Math.max(0L, rttUs), hintedHandle);
        }

        @NonNull
        public static DirectRaceResult allDirectFailed(long hintedHandle) {
            return new DirectRaceResult(false, "", null, -1L, hintedHandle);
        }
    }

    @Nullable private final Context appContext;
    private final Object cacheLock = new Object();
    private final Set<ExecutorService> activeRacePools = Collections.synchronizedSet(new HashSet<>(4));
    private volatile boolean cancelled = false;
    private final Map<String, CachedDirectRouteHint> routeHintCache =
            new LinkedHashMap<String, CachedDirectRouteHint>(MAX_ROUTE_CACHE_ENTRIES + 4, 0.75f, true) {
                @Override
                protected boolean removeEldestEntry(Map.Entry<String, CachedDirectRouteHint> eldest) {
                    return size() > MAX_ROUTE_CACHE_ENTRIES;
                }
            };
    @NonNull private volatile DirectCandidateProber candidateProber = VibePhysicalNicStunProber.DEFAULT_PROBER;

    public VibeDirectRaceCoordinator(@Nullable Context context) {
        this.appContext = context != null ? context.getApplicationContext() : null;
    }

    public void setCandidateProberForTest(@NonNull DirectCandidateProber prober) { this.candidateProber = prober; }

    /** Immediately interrupts and shuts down all in-flight STUN probe executor pools on session teardown. */
    public void cancelActiveRaces() {
        cancelled = true;
        List<ExecutorService> snapshot;
        synchronized (activeRacePools) {
            snapshot = new ArrayList<>(activeRacePools);
            activeRacePools.clear();
        }
        for (ExecutorService pool : snapshot) pool.shutdownNow();
    }

    @Nullable
    public PhysicalNicSnapshot discoverActivePhysicalNonVpnNetwork() {
        if (appContext == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return null;
        ConnectivityManager cm = (ConnectivityManager) appContext.getSystemService(Context.CONNECTIVITY_SERVICE);
        return cm != null ? discoverActivePhysicalNonVpnNetwork(cm) : null;
    }

    @Nullable
    public static PhysicalNicSnapshot discoverActivePhysicalNonVpnNetwork(@NonNull ConnectivityManager cm) { return VibePhysicalNicStunProber.discoverActivePhysicalNonVpnNetwork(cm); }

    public static boolean bindPhysicalNonVpnSocket(@Nullable Network notVpnNetwork, @NonNull DatagramSocket socket) { return VibePhysicalNicStunProber.bindPhysicalNonVpnSocket(notVpnNetwork, socket); }

    @NonNull
    public static byte[] buildStunBindingRequest20B(@NonNull byte[] txId12) {
        return VibePhysicalNicStunProber.buildStunBindingRequest20B(txId12);
    }

    public static boolean isValidStunBindingSuccessResponse(
            @NonNull byte[] pkt, int len, @NonNull byte[] expectedTxId12) {
        return VibePhysicalNicStunProber.isValidStunBindingSuccessResponse(pkt, len, expectedTxId12);
    }

    @Nullable
    public static InetSocketAddress decodeStunMappedEndpoint(
            @NonNull byte[] pkt, int len, @NonNull byte[] expectedTxId12) {
        return VibePhysicalNicStunProber.decodeStunMappedEndpoint(pkt, len, expectedTxId12);
    }

    /** Builds deduplicated Tier 0 / Tier 1 / Tier 2 direct candidates with {@code 0 ms / 25 ms} stagger. */
    @NonNull
    public List<DirectCandidate> buildOrderedDirectCandidates(
            @NonNull String serverEd25519Hex, @NonNull String networkSignature,
            @Nullable List<String> lanOrPublicIpv6Hosts, @Nullable List<String> gatewayMappedWanHosts,
            int vspQuicPort
    ) {
        int port = vspQuicPort > 0 ? vspQuicPort : VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT;
        Set<String> seen = new LinkedHashSet<>();
        List<DirectCandidate> out = new ArrayList<>(6);
        long nextTierStaggerMs = 0L;

        CachedDirectRouteHint cached = lookupCachedDirectHint(serverEd25519Hex, networkSignature);
        if (cached != null && !VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint(cached.winningEndpoint)) {
            String ep = VibeNetworkPolicy.normalizeSocketEndpoint(cached.winningEndpoint, port);
            if (!ep.isEmpty() && seen.add(ep.toLowerCase(Locale.ROOT))) {
                out.add(new DirectCandidate(ep, CandidateTier.TIER_0_CACHED_DIRECT, 0L));
                nextTierStaggerMs += VibeProtocolConstants.HAPPY_EYEBALLS_STAGGER_MS;
            }
        }
        boolean addedTier1 = false;
        if (lanOrPublicIpv6Hosts != null) {
            for (String raw : lanOrPublicIpv6Hosts) {
                if (!VibeNetworkPolicy.isValidLanOrPublicIpv6DirectCandidate(raw)) continue;
                String ep = VibeNetworkPolicy.normalizeSocketEndpoint(raw, port);
                if (!ep.isEmpty() && seen.add(ep.toLowerCase(Locale.ROOT))) {
                    out.add(new DirectCandidate(ep, CandidateTier.TIER_1_LAN_OR_PUBLIC_IPV6, nextTierStaggerMs));
                    addedTier1 = true;
                }
            }
        }
        if (addedTier1) nextTierStaggerMs += VibeProtocolConstants.HAPPY_EYEBALLS_STAGGER_MS;
        if (gatewayMappedWanHosts != null) {
            for (String raw : gatewayMappedWanHosts) {
                if (!VibeNetworkPolicy.isValidWanDirectCandidate(raw)) continue;
                String ep = VibeNetworkPolicy.normalizeSocketEndpoint(raw, port);
                if (!ep.isEmpty() && seen.add(ep.toLowerCase(Locale.ROOT))) {
                    out.add(new DirectCandidate(ep, CandidateTier.TIER_2_GATEWAY_MAPPED_WAN, nextTierStaggerMs));
                }
            }
        }
        return Collections.unmodifiableList(out);
    }

    /** Races zero-relay direct candidates concurrently; first STUN {@code 0x0101} responder wins immediately. */
    @NonNull
    public DirectRaceResult raceDirectCandidates(
            @NonNull String serverEd25519Hex, @Nullable PhysicalNicSnapshot nicSnapshot,
            @Nullable List<String> lanOrPublicIpv6Hosts, @Nullable List<String> gatewayMappedWanHosts,
            int vspQuicPort, int perProbeTimeoutMs
    ) {
        long hintedHandle = nicSnapshot != null ? nicSnapshot.hintedNetworkHandle : 0L;
        if (cancelled || Thread.currentThread().isInterrupted()) return DirectRaceResult.allDirectFailed(hintedHandle);
        String netSig = nicSnapshot != null ? nicSnapshot.networkSignature : "default";
        List<DirectCandidate> candidates = buildOrderedDirectCandidates(
                serverEd25519Hex, netSig, lanOrPublicIpv6Hosts, gatewayMappedWanHosts, vspQuicPort);
        if (candidates.isEmpty()) return DirectRaceResult.allDirectFailed(hintedHandle);

        final int timeoutMs = VibeProtocolConstants.clampStunProbeTimeoutMs(perProbeTimeoutMs);
        final DirectCandidateProber prober = this.candidateProber;
        ExecutorService pool = Executors.newFixedThreadPool(Math.min(6, candidates.size()));
        activeRacePools.add(pool);
        CompletionService<DirectRaceResult> ecs = new ExecutorCompletionService<>(pool);
        List<Future<DirectRaceResult>> futures = new ArrayList<>(candidates.size());
        try {
            if (cancelled) return DirectRaceResult.allDirectFailed(hintedHandle);
            for (final DirectCandidate c : candidates) {
                futures.add(ecs.submit(() -> {
                    if (c.staggerDelayMs > 0L) Thread.sleep(c.staggerDelayMs);
                    if (cancelled || Thread.currentThread().isInterrupted()) return null;
                    long rttUs = prober.probeRttUs(c.endpoint, nicSnapshot, timeoutMs, serverEd25519Hex);
                    return (!cancelled && rttUs >= 0L)
                            ? DirectRaceResult.winner(c.endpoint, c.tier, rttUs, hintedHandle) : null;
                }));
            }
            long maxWaitMs = timeoutMs + (candidates.size() * VibeProtocolConstants.HAPPY_EYEBALLS_STAGGER_MS) + 60L;
            long deadlineNs = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(maxWaitMs);
            for (int i = 0; i < candidates.size() && !cancelled; i++) {
                long remNs = deadlineNs - System.nanoTime();
                if (remNs <= 0L) break;
                Future<DirectRaceResult> done = ecs.poll(remNs, TimeUnit.NANOSECONDS);
                if (done == null) break;
                DirectRaceResult res = done.get();
                if (!cancelled && res != null && res.directWon) {
                    recordWinningDirectHint(serverEd25519Hex, netSig, res.winningEndpoint, res.winningTier, res.winningRttUs);
                    return res;
                }
            }
        } catch (InterruptedException ie) {
            Thread.currentThread().interrupt();
        } catch (Throwable ignored) {
        } finally {
            for (Future<DirectRaceResult> f : futures) f.cancel(true);
            activeRacePools.remove(pool);
            pool.shutdownNow();
        }
        if (!cancelled) invalidateCachedDirectHint(serverEd25519Hex, netSig);
        return DirectRaceResult.allDirectFailed(hintedHandle);
    }

    @Nullable
    public CachedDirectRouteHint lookupCachedDirectHint(@NonNull String serverEd25519Hex, @NonNull String netSig) {
        synchronized (cacheLock) { return routeHintCache.get(cacheKey(serverEd25519Hex, netSig)); }
    }

    public void recordWinningDirectHint(@NonNull String serverEd25519Hex, @NonNull String netSig,
            @NonNull String endpoint, @NonNull CandidateTier tier, long rttUs) {
        if (endpoint.isEmpty() || !VibeEd25519IdentityManager.isValidHex64(serverEd25519Hex.trim())) return;
        synchronized (cacheLock) {
            routeHintCache.put(cacheKey(serverEd25519Hex, netSig),
                    new CachedDirectRouteHint(endpoint, tier, rttUs, System.currentTimeMillis()));
        }
    }

    public void invalidateCachedDirectHint(@NonNull String serverEd25519Hex, @NonNull String netSig) {
        synchronized (cacheLock) { routeHintCache.remove(cacheKey(serverEd25519Hex, netSig)); }
    }

    @NonNull
    private static String cacheKey(@NonNull String serverEd25519Hex, @NonNull String netSig) {
        return serverEd25519Hex.trim().toLowerCase(Locale.ROOT) + "|" + netSig.trim().toLowerCase(Locale.ROOT);
    }
}
