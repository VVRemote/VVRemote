package com.limelight.easytier;

import android.os.SystemClock;
import com.limelight.StreamResume;
import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.vibe.files.VibeFileTransferManager;

import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.function.BooleanSupplier;
import java.util.function.Supplier;

/** Last resort for a connected bootstrap that still hasn't advertised any
 * route after the native connector has had time for its own socket retry. */
final class MeshRouteRecovery {
    private static final long[] WAITS_MS = {45_000L, 120_000L, 300_000L};
    private static final long MAX_SAMPLE_GAP_MS = 15_000L;
    private long since = -1, last = -1;
    private int attempts;
    private String localIp = "";

    boolean due(long now, EasyTierPeerInspector.NetworkSnapshot snap, boolean busy) {
        // Native recovery repairs the affected seed without changing the
        // node ID. Never run the whole-instance fallback on top of it.
        if (busy || snap == null || snap.routeRetryManaged || !snap.running || !snap.peers.isEmpty()
                || (snap.bootstrapConnected && !snap.routeSyncPending)) {
            since = last = -1;
            if (snap != null && (!snap.peers.isEmpty() || (snap.running && snap.bootstrapConnected
                    && !snap.routeSyncPending))) attempts = 0;
            return false;
        }
        // A brief transport reconnect may straddle a sample. Do not count
        // time spent asleep, or carry an old join's deadline into a new one.
        if (!snap.routeSyncPending) return false;
        if (last < 0 || now < last || now - last > MAX_SAMPLE_GAP_MS || !localIp.equals(snap.localVirtualIpv4)) {
            since = now;
            localIp = snap.localVirtualIpv4;
        }
        last = now;
        if (now - since < WAITS_MS[attempts]) return false;
        // A fallback-only transport may recover after a prolonged outage.
        attempts = Math.min(attempts + 1, WAITS_MS.length - 1);
        since = last = -1;
        return true;
    }

    private static boolean inUse(BooleanSupplier busy) {
        return busy.getAsBoolean() || StreamResume.blocksDiscovery() || VibeFileTransferManager.hasWork();
    }

    static ScheduledFuture<?> watch(ScheduledExecutorService worker, BooleanSupplier busy,
                                    Supplier<EasyTierPeerInspector.NetworkSnapshot> read, Runnable rejoin) {
        MeshRouteRecovery recovery = new MeshRouteRecovery();
        return worker.scheduleWithFixedDelay(() -> {
            try {
                boolean active = inUse(busy);
                if (!active && !com.limelight.utils.VibeUiLifecycle.hasVisibleActivity()) {
                    return;
                }
                EasyTierPeerInspector.NetworkSnapshot snapshot = active ? null : read.get();
                if (recovery.due(SystemClock.elapsedRealtime(), snapshot, active) && !inUse(busy)) {
                    LimeLog.info(LogSubsystem.EASYTIER, "ET_IDLE_ROUTE_REJOIN",
                            "No device routes after server reconnect; rejoining the idle mesh");
                    rejoin.run();
                }
            } catch (RuntimeException error) {
                LimeLog.warnRateLimited("mesh_recovery", LogSubsystem.EASYTIER, "ET_ROUTE_CHECK_ERR",
                        "Could not refresh mesh routing status", error);
            }
        }, 5, 5, TimeUnit.SECONDS);
    }
}
