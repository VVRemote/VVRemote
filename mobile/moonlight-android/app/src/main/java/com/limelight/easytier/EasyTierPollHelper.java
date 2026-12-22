package com.limelight.easytier;

import android.os.SystemClock;

import androidx.annotation.NonNull;

import com.limelight.LimeLog;
import com.limelight.computers.ComputerManagerService;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.nvstream.http.ComputerDetails;

import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Rate-limited auto-discovery driver and LAN-over-overlay priority grace calculator bridging
 * {@link EasyTierController} peer snapshots into {@link ComputerManagerService}.
 *
 * <p>When a host is reachable simultaneously over physical Wi-Fi LAN and the EasyTier zero-TUN
 * capability pipe, {@link #localPriorityGraceMs(ComputerDetails)} grants physical LAN a bounded
 * head-start ({@value EasyTierConfig#SAME_SUBNET_LAN_GRACE_MS} ms on-subnet,
 * {@value EasyTierConfig#OFF_SUBNET_LAN_GRACE_MS} ms routed LAN) so direct LAN wins without
 * delaying remote WAN/5G fail-over when away from home.</p>
 */
public final class EasyTierPollHelper {
    public static final long OFF_SUBNET_LAN_GRACE_MS = EasyTierConfig.OFF_SUBNET_LAN_GRACE_MS;
    public static final long SAME_SUBNET_LAN_GRACE_MS = EasyTierConfig.SAME_SUBNET_LAN_GRACE_MS;
    private static final long MIN_DISCOVERY_INTERVAL_MS = EasyTierConfig.MIN_AUTO_DISCOVERY_INTERVAL_MS;

    private static final AtomicBoolean DISCOVERY_SCAN_ACTIVE = new AtomicBoolean(false);
    private static final AtomicInteger PENDING_PROBE_TASKS = new AtomicInteger(0);
    private static final AtomicLong LAST_DISCOVERY_MS = new AtomicLong(-MIN_DISCOVERY_INTERVAL_MS);
    private static final AtomicLong SETTLING_UNTIL_MS = new AtomicLong();
    private static final ExecutorService PROBE_POOL = Executors.newFixedThreadPool(2, r -> {
        Thread t = new Thread(r, "EasyTier-HostProbe");
        t.setDaemon(true);
        return t;
    });

    private EasyTierPollHelper() {
    }

    /**
     * Returns the bounded grace duration during which {@code ParallelComputerPoller} waits for a
     * physical LAN response after an EasyTier tunnel poll succeeds first.
     */
    public static long localPriorityGraceMs(@NonNull ComputerDetails details) {
        if (details.localAddress == null) {
            return 0L;
        }
        return EasyTierLoopbackRegistry.isIpv4OnActiveLocalSubnet(details.localAddress.address)
                ? SAME_SUBNET_LAN_GRACE_MS
                : OFF_SUBNET_LAN_GRACE_MS;
    }

    /** The first snapshot after startup or a network change often has no routes yet. */
    public static void refreshRoutesSoon() {
        SETTLING_UNTIL_MS.set(SystemClock.elapsedRealtime() + 12_000);
        LAST_DISCOVERY_MS.set(-MIN_DISCOVERY_INTERVAL_MS);
    }

    /** A fast local peer-table refresh does not bypass per-peer network probe cooldowns. */
    public static void triggerAutoDiscovery(@NonNull final ComputerManagerService service) {
        long now = SystemClock.elapsedRealtime();
        long interval = now < SETTLING_UNTIL_MS.get() ? 1000 : MIN_DISCOVERY_INTERVAL_MS;
        if (now - LAST_DISCOVERY_MS.get() < interval) {
            return;
        }
        if (PENDING_PROBE_TASKS.get() > 0 || !DISCOVERY_SCAN_ACTIVE.compareAndSet(false, true)) {
            return;
        }
        LAST_DISCOVERY_MS.set(now);

        final EasyTierController controller = EasyTierController.getInstance(service);
        try {
            controller.discoverPeersAsync(
                    (virtualIp, loopbackAddr) -> {
                        PENDING_PROBE_TASKS.incrementAndGet();
                        try {
                            PROBE_POOL.execute(() -> {
                                try {
                                    ComputerDetails candidate = new ComputerDetails();
                                    candidate.easyTierAddress =
                                            new ComputerDetails.AddressTuple(virtualIp, loopbackAddr.port);
                                    if (service.addComputerBlocking(candidate, true)) {
                                        controller.markPeerDiscoveryAccepted(virtualIp);
                                        LimeLog.info(LogSubsystem.EASYTIER, "ET_HOST_DISCOVERED",
                                                "EasyTier discovered host: " + candidate.name + " (" + virtualIp + ")");
                                    } else {
                                        controller.discardUnacceptedPeerProbe(virtualIp);
                                    }
                                } catch (InterruptedException e) {
                                    Thread.currentThread().interrupt();
                                } catch (Throwable t) {
                                    LimeLog.warn(LogSubsystem.EASYTIER, "ET_HOST_PROBE_ERR",
                                            "Peer probe failed for " + virtualIp, t);
                                } finally {
                                    PENDING_PROBE_TASKS.decrementAndGet();
                                }
                            });
                        } catch (Throwable rejected) {
                            PENDING_PROBE_TASKS.decrementAndGet();
                        }
                    },
                    dispatchedCandidates -> DISCOVERY_SCAN_ACTIVE.set(false)
            );
        } catch (Throwable t) {
            DISCOVERY_SCAN_ACTIVE.set(false);
            LimeLog.warn(LogSubsystem.EASYTIER, "ET_DISCOVERY_TRIGGER_ERR",
                    "Failed to schedule EasyTier peer discovery", t);
        }
    }
}
