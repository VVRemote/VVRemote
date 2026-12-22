package com.limelight.computers;

import android.content.Context;

import com.limelight.LimeLog;
import com.limelight.binding.PlatformBinding;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierPollHelper;
import com.limelight.easytier.MeshProbePolicy;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.utils.NetHelper;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorCompletionService;
import java.util.concurrent.Future;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/** Independent, bounded probes. A stale LAN address must never block a working mesh route. */
final class ParallelComputerPoller {
    private static final long VSP_ROUND_MS = 1600;
    private static final ThreadPoolExecutor MESH = workers(2, "VSP-MeshProbe");
    private static final ThreadPoolExecutor DIRECT = workers(4, "VSP-DirectProbe");

    private static ThreadPoolExecutor workers(int count, String name) {
        ThreadPoolExecutor pool = new ThreadPoolExecutor(count, count, 15, TimeUnit.SECONDS,
                new ArrayBlockingQueue<>(24), task -> {
                    Thread thread = new Thread(task, name);
                    thread.setDaemon(true);
                    return thread;
                });
        pool.allowCoreThreadTimeOut(true);
        return pool;
    }

    private ParallelComputerPoller() {}

    interface Probe {
        ComputerDetails run(ComputerDetails.AddressTuple address) throws InterruptedException;
    }

    static ComputerDetails parallelPollPc(
            Context context, IdentityManager idManager, ComputerDetails details
    ) throws InterruptedException {
        EasyTierController et = EasyTierController.getInstance(context);
        ComputerDetails snapshot = new ComputerDetails(details);
        ComputerDetails.AddressTuple mesh = et.resolveTunnelAddress(snapshot);
        ComputerAddressSanitizer.sanitizePersistedComputer(snapshot, et);
        ComputerDetails.AddressTuple manual = snapshot.manualAddress;
        boolean nearby = manual != null && !manual.equals(mesh)
                && NetHelper.isIpv4OnActiveLocalSubnet(manual.address);
        ComputerDetails.AddressTuple[] order = {
                snapshot.localAddress, nearby ? manual : mesh, nearby ? mesh : manual,
                snapshot.remoteAddress, snapshot.ipv6Address
        };
        long grace = EasyTierPollHelper.localPriorityGraceMs(snapshot);
        if (nearby) grace = EasyTierPollHelper.SAME_SUBNET_LAN_GRACE_MS;
        boolean nativeOnly = isVspTarget(snapshot);
        long roundMs = mesh != null ? MeshProbePolicy.MAX_RELAY_MS + 250
                : nativeOnly ? VSP_ROUND_MS : 8000;
        return race(order, mesh, grace, roundMs,
                address -> tryPollIp(context, idManager, snapshot, address,
                        nativeOnly || address.equals(mesh) || address.equals(snapshot.easyTierAddress)));
    }

    static boolean isVspTarget(ComputerDetails details) {
        return details.uuid != null && !details.uuid.isEmpty()
                && VibeHostDiscoveryBridge.isVspNativeOnlyComputer(details) && !details.nvidiaServer;
    }

    // The preference grace starts once, at the first successful probe. A lower-priority
    // success remains usable when a preferred probe throws, stalls, or ignores cancellation.
    static ComputerDetails race(ComputerDetails.AddressTuple[] order, ComputerDetails.AddressTuple mesh,
                                long graceMs, long timeoutMs, Probe probe) throws InterruptedException {
        long deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs);
        BlockingQueue<Future<ComputerDetails>> done = new LinkedBlockingQueue<>();
        ExecutorCompletionService<ComputerDetails> direct = new ExecutorCompletionService<>(DIRECT, done);
        ExecutorCompletionService<ComputerDetails> tunnel = new ExecutorCompletionService<>(MESH, done);
        ArrayList<Future<ComputerDetails>> pending = new ArrayList<>(order.length);
        HashSet<ComputerDetails.AddressTuple> seen = new HashSet<>();
        ComputerDetails best = null;
        int winner = order.length;
        try {
            for (ComputerDetails.AddressTuple address : order) {
                if (address == null || !seen.add(address)) continue;
                try {
                    pending.add((address.equals(mesh) ? tunnel : direct).submit(() -> {
                        ComputerDetails result = probe.run(address);
                        if (result != null && result.activeAddress == null) result.activeAddress = address;
                        return result;
                    }));
                } catch (RejectedExecutionException busy) {
                    // The next poll retries. Never block discovery on a saturated worker pool.
                }
            }
            while (winner > 0 && !pending.isEmpty()) {
                long left = deadline - System.nanoTime();
                Future<ComputerDetails> next = done.poll(Math.max(0, left), TimeUnit.NANOSECONDS);
                if (next == null) break;
                int index = pending.indexOf(next);
                if (index < 0) continue;
                pending.set(index, null);
                try {
                    ComputerDetails result = next.get();
                    if (result != null && index < winner) {
                        if (best == null) deadline = Math.min(deadline,
                                System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(graceMs));
                        winner = index;
                        best = result;
                    }
                } catch (ExecutionException failure) {
                    LimeLog.warning("Host probe failed: " + failure.getCause().getClass().getSimpleName());
                }
                int i = 0;
                while (i < pending.size() && i < winner && pending.get(i) == null) i++;
                if (i == pending.size() || i == winner) break;
            }
            return best;
        } finally {
            for (Future<?> task : pending) if (task != null) task.cancel(true);
        }
    }

    private static ComputerDetails tryPollIp(
            Context context, IdentityManager idManager, ComputerDetails details,
            ComputerDetails.AddressTuple address, boolean vspOnly
    ) {
        ComputerDetails vspFirst = VibeHostDiscoveryBridge.tryPollVspHost(context, details, address);
        if (vspFirst != null || vspOnly || address.address.startsWith("10.144.")
                || Thread.currentThread().isInterrupted()) {
            return vspFirst;
        }
        try {
            boolean portMatchesActiveAddress = details.state == ComputerDetails.State.ONLINE
                    && details.activeAddress != null && address.port == details.activeAddress.port;

            NvHTTP http = new NvHTTP(
                    address,
                    portMatchesActiveAddress ? details.httpsPort : 0,
                    idManager.getUniqueId(),
                    details.serverCert,
                    PlatformBinding.getCryptoProvider(context)
            );

            boolean isLikelyOnline = details.state == ComputerDetails.State.ONLINE
                    && address.equals(details.activeAddress);
            ComputerDetails newDetails = http.getComputerDetails(isLikelyOnline);

            if (newDetails.uuid == null) {
                LimeLog.severe("Polling returned no UUID!");
                return null;
            } else if (details.uuid != null && !details.uuid.equals(newDetails.uuid)) {
                LimeLog.info("Polling returned the wrong PC!");
                return null;
            }

            ComputerAddressSanitizer.sanitizePolledComputer(
                    newDetails,
                    address,
                    details,
                    EasyTierController.getInstance(context)
            );
            return newDetails;
        } catch (XmlPullParserException | IOException e) {
            return VibeHostDiscoveryBridge.tryPollVspHost(context, details, address);
        }
    }
}
