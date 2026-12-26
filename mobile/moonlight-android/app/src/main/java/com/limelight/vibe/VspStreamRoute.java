package com.limelight.vibe;

import androidx.annotation.Nullable;

/** Snapshot of the destination selected by QUIC, including automatic path fallback. */
public final class VspStreamRoute {
    public static final int UNKNOWN = -2, DIRECT = 0, P2P = 1, RELAY = 2, RELAY_BLOCKED = 3;
    public final int kind;
    public final String endpoint;
    private final long received;

    private VspStreamRoute(int kind, String endpoint, long received) {
        this.kind = kind;
        this.endpoint = endpoint;
        this.received = received;
    }

    static boolean sameLanPeer(@Nullable VspStreamRoute before, @Nullable VspStreamRoute after) {
        return before != null && after != null && before.kind == DIRECT && after.kind == DIRECT
                && before.received > 0 && after.received >= before.received
                && before.endpoint.equals(after.endpoint)
                && VibeHostDiscoveryBridge.isStrictPhysicalLanHost(before.endpoint);
    }

    static boolean stillReceivingOnLan(@Nullable VspStreamRoute before, @Nullable VspStreamRoute after) {
        return sameLanPeer(before, after) && after.received > before.received;
    }

    static String describe(@Nullable VspStreamRoute route) {
        if (route == null) return "unknown";
        switch (route.kind) {
            case DIRECT: return VibeHostDiscoveryBridge.isStrictPhysicalLanHost(route.endpoint) ? "lan" : "direct";
            case P2P: return "p2p";
            case RELAY: return "relay";
            case RELAY_BLOCKED: return "relay-blocked";
            default: return "unknown";
        }
    }

    @Nullable public static VspStreamRoute read(long handle) {
        if (handle <= 0 || !VibeQuicNativeBridge.isNativeLoaded()) return null;
        return parse(VibeQuicNativeBridge.nativeActiveRoute(handle));
    }

    @Nullable static VspStreamRoute parse(@Nullable String raw) {
        if (raw == null) return null;
        int bar = raw.indexOf('|');
        if (bar < 1 || bar == raw.length() - 1) return null;
        try {
            int kind = Integer.parseInt(raw.substring(0, bar));
            if (kind != UNKNOWN && (kind < DIRECT || kind > RELAY_BLOCKED)) return null;
            int count = raw.indexOf('|', bar + 1);
            if (count == bar + 1) return null;
            String endpoint = raw.substring(bar + 1, count < 0 ? raw.length() : count);
            return new VspStreamRoute(kind, endpoint, count < 0 ? -1L : Long.parseLong(raw.substring(count + 1)));
        } catch (NumberFormatException ignored) { return null; }
    }
}
