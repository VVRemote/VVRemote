package com.limelight.easytier;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.easytier.jni.EasyTierJNI;
import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.utils.NetHelper;
import com.limelight.vibe.VibeNetworkPolicy;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.Executor;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

/**
 * Coherent Android underlay network-handle, {@link LinkProperties} DNS resolver cache, and
 * {@link EasyTierJNI#refreshNetworkRoutes()} synchronizer shared by background host polling and
 * {@code NetworkHandoverCoordinator}'s {@code 80 ms} debounced streaming path migration.
 *
 * <h3>Signed-64-Bit Network Handle Invariant</h3>
 * <p>All network handles are canonicalized via
 * {@link VibeNetworkPolicy#canonicalizeRawNetworkHandle(long)} before comparison against
 * {@code lastDefaultNetHandle}. Because VSP/1 encodes cellular/metered hints in bit 63
 * ({@code Long.MIN_VALUE}), stripping bit 63 prevents false network-change resets when both the OS
 * callback and the streaming handover coordinator observe the same underlying cellular interface.</p>
 */
final class EasyTierUnderlayTracker {

    private final Context appContext;
    private final AtomicLong lastDefaultNetHandle = new AtomicLong(0L);
    private final AtomicBoolean dnsSyncPending = new AtomicBoolean(false);
    private final AtomicBoolean routeRefreshPending = new AtomicBoolean(false);
    private final AtomicReference<List<String>> pendingLinkDnsIps = new AtomicReference<>(null);
    private final Object dnsCacheLock = new Object();
    @Nullable
    private List<String> lastSyncedDnsIps = null;

    EasyTierUnderlayTracker(@NonNull Context appContext) {
        this.appContext = appContext.getApplicationContext();
    }

    /**
     * Records a default-network transition observed by {@code ComputerManagerService}.
     *
     * @return {@code true} if the canonicalized network identity changed and peer/snapshot caches
     *         must be invalidated before scheduling a route refresh
     */
    boolean onDefaultNetworkObserved(long netHandle) {
        long canonicalHandle = VibeNetworkPolicy.canonicalizeRawNetworkHandle(netHandle);
        boolean changed = (canonicalHandle == 0L)
                || (lastDefaultNetHandle.getAndSet(canonicalHandle) != canonicalHandle);
        if (changed) {
            routeRefreshPending.set(true);
        }
        return changed;
    }

    /**
     * Coalesces asynchronous {@link LinkProperties} DNS updates and pending underlay route refreshes
     * onto {@code worker} without blocking Android's {@code ConnectivityManager} callback thread.
     */
    void scheduleLinkPropertiesSync(
            @Nullable LinkProperties linkProperties,
            @NonNull Executor worker,
            @NonNull BooleanSupplier isInstanceRunning
    ) {
        if (linkProperties != null) {
            pendingLinkDnsIps.set(NetHelper.extractDnsServers(linkProperties));
        }
        if (dnsSyncPending.compareAndSet(false, true)) {
            worker.execute(() -> {
                dnsSyncPending.set(false);
                if (EasyTierJNI.isNativeAvailable()) {
                    syncSystemDnsServers(pendingLinkDnsIps.getAndSet(null));
                    if (routeRefreshPending.getAndSet(false) && isInstanceRunning.getAsBoolean()) {
                        try {
                            EasyTierJNI.refreshNetworkRoutes();
                        } catch (Throwable t) {
                            LimeLog.warnRateLimited("et_route_refresh", LogSubsystem.EASYTIER,
                                    "ET_ROUTE_REFRESH_WARN", "refreshNetworkRoutes returned warning", t);
                        }
                    }
                } else {
                    routeRefreshPending.set(false);
                }
                EasyTierLogBridge.drainNativeEvents();
            });
        }
    }

    /**
     * Flushes any queued {@link LinkProperties} DNS servers (or queries the active network when none
     * were queued) into {@link EasyTierJNI#setSystemDnsServers(String[])} during pipe startup/reconcile.
     */
    void flushQueuedOrActiveDnsServers() {
        syncSystemDnsServers(pendingLinkDnsIps.getAndSet(null));
    }

    /**
     * Executes Step 1 ({@code refreshEasyTierRoutes}) of {@code NetworkHandoverCoordinator}'s
     * {@code 80 ms} trailing-edge path migration synchronously on the handover worker thread.
     *
     * @param networkHandle raw or bit-63-hinted network handle ({@code 0L} when unknown)
     * @param dnsServers    active link DNS servers captured from {@link LinkProperties}
     * @param onNetChanged  callback invoked when the canonical network handle changed
     * @return {@code 0} on success or when native JNI is absent; negative code on JNI failure
     */
    int refreshRoutesForSessionHandover(
            long networkHandle,
            @Nullable String[] dnsServers,
            @NonNull Runnable onNetChanged
    ) {
        long canonical = VibeNetworkPolicy.canonicalizeRawNetworkHandle(networkHandle);
        if (canonical != 0L && lastDefaultNetHandle.getAndSet(canonical) != canonical) {
            onNetChanged.run();
        }
        routeRefreshPending.set(false);
        if (!EasyTierJNI.isNativeAvailable()) {
            return 0;
        }
        if (dnsServers != null && dnsServers.length > 0) {
            syncSystemDnsServers(Arrays.asList(dnsServers));
        }
        try {
            return EasyTierJNI.refreshNetworkRoutes();
        } catch (Throwable t) {
            LimeLog.warnRateLimited("et_handover_refresh", LogSubsystem.EASYTIER,
                    "ET_ROUTE_REFRESH_WARN", "Session handover refreshNetworkRoutes failed", t);
            return -1;
        }
    }

    void clearDnsCache() {
        synchronized (dnsCacheLock) {
            lastSyncedDnsIps = null;
        }
    }

    private void syncSystemDnsServers(@Nullable List<String> providedDnsIps) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            return;
        }
        try {
            List<String> dnsIps = providedDnsIps;
            if (dnsIps == null) {
                ConnectivityManager cm =
                        (ConnectivityManager) appContext.getSystemService(Context.CONNECTIVITY_SERVICE);
                if (cm == null) {
                    return;
                }
                Network active = cm.getActiveNetwork();
                LinkProperties lp = active != null ? cm.getLinkProperties(active) : null;
                dnsIps = NetHelper.extractDnsServers(lp);
            }
            synchronized (dnsCacheLock) {
                if (dnsIps.equals(lastSyncedDnsIps)) {
                    return;
                }
                EasyTierJNI.setSystemDnsServers(dnsIps.toArray(new String[0]));
                lastSyncedDnsIps = new ArrayList<>(dnsIps);
            }
        } catch (Throwable t) {
            LimeLog.warnRateLimited("et_dns_sync", LogSubsystem.EASYTIER,
                    "ET_DNS_SYNC_WARN", "Unable to sync LinkProperties DNS servers", t);
        }
    }
}
