package com.limelight.easytier;

import androidx.annotation.Nullable;
import com.limelight.easytier.EasyTierPeerInspector.NetworkSnapshot;
import com.limelight.easytier.EasyTierPeerInspector.PeerSnapshot;

/** Deadline for a control-plane identity request. Does not change media relay permissions. */
public final class MeshProbePolicy {
    public static final int MAX_RELAY_MS = 2400;

    private MeshProbePolicy() {}

    public static boolean directOnly(EasyTierConfig config, boolean oneShotRelay) {
        if (!config.hasRelayServer()) return true;
        return !oneShotRelay && config.transportPolicy != EasyTierConfig.POLICY_FORCE_RELAY
                && (config.strictP2pOnly || config.transportPolicy == EasyTierConfig.POLICY_STRICT_P2P);
    }

    public static int timeoutMs(@Nullable NetworkSnapshot snapshot, String target) {
        if (snapshot != null && snapshot.running) {
            for (PeerSnapshot peer : snapshot.peers) {
                if (!peer.virtualIpv4.equals(target)) continue;
                if (peer.cost <= 1) break;
                // Route metrics can lag the first handshake. Allow two server legs
                // if the relay has not yet reported a useful end-to-end latency.
                double estimate = Math.max(peer.latencyMs, 2 * snapshot.bootstrapRttMs);
                return (int) Math.min(MAX_RELAY_MS, Math.max(1350, Math.ceil(2 * estimate + 250)));
            }
        }
        return 900;
    }
}
