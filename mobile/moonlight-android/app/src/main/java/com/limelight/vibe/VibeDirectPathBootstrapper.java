package com.limelight.vibe;

import android.content.Context;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.MeshProbePolicy;
import com.limelight.utils.NetHelper;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

/**
 * Decoupled Direct-First (Zero-Relay-By-Default) session-bootstrap and live-handover endpoint
 * resolver for {@link VibeSessionCoordinator}.
 *
 * <h3>Zero-Latency Single-LAN Fast-Path &amp; Bidirectional {@code Wi-Fi <-> 5G} Handover</h3>
 * <ul>
 *     <li><b>{@code 0 ms} Single-LAN Fast-Path</b>: When the initial target endpoint is already a
 *         non-tunnel direct LAN/IPv6/WAN endpoint and no competing direct candidate or distinct
 *         cached Tier-0 route hint exists, STUN probing is skipped ({@code 0 ms} delay).</li>
 *     <li><b>Direct-First Startup Promotion</b>: When launched against an EasyTier virtual-IP /
 *         loopback target (or multiple distinct direct candidates exist), races physical
 *         {@code NET_CAPABILITY_NOT_VPN} STUN candidates on the background bootstrap thread and
 *         promotes directly onto the winning physical endpoint ({@code 0} relay candidates).</li>
 *     <li><b>Bidirectional Handover Promotion &amp; Fallback</b>: On {@code 5G -> Wi-Fi} handover,
 *         re-probes direct candidates so the session upgrades back onto physical LAN/IPv6; on
 *         {@code Wi-Fi -> 5G} handover where private LAN probes fail, cleanly reverts to the
 *         baseline tunnel/fallback endpoint without stranding QUIC on a dead private LAN address.</li>
 * </ul>
 */
final class VibeDirectPathBootstrapper {
    private EasyTierController tunnel;
    private EasyTierController.StreamSessionHandle tunnelSession;
    private volatile boolean allowRelay;
    void rememberGrant(boolean allowed) { allowRelay = allowed; }
    boolean relayGranted() { return allowRelay; }
    private boolean closed;

    static boolean relayEligible(Context context) {
        EasyTierController et = EasyTierController.getInstance(context);
        return !MeshProbePolicy.directOnly(et.getConfig(), et.isRelayOnlyOnce());
    }

    String prepareLaunch(Context context, String endpoint, String catalog) {
        String host = VibeNetworkPolicy.extractBareHostFromEndpoint(endpoint);
        EasyTierController et = EasyTierController.getInstance(context);
        if (!et.isActiveManagedTunnelHost(host) && !host.startsWith("10.144.") && !host.startsWith("10.126.")) return catalog;
        if (tunnelSession == null) {
            boolean requested = et.getConfig().hasRelayServer() && (et.isRelayOnlyOnce() || useRelayTunnel(context, endpoint));
            EasyTierController.StreamSessionHandle token = et.onTunnelStreamStarted(host);
            synchronized (this) {
                if (closed || tunnelSession != null) {
                    et.onTunnelStreamEnded(token);
                    return catalog;
                }
                tunnel = et;
                tunnelSession = token;
                allowRelay |= requested;
            }
        }
        // Reconnect may reuse a coordinator after the user has switched to direct-only.
        if (!relayEligible(context)) allowRelay = false;
        if (!allowRelay && !catalog.contains("allowSingleSessionRelay")) return catalog;
        com.google.gson.JsonObject options = com.google.gson.JsonParser.parseString(catalog).getAsJsonObject();
        if (allowRelay) options.addProperty("allowSingleSessionRelay", true);
        else options.remove("allowSingleSessionRelay");
        return options.toString();
    }

    synchronized void close() {
        closed = true;
        if (tunnelSession != null) tunnel.onTunnelStreamEnded(tunnelSession);
        tunnelSession = null;
        tunnel = null;
    }

    void recoverDetachedTunnel() {
        EasyTierController et;
        EasyTierController.StreamSessionHandle token;
        synchronized (this) { et = tunnel; token = tunnelSession; }
        if (et != null) et.recoverDetachedTunnel(token);
    }

    @NonNull private volatile List<String> lanOrPublicIpv6Hints = Collections.emptyList();
    @NonNull private volatile List<String> gatewayMappedWanHints = Collections.emptyList();
    @NonNull private volatile String pinnedServerPubKeyHex = "";
    @NonNull private volatile String baselineFallbackEndpoint = "";
    @NonNull private volatile String meshEndpoint = "";

    void setMeshEndpoint(@Nullable String endpoint) {
        meshEndpoint = endpoint == null ? "" : VibeNetworkPolicy.normalizeSocketEndpoint(
                endpoint, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
    }

    long launch(VibeSessionCoordinator coord, String selected, String pin, int appId) {
        String fallback = baselineFallbackEndpoint;
        long h = tryEndpoint(coord, selected, pin, appId, false);
        // Only a transport failure may switch routes. Never retry an identity
        // rejection, a host disconnect, or a superseded launch.
        if (h == 0 && !fallback.isEmpty() && !fallback.equalsIgnoreCase(selected)
                && !coord.isClosed() && !Thread.currentThread().isInterrupted()) {
            h = tryEndpoint(coord, fallback, pin, appId, true);
        }
        return h;
    }

    private long tryEndpoint(VibeSessionCoordinator coord, String endpoint, String pin, int appId, boolean fallback) {
        long start = android.os.SystemClock.elapsedRealtime();
        long handle = coord.reconnectWithPinnedIdentity(endpoint, pin, appId);
        if (handle == 0 && !coord.isClosed()) {
            String path = endpoint.equalsIgnoreCase(meshEndpoint) || isTunnelOrLoopbackEndpoint(null, endpoint)
                    ? "mesh" : VibeHostDiscoveryBridge.isStrictPhysicalLanHost(endpoint) ? "lan" : "direct";
            LimeLog.warning("VSP launch failed before session bind, path=" + path + ", fallback=" + fallback
                    + ", elapsedMs=" + (android.os.SystemClock.elapsedRealtime() - start));
        }
        return handle;
    }

    void setDirectCandidateHints(
            @Nullable List<String> lanOrPublicIpv6Hosts,
            @Nullable List<String> gatewayMappedWanHosts
    ) {
        this.lanOrPublicIpv6Hints = sanitizeHintList(lanOrPublicIpv6Hosts);
        this.gatewayMappedWanHints = sanitizeHintList(gatewayMappedWanHosts);
    }

    @NonNull
    String resolveBootstrapEndpoint(
            @Nullable Context context,
            @NonNull VibeDirectRaceCoordinator racer,
            @NonNull String initialEndpoint,
            @NonNull String serverEd25519Hex,
            int vspQuicPort
    ) {
        this.pinnedServerPubKeyHex = serverEd25519Hex;
        String mesh = meshEndpoint;
        this.baselineFallbackEndpoint = mesh.isEmpty() ? initialEndpoint : mesh;
        if (useRelayTunnel(context, baselineFallbackEndpoint)) return baselineFallbackEndpoint;

        List<String> lanHints = this.lanOrPublicIpv6Hints;
        List<String> wanHints = this.gatewayMappedWanHints;
        VibeDirectRaceCoordinator.PhysicalNicSnapshot nic =
                racer.discoverActivePhysicalNonVpnNetwork();
        String netSig = nic != null ? nic.networkSignature : "default";
        List<VibeDirectRaceCoordinator.DirectCandidate> candidates =
                racer.buildOrderedDirectCandidates(
                        serverEd25519Hex, netSig, lanHints, wanHints, vspQuicPort);
        boolean initialIsTunnelOrLoopback = isTunnelOrLoopbackEndpoint(context, initialEndpoint);
        if (initialIsTunnelOrLoopback && candidates.isEmpty() && context != null) {
            String lan = findLanEndpoint(context, nic != null ? nic.network : null, serverEd25519Hex);
            if (!lan.isEmpty()) return lan;
        }
        if (candidates.isEmpty()) return initialEndpoint;
        if (!initialIsTunnelOrLoopback
                && mesh.isEmpty()
                && candidates.size() == 1
                && candidates.get(0).endpoint.equalsIgnoreCase(initialEndpoint)) {
            return initialEndpoint;
        }
        VibeDirectRaceCoordinator.DirectRaceResult res = racer.raceDirectCandidates(
                serverEd25519Hex,
                nic,
                lanHints,
                wanHints,
                vspQuicPort,
                VibeProtocolConstants.DIRECT_RACE_DEFAULT_PROBE_TIMEOUT_MS);
        return res.directWon ? res.winningEndpoint : baselineFallbackEndpoint;
    }

    @NonNull
    String resolveHandoverEndpoint(
            @NonNull Context context,
            @NonNull VibeDirectRaceCoordinator racer,
            @NonNull String currentEndpoint
    ) {
        return resolveHandoverEndpoint(context, racer, currentEndpoint, 0L);
    }

    @NonNull
    String resolveHandoverEndpoint(
            @NonNull Context context,
            @NonNull VibeDirectRaceCoordinator racer,
            @NonNull String currentEndpoint,
            long activeVspClientHandle
    ) {
        if (useRelayTunnel(context, baselineFallbackEndpoint)) return baselineFallbackEndpoint;
        String serverHex = this.pinnedServerPubKeyHex;
        List<String> lanHints = this.lanOrPublicIpv6Hints;
        List<String> wanHints = this.gatewayMappedWanHints;
        if (activeVspClientHandle > 0L) {
            VspStreamRoute live = VspStreamRoute.read(activeVspClientHandle);
            if (live != null && live.kind == VspStreamRoute.DIRECT
                    && !isTunnelOrLoopbackEndpoint(context, live.endpoint)) {
                if (VibeHostDiscoveryBridge.isStrictPhysicalLanHost(live.endpoint)) {
                    List<String> mergedLan = new ArrayList<>(lanHints.size() + 1);
                    mergedLan.add(live.endpoint);
                    mergedLan.addAll(lanHints);
                    lanHints = mergedLan;
                } else {
                    List<String> mergedWan = new ArrayList<>(wanHints.size() + 1);
                    mergedWan.add(live.endpoint);
                    mergedWan.addAll(wanHints);
                    wanHints = mergedWan;
                }
            }
        }
        if (serverHex.isEmpty()) return currentEndpoint;
        String fallback = this.baselineFallbackEndpoint;
        String portRef = !fallback.isEmpty() ? fallback : currentEndpoint;
        int vspPort = VibePhysicalNicStunProber.parseExplicitPortOrDefault(
                portRef, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        VibeDirectRaceCoordinator.PhysicalNicSnapshot nic =
                racer.discoverActivePhysicalNonVpnNetwork();
        android.net.Network lanScanNetwork =
                (nic != null && !nic.cellularOrMetered) ? nic.network : null;
        if (lanHints.isEmpty()) {
            String freshLan = findLanEndpoint(context, lanScanNetwork, serverHex);
            if (!freshLan.isEmpty()) {
                this.lanOrPublicIpv6Hints = Collections.singletonList(freshLan);
                return freshLan;
            }
        }
        VibeDirectRaceCoordinator.DirectRaceResult res = racer.raceDirectCandidates(
                serverHex,
                nic,
                lanHints,
                wanHints,
                vspPort,
                VibeProtocolConstants.DIRECT_RACE_DEFAULT_PROBE_TIMEOUT_MS);
        if (res.directWon) {
            return res.winningEndpoint;
        }
        String lan = findLanEndpoint(context, lanScanNetwork, serverHex);
        if (!lan.isEmpty()) {
            this.lanOrPublicIpv6Hints = Collections.singletonList(lan);
            return lan;
        }
        String dynMesh = resolveDynamicMeshEndpoint(context, serverHex, vspPort);
        if (!dynMesh.isEmpty()) {
            return dynMesh;
        }
        return !fallback.isEmpty() ? fallback : currentEndpoint;
    }

    @NonNull
    private String resolveDynamicMeshEndpoint(
            @Nullable Context context,
            @NonNull String serverHex,
            int vspPort
    ) {
        if (!this.meshEndpoint.isEmpty()) {
            return this.meshEndpoint;
        }
        if (context == null || serverHex.isEmpty()
                || android.os.Looper.myLooper() == android.os.Looper.getMainLooper()
                || !VibeQuicNativeBridge.isNativeLoaded()) {
            return "";
        }
        try {
            EasyTierController et = EasyTierController.getInstance(context);
            if (!et.getConfig().enabled) return "";
            List<String> peerIps = et.queryNetworkSnapshotForDiagnostics().discoverablePeerVirtualIps();
            for (String peerIp : peerIps) {
                if (peerIp == null || peerIp.isEmpty() || et.isLocalEasyTierVirtualIp(peerIp)) {
                    continue;
                }
                String candEp = VibeNetworkPolicy.formatSocketEndpoint(peerIp, vspPort);
                String probeRes = VibeQuicNativeBridge.probeHostEndpointIdentity(candEp, 0, 500);
                if (probeRes == null) continue;
                int barIdx = probeRes.indexOf('|');
                if (barIdx >= 0 && barIdx + 1 < probeRes.length()) {
                    String fp = probeRes.substring(barIdx + 1).trim();
                    if (serverHex.equalsIgnoreCase(fp)) {
                        this.meshEndpoint = candEp;
                        this.baselineFallbackEndpoint = candEp;
                        return candEp;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return "";
    }

    // Only re-discover on a network transition/stall, never on a UI timer.
    private static String findLanEndpoint(
            Context context, @Nullable android.net.Network network, String serverHex) {
        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) return "";
        try {
            // Bind directly to the newly validated physical Wi-Fi/Ethernet Network so a pending
            // cellular teardown or Fake-IP VPN TUN never misroutes the LAN discovery broadcast.
            for (com.limelight.nvstream.http.ComputerDetails found :
                    VibeHostDiscoveryBridge.discoverLanVspComputers(context, network, 240)) {
                if (found.localAddress != null && VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(found)
                        && serverHex.equalsIgnoreCase(VibeHostDiscoveryBridge.lookupKnownHostPubKey(found.uuid))) {
                    return VibeNetworkPolicy.resolveVspQuicEndpoint(found.localAddress.address, found.localAddress.port, null);
                }
            }
        } catch (RuntimeException ignored) { /* Keep the existing path if discovery is unavailable. */ }
        return "";
    }

    private static boolean useRelayTunnel(@Nullable Context context, String endpoint) {
        if (context == null || endpoint.isEmpty()) return false;
        String host = VibeNetworkPolicy.extractBareHostFromEndpoint(endpoint);
        EasyTierController et = EasyTierController.getInstance(context);
        if (!et.isActiveManagedTunnelHost(host) && !host.startsWith("10.144.") && !host.startsWith("10.126.")) {
            return false;
        }
        com.limelight.easytier.EasyTierConfig cfg = et.getConfig();
        return cfg.enabled && cfg.hasRelayServer() && !et.isRelayOnlyOnce()
                && cfg.transportPolicy == com.limelight.easytier.EasyTierConfig.POLICY_FORCE_RELAY;
    }

    private static boolean isTunnelOrLoopbackEndpoint(
            @Nullable Context context,
            @NonNull String endpoint
    ) {
        String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(endpoint);
        if (bare.startsWith("10.144.") || bare.startsWith("10.126.") || bare.isEmpty()
                || NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(bare)
                || VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint(bare)
                || VibeNetworkPolicy.isClashFakeIpTunCompatIpv4(bare)) {
            return true;
        }
        if (context != null) {
            try {
                EasyTierController et = EasyTierController.getInstance(context);
                return et.isActiveManagedTunnelHost(bare) || et.isLocalEasyTierVirtualIp(bare);
            } catch (Throwable ignored) {
            }
        }
        return false;
    }

    @NonNull
    private static List<String> sanitizeHintList(@Nullable List<String> rawList) {
        if (rawList == null || rawList.isEmpty()) {
            return Collections.emptyList();
        }
        Set<String> dedup = new LinkedHashSet<>(rawList.size());
        for (String item : rawList) {
            if (item != null) {
                String trimmed = item.trim();
                if (!trimmed.isEmpty()) {
                    dedup.add(trimmed);
                }
            }
        }
        return dedup.isEmpty()
                ? Collections.emptyList()
                : Collections.unmodifiableList(new ArrayList<>(dedup));
    }
}
