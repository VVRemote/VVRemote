package com.limelight.computers;

import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.MeshProbePolicy;
import com.limelight.easytier.EasyTierPeerInspector.NetworkSnapshot;
import com.limelight.easytier.EasyTierPeerInspector.PeerSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.ComputerDetails.MeshStage;
import android.os.SystemClock;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Objects;

/** Refresh visible route badges from the existing native peer table.
 * This is independent of discovery cooldowns and never opens a media session. */
final class ComputerMeshRoutes {
    private final List<PollingTuple> devices;
    private long epoch;
    private boolean queued;

    ComputerMeshRoutes(List<PollingTuple> devices) { this.devices = devices; }

    synchronized void invalidate() {
        ++epoch;
        queued = false;
    }

    void refresh(EasyTierController controller, ComputerManagerListener listener) {
        if (listener == null || !controller.getConfig().isReadyToStart()) return;
        final long request;
        synchronized (this) {
            if (queued) return;
            queued = true;
            request = epoch;
        }
        controller.queryNetworkSnapshotAsync(snapshot -> {
            List<ComputerDetails> changed = new ArrayList<>();
            synchronized (devices) {
                synchronized (ComputerMeshRoutes.this) {
                    if (request != epoch) return;
                    queued = false;
                }
                HashMap<String, Integer> cost = new HashMap<>();
                if (snapshot.running) {
                    for (PeerSnapshot peer : snapshot.peers) cost.put(peer.virtualIpv4, peer.cost);
                }
                boolean directOnly = MeshProbePolicy.directOnly(controller.getConfig(), controller.isRelayOnlyOnce());
                for (PollingTuple tuple : devices) {
                    ComputerDetails d = tuple.computer;
                    if (d.easyTierAddress == null) continue;
                    Integer current = cost.get(d.easyTierAddress.address);
                    if (apply(d, snapshot, current != null ? current : 0, tuple.awaitingDiscovery(
                            SystemClock.elapsedRealtime()), false, directOnly)) changed.add(d);
                }
            }
            for (ComputerDetails d : changed) listener.notifyComputerUpdated(d);
        });
    }

    static void probeFailed(PollingTuple tuple, EasyTierController controller, int initialCost) {
        ComputerDetails d = tuple.computer;
        NetworkSnapshot snapshot = controller.currentRoutes();
        if (d.easyTierAddress == null || !controller.getConfig().isReadyToStart()) {
            d.meshStage = MeshStage.NONE;
            d.meshRouteCost = 0;
            return;
        }
        int cost = snapshot != null ? snapshot.routeCost(d.easyTierAddress.address) : 0;
        apply(d, snapshot, cost, tuple.awaitingDiscovery(SystemClock.elapsedRealtime()),
                cost == initialCost, MeshProbePolicy.directOnly(controller.getConfig(), controller.isRelayOnlyOnce()));
    }

    static boolean apply(ComputerDetails d, NetworkSnapshot snapshot, int cost,
                         boolean discovering, boolean failedProbe) {
        return apply(d, snapshot, cost, discovering, failedProbe, false);
    }

    static boolean apply(ComputerDetails d, NetworkSnapshot snapshot, int cost,
                         boolean discovering, boolean failedProbe, boolean directOnly) {
        if (d.easyTierAddress == null) return false;
        if (d.state == ComputerDetails.State.ONLINE && !Objects.equals(d.activeAddress, d.easyTierAddress)) {
            return false; // A working physical route still wins.
        }
        MeshStage stage = MeshStage.NONE;
        if (cost > 1 && directOnly) {
            stage = MeshStage.DIRECT;
            if (d.state == ComputerDetails.State.ONLINE) d.state = ComputerDetails.State.UNKNOWN;
        } else if (d.state != ComputerDetails.State.ONLINE) {
            if (cost > 0) {
                if (discovering || (!failedProbe && (d.meshRouteCost != cost
                        || d.meshStage != MeshStage.NONE)))
                    stage = MeshStage.VERIFYING;
            } else if (snapshot != null && snapshot.running && !snapshot.bootstrapConnected) {
                stage = MeshStage.SERVER;
            } else if (snapshot != null && snapshot.routeSyncPending) {
                stage = snapshot.routeSyncStalled ? MeshStage.ROUTE_TIMEOUT : MeshStage.ROUTES;
            } else if (discovering) {
                stage = MeshStage.VERIFYING;
            }
        }
        if (d.meshRouteCost == cost && d.meshStage == stage) return false;
        d.meshRouteCost = cost;
        d.meshStage = stage;
        // Reachability and pairing still require a real response from this host.
        return true;
    }
}
