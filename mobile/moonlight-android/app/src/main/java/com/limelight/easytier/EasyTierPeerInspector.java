package com.limelight.easytier;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.google.gson.JsonPrimitive;
import com.limelight.utils.NetHelper;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Null-safe JSON inspector parsing {@link com.easytier.jni.EasyTierJNI#collectNetworkInfos()}
 * snapshots from the EasyTier Route A+ zero-TUN capability pipe into immutable
 * {@link NetworkSnapshot} and {@link PeerSnapshot} records.
 *
 * <p>Handles both flat and {@code {"map": {...}}} prost-serialized schemas, decodes 4-word
 * protobuf {@code default_conn_id} UUIDs via {@link JsonNullSafe#decodeProtoUuid(JsonElement)},
 * filters out {@code PublicServer} rendezvous relays from discoverable host candidates, and
 * distinguishes direct P2P ({@code cost <= 1} with live tunnel connection stats) from multi-hop
 * relay routes.</p>
 */
public final class EasyTierPeerInspector {
    private EasyTierPeerInspector() {
    }

    public enum InstancePresence {
        RUNNING,
        STOPPED_WITH_RECORD,
        ABSENT
    }

    /** Immutable telemetry snapshot of a single remote peer reachable over the EasyTier mesh. */
    public static final class PeerSnapshot {
        public final String hostname;
        public final String virtualIpv4;
        public final boolean directP2p;
        public final double latencyMs;
        public final int cost;
        public final String tunnelProto;
        public final double lossRatePct;
        public final String underlayLanIpv4;

        public PeerSnapshot(String hostname, String virtualIpv4, boolean directP2p, double latencyMs, int cost) {
            this(hostname, virtualIpv4, directP2p, latencyMs, cost, "", 0.0, "");
        }

        public PeerSnapshot(
                String hostname,
                String virtualIpv4,
                boolean directP2p,
                double latencyMs,
                int cost,
                @Nullable String tunnelProto,
                double lossRatePct
        ) {
            this(hostname, virtualIpv4, directP2p, latencyMs, cost, tunnelProto, lossRatePct, "");
        }

        public PeerSnapshot(
                String hostname,
                String virtualIpv4,
                boolean directP2p,
                double latencyMs,
                int cost,
                @Nullable String tunnelProto,
                double lossRatePct,
                @Nullable String underlayLanIpv4
        ) {
            this.hostname = hostname == null ? "" : hostname;
            this.virtualIpv4 = virtualIpv4 == null ? "" : virtualIpv4;
            this.directP2p = directP2p;
            this.latencyMs = latencyMs;
            this.cost = cost;
            this.tunnelProto = tunnelProto == null ? "" : tunnelProto;
            this.lossRatePct = Math.max(0.0, lossRatePct);
            this.underlayLanIpv4 = underlayLanIpv4 == null ? "" : underlayLanIpv4.trim();
        }
    }

    /** Immutable point-in-time snapshot of the embedded EasyTier capability-pipe instance. */
    public static final class NetworkSnapshot {
        public final boolean running;
        public final boolean bootstrapConnected;
        public final boolean routeSyncPending;
        public final boolean routeSyncStalled;
        public final boolean routeRetryManaged;
        public final double bootstrapRttMs;
        public final Map<String,Long> serverRttUs;
        public final InstancePresence presence;
        public final String localVirtualIpv4;
        public final List<PeerSnapshot> peers;
        public final String errorMsg;
        public final String stunNatType;

        public NetworkSnapshot(
                boolean running,
                String localVirtualIpv4,
                List<PeerSnapshot> peers,
                String errorMsg
        ) {
            this(running,
                    running,
                    running ? InstancePresence.RUNNING : InstancePresence.ABSENT,
                    localVirtualIpv4,
                    peers,
                    errorMsg,
                    "");
        }

        public NetworkSnapshot(
                boolean running,
                String localVirtualIpv4,
                List<PeerSnapshot> peers,
                @Nullable String errorMsg,
                @Nullable String stunNatType
        ) {
            this(running,
                    running,
                    running ? InstancePresence.RUNNING : InstancePresence.ABSENT,
                    localVirtualIpv4,
                    peers,
                    errorMsg,
                    stunNatType);
        }

        public NetworkSnapshot(
                boolean running,
                @NonNull InstancePresence presence,
                String localVirtualIpv4,
                List<PeerSnapshot> peers,
                @Nullable String errorMsg,
                @Nullable String stunNatType
        ) {
            this(running, running, presence, localVirtualIpv4, peers, errorMsg, stunNatType);
        }

        public NetworkSnapshot(
                boolean running,
                boolean bootstrapConnected,
                @NonNull InstancePresence presence,
                String localVirtualIpv4,
                List<PeerSnapshot> peers,
                @Nullable String errorMsg,
                @Nullable String stunNatType
        ) {
            this(running, bootstrapConnected, presence, localVirtualIpv4, peers, errorMsg, stunNatType,
                    false, false, false, -1.0, null);
        }

        private NetworkSnapshot(boolean running, boolean bootstrapConnected,
                                @NonNull InstancePresence presence, String localVirtualIpv4,
                                List<PeerSnapshot> peers, @Nullable String errorMsg, @Nullable String stunNatType,
                                boolean routeSyncPending, boolean routeSyncStalled,
                                boolean routeRetryManaged, double bootstrapRttMs, JsonObject links) {
            Map<String,Long> status = new HashMap<>();
            if (links != null) for (Map.Entry<String,JsonElement> item : links.entrySet()) {
                if (item.getValue().isJsonPrimitive() && item.getValue().getAsJsonPrimitive().isNumber())
                    status.put(item.getKey(),item.getValue().getAsLong());
            }
            serverRttUs = Collections.unmodifiableMap(status);
            this.running = running;
            this.bootstrapConnected = bootstrapConnected;
            this.routeSyncPending = running && bootstrapConnected && routeSyncPending
                    && (peers == null || peers.isEmpty());
            this.routeSyncStalled = this.routeSyncPending && routeSyncStalled;
            this.routeRetryManaged = this.routeSyncPending && routeRetryManaged;
            this.bootstrapRttMs = running && bootstrapConnected && bootstrapRttMs > 0 ? bootstrapRttMs : -1.0;
            this.presence = presence;
            this.localVirtualIpv4 = localVirtualIpv4 == null ? "" : localVirtualIpv4;
            this.peers = peers == null
                    ? Collections.emptyList()
                    : Collections.unmodifiableList(peers);
            String sanitizedErr = EasyTierLogBridge.sanitizeNullableError(errorMsg);
            this.errorMsg = sanitizedErr == null ? "" : sanitizedErr;
            this.stunNatType = stunNatType == null ? "" : stunNatType;
        }

        public int routeCost(@Nullable String ip) {
            for (PeerSnapshot peer : peers) if (peer.virtualIpv4.equals(ip)) return peer.cost;
            return 0;
        }

        /** Returns deduplicated unicast peer virtual IPv4 addresses excluding this local node's own VIP. */
        @NonNull
        public List<String> discoverablePeerVirtualIps() {
            Set<String> ips = new LinkedHashSet<>();
            String cleanLocal = EasyTierLoopbackRegistry.normalizeIpv4Literal(localVirtualIpv4);
            for (PeerSnapshot peer : peers) {
                String clean = EasyTierLoopbackRegistry.normalizeIpv4Literal(peer.virtualIpv4);
                if (clean != null && !clean.equals(cleanLocal)) {
                    ips.add(clean);
                }
            }
            return new ArrayList<>(ips);
        }
    }

    private static final class DirectPeerMetrics {
        final double latencyMs;
        final double lossRatePct;
        final String tunnelType;

        DirectPeerMetrics(double latencyMs, double lossRatePct, String tunnelType) {
            this.latencyMs = latencyMs;
            this.lossRatePct = lossRatePct;
            this.tunnelType = tunnelType;
        }
    }

    /** Parses raw {@code collectNetworkInfos()} JSON for {@code targetInstanceName} without throwing on malformed input. */
    @NonNull
    public static NetworkSnapshot parse(@Nullable String jsonText, @NonNull String targetInstanceName) {
        if (jsonText == null || jsonText.trim().isEmpty()) {
            return new NetworkSnapshot(false, InstancePresence.ABSENT, "", Collections.emptyList(), "", "");
        }
        try {
            JsonElement parsedRoot = JsonParser.parseString(jsonText);
            if (parsedRoot == null || !parsedRoot.isJsonObject()) {
                return new NetworkSnapshot(false, InstancePresence.ABSENT, "", Collections.emptyList(), "", "");
            }
            JsonObject root = parsedRoot.getAsJsonObject();
            JsonObject nestedMap = JsonNullSafe.optObject(root, "map");
            JsonObject mapObj = nestedMap != null ? nestedMap : root;

            JsonObject instanceObj = selectInstanceObject(mapObj, targetInstanceName);
            if (instanceObj == null) {
                return new NetworkSnapshot(false, InstancePresence.ABSENT, "", Collections.emptyList(), "", "");
            }

            boolean running = JsonNullSafe.optBoolean(instanceObj, "running", true);
            boolean bootstrapConnected = JsonNullSafe.optBoolean(instanceObj, "bootstrap_connected", true);
            String errorMsg = JsonNullSafe.optNullableString(instanceObj, "error_msg");
            JsonObject myNodeInfo = JsonNullSafe.optObject(instanceObj, "my_node_info");
            String localIp = decodeIpv4Field(JsonNullSafe.optElement(instanceObj, "local_virtual_ipv4"));
            if (localIp.isEmpty()) {
                localIp = extractIpv4Inet(myNodeInfo);
            }
            String natType = JsonNullSafe.optCleanString(instanceObj, "stun_nat_type", "");
            if (natType.isEmpty()) {
                natType = extractNatType(myNodeInfo);
            }

            JsonArray reachableArr = JsonNullSafe.optArray(instanceObj, "reachable_peers");
            if (reachableArr != null) {
                List<PeerSnapshot> rawPipePeers = extractRawPipePeers(reachableArr);
                InstancePresence presence = running
                        ? InstancePresence.RUNNING
                        : InstancePresence.STOPPED_WITH_RECORD;
                return new NetworkSnapshot(
                        running, bootstrapConnected, presence, localIp, rawPipePeers, errorMsg, natType,
                        JsonNullSafe.optBoolean(instanceObj, "route_sync_pending", false),
                        JsonNullSafe.optBoolean(instanceObj, "route_sync_stalled", false),
                        JsonNullSafe.optBoolean(instanceObj, "route_retry_managed", false),
                        JsonNullSafe.optNonNegativeDouble(instanceObj, "bootstrap_rtt_us", 0.0) / 1000.0,
                        instanceObj.has("server_rtt_us") && instanceObj.get("server_rtt_us").isJsonObject()
                                ? instanceObj.getAsJsonObject("server_rtt_us") : null);
            }

            JsonArray peersArr = JsonNullSafe.optArray(instanceObj, "peers");
            JsonArray pairsArr = JsonNullSafe.optArray(instanceObj, "peer_route_pairs");
            boolean peersFieldPresent = (peersArr != null) || (pairsArr != null);

            Map<Long, DirectPeerMetrics> directPeers = new HashMap<>();
            collectDirectPeers(peersArr, directPeers);
            if (pairsArr != null) {
                for (int i = 0; i < pairsArr.size(); i++) {
                    JsonElement el = pairsArr.get(i);
                    if (el != null && el.isJsonObject()) {
                        JsonObject pairObj = el.getAsJsonObject();
                        JsonObject peerObj = JsonNullSafe.optObject(pairObj, "peer");
                        if (peerObj != null) {
                            ingestSinglePeerObject(peerObj, directPeers);
                        }
                    }
                }
            }

            JsonArray routesArr = JsonNullSafe.optArray(instanceObj, "routes");
            if ((routesArr == null || routesArr.size() == 0) && pairsArr != null) {
                JsonArray synthesizedRoutes = new JsonArray();
                for (int i = 0; i < pairsArr.size(); i++) {
                    JsonElement el = pairsArr.get(i);
                    if (el != null && el.isJsonObject()) {
                        JsonObject routeObj = JsonNullSafe.optObject(el.getAsJsonObject(), "route");
                        if (routeObj != null) {
                            synthesizedRoutes.add(routeObj);
                        }
                    }
                }
                routesArr = synthesizedRoutes;
            }

            List<PeerSnapshot> peers = extractRoutePeers(routesArr, directPeers, peersFieldPresent);
            InstancePresence presence = running
                    ? InstancePresence.RUNNING
                    : InstancePresence.STOPPED_WITH_RECORD;
            return new NetworkSnapshot(running, bootstrapConnected, presence, localIp, peers, errorMsg, natType);
        } catch (Exception e) {
            return new NetworkSnapshot(false, InstancePresence.ABSENT, "", Collections.emptyList(), e.getMessage(), "");
        }
    }

    @Nullable
    private static JsonObject selectInstanceObject(JsonObject mapObj, String targetInstanceName) {
        if (isInstanceInfoLike(mapObj)) {
            return mapObj;
        }
        JsonObject exact = JsonNullSafe.optObject(mapObj, targetInstanceName);
        if (exact != null) {
            return exact;
        }
        for (Map.Entry<String, JsonElement> entry : mapObj.entrySet()) {
            JsonElement val = entry.getValue();
            if (val != null && val.isJsonObject()) {
                JsonObject candidate = val.getAsJsonObject();
                if (isInstanceInfoLike(candidate)) {
                    return candidate;
                }
            }
        }
        return null;
    }

    private static boolean isInstanceInfoLike(JsonObject obj) {
        return obj.has("reachable_peers")
                || obj.has("routes")
                || obj.has("peer_route_pairs")
                || obj.has("my_node_info")
                || obj.has("running");
    }

    @NonNull
    private static List<PeerSnapshot> extractRawPipePeers(@NonNull JsonArray reachablePeers) {
        List<PeerSnapshot> list = new ArrayList<>(reachablePeers.size());
        for (int i = 0; i < reachablePeers.size(); i++) {
            JsonElement el = reachablePeers.get(i);
            if (el == null || !el.isJsonObject()) {
                continue;
            }
            JsonObject peer = el.getAsJsonObject();
            String hostname = JsonNullSafe.optCleanString(peer, "hostname", "");
            if (hostname.startsWith("PublicServer")) {
                continue;
            }
            long peerId = JsonNullSafe.optUnsigned32(peer, "peer_id", 0L);
            String ipv4 = decodeIpv4Field(JsonNullSafe.optElement(peer, "virtual_ipv4"));
            if (ipv4.isEmpty() && peerId != 0L) {
                long mixed = (peerId ^ (peerId >>> 16)) & 0xFFFFL;
                long b2 = (mixed >>> 8) & 0xFFL;
                long b3 = Math.max(1L, Math.min(254L, mixed & 0xFFL));
                ipv4 = "10.144." + b2 + "." + b3;
            }
            if (ipv4.isEmpty()) {
                continue;
            }
            String linkKind = JsonNullSafe.optCleanString(peer, "link_kind", "");
            String routeKind = JsonNullSafe.optCleanString(peer, "route_kind", "");
            int rawCost = JsonNullSafe.optInt(peer, "cost", 0);
            boolean isDirect = routeKind.isEmpty()
                    ? "PunchedP2p".equalsIgnoreCase(linkKind) || rawCost == 1
                    : "Direct".equalsIgnoreCase(routeKind);
            boolean relayed = routeKind.isEmpty() ? rawCost > 1 || "MeteredRelay".equalsIgnoreCase(linkKind)
                    : "Relay".equalsIgnoreCase(routeKind);
            int cost = isDirect ? 1 : relayed ? Math.max(2, rawCost) : 0;
            double rttUs = JsonNullSafe.optNonNegativeDouble(peer, "rtt_us", -1.0);
            double latencyMs = rttUs > 0.0 ? (rttUs / 1000.0) : -1.0;
            String rawProto = JsonNullSafe.optCleanString(peer, "tunnel_proto", "");
            String proto = !rawProto.isEmpty() ? rawProto : (isDirect ? "p2p" : relayed ? "relay" : "");
            String underlayLan = JsonNullSafe.optCleanString(peer, "underlay_lan_ipv4", "");
            list.add(new PeerSnapshot(
                    hostname,
                    ipv4,
                    isDirect,
                    latencyMs,
                    cost,
                    proto,
                    0.0,
                    underlayLan));
        }
        return list;
    }

    private static void collectDirectPeers(
            @Nullable JsonArray peersArray,
            @NonNull Map<Long, DirectPeerMetrics> outMap
    ) {
        if (peersArray == null) {
            return;
        }
        for (int i = 0; i < peersArray.size(); i++) {
            JsonElement el = peersArray.get(i);
            if (el != null && el.isJsonObject()) {
                ingestSinglePeerObject(el.getAsJsonObject(), outMap);
            }
        }
    }

    private static void ingestSinglePeerObject(
            @NonNull JsonObject peer,
            @NonNull Map<Long, DirectPeerMetrics> outMap
    ) {
        long peerId = JsonNullSafe.optUnsigned32(peer, "peer_id", 0L);
        if (peerId == 0L) {
            return;
        }
        JsonArray conns = JsonNullSafe.optArray(peer, "conns");
        if (conns == null || conns.size() == 0) {
            return;
        }

        String preferredConnId = JsonNullSafe.decodeProtoUuid(JsonNullSafe.optElement(peer, "default_conn_id"));
        JsonObject selectedConn = null;
        double bestLatUs = Double.MAX_VALUE;

        for (int c = 0; c < conns.size(); c++) {
            JsonElement connEl = conns.get(c);
            if (connEl == null || !connEl.isJsonObject()) {
                continue;
            }
            JsonObject conn = connEl.getAsJsonObject();
            if (JsonNullSafe.optBoolean(conn, "is_closed", false)) {
                continue;
            }
            String connId = JsonNullSafe.decodeProtoUuid(JsonNullSafe.optElement(conn, "conn_id"));
            if (preferredConnId != null && preferredConnId.equals(connId)) {
                selectedConn = conn;
                break;
            }
            JsonObject stats = JsonNullSafe.optObject(conn, "stats");
            double latUs = JsonNullSafe.optNonNegativeDouble(stats, "latency_us", Double.MAX_VALUE);
            if (selectedConn == null || latUs < bestLatUs) {
                selectedConn = conn;
                bestLatUs = latUs;
            }
        }

        if (selectedConn != null) {
            JsonObject stats = JsonNullSafe.optObject(selectedConn, "stats");
            double latUs = JsonNullSafe.optNonNegativeDouble(stats, "latency_us", -1.0);
            double latencyMs = latUs > 0.0 ? (latUs / 1000.0) : -1.0;
            double lossRate = JsonNullSafe.optNonNegativeDouble(selectedConn, "loss_rate", 0.0);
            double lossPct = lossRate <= 1.0 ? (lossRate * 100.0) : lossRate;
            JsonObject tunnel = JsonNullSafe.optObject(selectedConn, "tunnel");
            String tunnelType = JsonNullSafe.optCleanString(tunnel, "tunnel_type", "");
            outMap.put(peerId, new DirectPeerMetrics(latencyMs, lossPct, tunnelType));
        }
    }

    private static List<PeerSnapshot> extractRoutePeers(
            @Nullable JsonArray routes,
            @NonNull Map<Long, DirectPeerMetrics> directPeers,
            boolean peersFieldPresent
    ) {
        if (routes == null) {
            return Collections.emptyList();
        }
        List<PeerSnapshot> list = new ArrayList<>();
        for (int i = 0; i < routes.size(); i++) {
            JsonElement el = routes.get(i);
            if (el == null || !el.isJsonObject()) {
                continue;
            }
            JsonObject route = el.getAsJsonObject();

            String hostname = JsonNullSafe.optCleanString(route, "hostname", "");
            if (hostname.startsWith("PublicServer")) {
                continue;
            }
            JsonObject featureFlag = JsonNullSafe.optObject(route, "feature_flag");
            if (featureFlag != null && JsonNullSafe.optBoolean(featureFlag, "is_public_server", false)) {
                continue;
            }

            String ipv4 = decodeIpv4Field(JsonNullSafe.optElement(route, "ipv4_addr"));
            if (ipv4.isEmpty()) {
                continue;
            }

            int hopCost = JsonNullSafe.optInt(route, "cost", 1);
            int latFirstCost = JsonNullSafe.optInt(route, "cost_latency_first", 0);
            int effectiveCost = latFirstCost > 0 ? latFirstCost : Math.max(1, hopCost);

            long peerId = JsonNullSafe.optUnsigned32(route, "peer_id", 0L);
            DirectPeerMetrics directMetrics = directPeers.get(peerId);
            boolean isDirect = effectiveCost <= 1 && (directMetrics != null || !peersFieldPresent);

            double latencyMs = -1.0;
            if (directMetrics != null && directMetrics.latencyMs >= 0.0) {
                latencyMs = directMetrics.latencyMs;
            }
            if (latencyMs < 0.0 && JsonNullSafe.optElement(route, "path_latency_latency_first") != null) {
                int plFirst = JsonNullSafe.optInt(route, "path_latency_latency_first", -1);
                if (plFirst > 0) {
                    latencyMs = plFirst;
                }
            }
            if (latencyMs < 0.0 && JsonNullSafe.optElement(route, "path_latency") != null) {
                int pl = JsonNullSafe.optInt(route, "path_latency", -1);
                if (pl > 0) {
                    latencyMs = pl;
                }
            }
            if (latencyMs < 0.0 && JsonNullSafe.optElement(route, "path_latency_us_first") != null) {
                double us = JsonNullSafe.optNonNegativeDouble(route, "path_latency_us_first", -1.0);
                if (us > 0.0) {
                    latencyMs = us / 1000.0;
                }
            }

            String proto = directMetrics != null ? directMetrics.tunnelType : "";
            double lossPct = directMetrics != null ? directMetrics.lossRatePct : 0.0;
            list.add(new PeerSnapshot(hostname, ipv4, isDirect, latencyMs, effectiveCost, proto, lossPct));
        }
        return list;
    }

    private static String extractIpv4Inet(@Nullable JsonObject myNodeInfo) {
        if (myNodeInfo == null) {
            return "";
        }
        return decodeIpv4Field(JsonNullSafe.optElement(myNodeInfo, "virtual_ipv4"));
    }

    private static String extractNatType(@Nullable JsonObject myNodeInfo) {
        if (myNodeInfo == null) {
            return "";
        }
        JsonObject stunInfo = JsonNullSafe.optObject(myNodeInfo, "stun_info");
        JsonElement rawEl = JsonNullSafe.optElement(stunInfo, "udp_nat_type");
        if (rawEl == null || !rawEl.isJsonPrimitive()) {
            return "";
        }
        JsonPrimitive prim = rawEl.getAsJsonPrimitive();
        if (prim.isString()) {
            return prim.getAsString().trim();
        }
        if (prim.isNumber()) {
            switch (prim.getAsInt()) {
                case 1: return "OpenInternet";
                case 2: return "NoPAT";
                case 3: return "FullCone";
                case 4: return "Restricted";
                case 5: return "PortRestricted";
                case 6: return "Symmetric";
                case 7: return "SymUdpFirewall";
                case 8: return "SymmetricEasyInc";
                case 9: return "SymmetricEasyDec";
                default: return "";
            }
        }
        return "";
    }

    @NonNull
    static String decodeIpv4Field(@Nullable JsonElement field) {
        if (field == null || field.isJsonNull()) {
            return "";
        }
        if (field.isJsonPrimitive() && field.getAsJsonPrimitive().isString()) {
            String clean = NetHelper.normalizeUnicastIpv4(field.getAsString());
            return clean != null ? clean : "";
        }
        if (field.isJsonObject()) {
            JsonObject obj = field.getAsJsonObject();
            JsonElement nestedAddress = JsonNullSafe.optElement(obj, "address");
            if (nestedAddress != null) {
                return decodeIpv4Field(nestedAddress);
            }
            if (JsonNullSafe.optElement(obj, "addr") != null) {
                long raw = JsonNullSafe.optUnsigned32(obj, "addr", 0L);
                if (!NetHelper.isUnicastIpv4Long(raw)) {
                    return "";
                }
                return NetHelper.formatIpv4FromLong(raw);
            }
        }
        return "";
    }
}
