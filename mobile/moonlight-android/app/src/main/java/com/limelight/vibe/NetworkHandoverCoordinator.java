package com.limelight.vibe;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.easytier.jni.EasyTierJNI;
import com.limelight.LimeLog;
import com.limelight.easytier.EasyTierController;
import com.limelight.utils.NetHelper;

import java.util.List;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.LongSupplier;
import java.util.function.Supplier;

/**
 * Streaming-session default-network path-handover state machine ({@code 5G <-> Wi-Fi LAN}).
 *
 * <h3>Exact {@code 80 ms} Trailing-Edge Handover Sequence</h3>
 * <p>Android emits bursts of {@code onAvailable}, {@code onCapabilitiesChanged}, and
 * {@code onLinkPropertiesChanged} callbacks during dual-radio Wi-Fi &lt;-&gt; Cellular transitions.
 * Coalescing across an {@value #DEFAULT_DEBOUNCE_MS} ms quiet window prevents evicting an
 * unvalidated {@code quinn-proto} path ({@code quinn} tracks only {@code path} and {@code prev_path})
 * and executes three strictly ordered background steps once the target link stabilizes:</p>
 * <ol>
 *     <li><b>{@code refreshEasyTierRoutes(dnsSnapshot)}</b>: Synchronizes {@code LinkProperties}
 *         DNS servers with {@link EasyTierController} / {@link EasyTierJNI} and rebinds EasyTier
 *         zero-TUN capability-pipe underlay sockets before any QUIC migration packet is transmitted.</li>
 *     <li><b>{@code notifyVspPathHandover(vspClientHandle, hintedHandle, epoch, serverAddr)}</b>:
 *         Encodes bit 63 ({@link VibeProtocolConstants#NETWORK_HINT_CELLULAR_OR_METERED} ==
 *         {@code Long.MIN_VALUE}) via {@link VibeNetworkPolicy#encodeHintedNetworkHandle(long, boolean)}
 *         after re-checking that the coordinator is still active and {@code vspClientHandle > 0L}
 *         following endpoint STUN probing.</li>
 *     <li><b>{@code onHandoverCompleted(canonicalHandle, epoch)}</b>: Runs the foreground recovery
 *         hook (e.g. proactive IDR keyframe request).</li>
 * </ol>
 */
public final class NetworkHandoverCoordinator {

    public static final long DEFAULT_DEBOUNCE_MS = VibeProtocolConstants.DEFAULT_HANDOVER_DEBOUNCE_MS;

    /** Ordered execution backend invoked on the dedicated handover worker thread after debounce. */
    public interface HandoverBackend {
        @Nullable default VspStreamRoute snapshot(long handle) { return null; }
        default boolean independentLan(String endpoint) { return false; }
        int refreshEasyTierRoutes(@Nullable String[] dnsServers);
        default int refreshEasyTierRoutes(long handle, @Nullable String[] dnsServers) {
            return refreshEasyTierRoutes(dnsServers);
        }
        int notifyVspPathHandover(long vspClientHandle, long networkHandle, int handoverEpoch, @NonNull String serverAddr);
        void onHandoverCompleted(long networkHandle, int handoverEpoch);
    }

    @Nullable
    private final Context appContext;
    private final long debounceMs;
    @NonNull
    private final LongSupplier vspClientHandleSupplier;
    @NonNull
    private final Supplier<String> serverEndpointSupplier;
    @NonNull
    private final HandoverBackend backend;
    @NonNull
    private final ScheduledExecutorService worker;
    private final boolean ownsWorker;

    private final Object stateLock = new Object();
    private final AtomicInteger handoverEpoch = new AtomicInteger(0);
    @Nullable private SessionHandover sessionUpdates;

    private boolean active = false;
    private boolean baselineSeeded = false;
    private long committedNetworkHandle = 0L;
    private boolean committedCellularOrMetered = false;
    private long pendingCandidateHandle = 0L;
    private long pendingSession;
    private boolean pendingCandidateCellular = false;
    @Nullable
    private String[] pendingDnsServers = null;
    @Nullable
    private ScheduledFuture<?> pendingDebounceTask = null;
    @Nullable
    private ConnectivityManager.NetworkCallback registeredCallback = null;

    public NetworkHandoverCoordinator(
            @NonNull Context context, @NonNull LongSupplier client, @NonNull Supplier<String> endpoint,
            @Nullable Runnable onComplete, @Nullable VibeSessionCoordinator session
    ) {
        this(context, client, endpoint, onComplete);
        sessionUpdates = session == null ? null : session.handovers;
    }

    public NetworkHandoverCoordinator(
            @NonNull Context context,
            @NonNull LongSupplier vspClientHandleSupplier,
            @NonNull Supplier<String> serverEndpointSupplier,
            @Nullable Runnable postHandoverIdrRequester
    ) {
        this(
                context.getApplicationContext(),
                DEFAULT_DEBOUNCE_MS,
                vspClientHandleSupplier,
                serverEndpointSupplier,
                createDefaultBackend(context.getApplicationContext(), postHandoverIdrRequester),
                Executors.newSingleThreadScheduledExecutor(r -> {
                    Thread t = new Thread(r, "Vsp-NetworkHandover");
                    t.setDaemon(true);
                    return t;
                }),
                true);
    }

    public NetworkHandoverCoordinator(
            long debounceMs,
            @NonNull LongSupplier vspClientHandleSupplier,
            @NonNull Supplier<String> serverEndpointSupplier,
            @NonNull HandoverBackend backend,
            @NonNull ScheduledExecutorService customWorker
    ) {
        this(
                null,
                Math.max(1L, debounceMs),
                vspClientHandleSupplier,
                serverEndpointSupplier,
                backend,
                customWorker,
                false);
    }

    private NetworkHandoverCoordinator(
            @Nullable Context appContext,
            long debounceMs,
            @NonNull LongSupplier vspClientHandleSupplier,
            @NonNull Supplier<String> serverEndpointSupplier,
            @NonNull HandoverBackend backend,
            @NonNull ScheduledExecutorService worker,
            boolean ownsWorker
    ) {
        this.appContext = appContext;
        this.debounceMs = debounceMs;
        this.vspClientHandleSupplier = vspClientHandleSupplier;
        this.serverEndpointSupplier = serverEndpointSupplier;
        this.backend = backend;
        this.worker = worker;
        this.ownsWorker = ownsWorker;
    }

    @NonNull
    public static HandoverBackend createDefaultBackend(@Nullable final Runnable postHandoverAction) {
        return createDefaultBackend(null, postHandoverAction);
    }

    @NonNull
    public static HandoverBackend createDefaultBackend(
            @Nullable final Context appContext,
            @Nullable final Runnable postHandoverAction
    ) {
        return new HandoverBackend() {
            @Override public VspStreamRoute snapshot(long handle) { return VspStreamRoute.read(handle); }
            @Override public boolean independentLan(String endpoint) {
                return LocalStreamLink.independent(appContext, endpoint);
            }
            @Override
            public int refreshEasyTierRoutes(long handle, @Nullable String[] dnsServers) {
                return appContext == null ? refreshEasyTierRoutes(dnsServers)
                        : EasyTierController.getInstance(appContext).refreshRoutesForSessionHandover(handle, dnsServers);
            }
            @Override
            public int refreshEasyTierRoutes(@Nullable String[] dnsServers) {
                if (appContext != null) {
                    return EasyTierController.getInstance(appContext)
                            .refreshRoutesForSessionHandover(0L, dnsServers);
                }
                if (!EasyTierJNI.isNativeAvailable()) {
                    return 0;
                }
                if (dnsServers != null && dnsServers.length > 0) {
                    try {
                        EasyTierJNI.setSystemDnsServers(dnsServers);
                    } catch (Throwable ignored) {
                    }
                }
                try {
                    return EasyTierJNI.refreshNetworkRoutes();
                } catch (Throwable t) {
                    LimeLog.warning("NetworkHandoverCoordinator: refreshNetworkRoutes failed: " + t.getMessage());
                    return -1;
                }
            }

            @Override
            public int notifyVspPathHandover(
                    long vspClientHandle,
                    long networkHandle,
                    int epoch,
                    @NonNull String serverAddr
            ) {
                if (vspClientHandle <= 0L || serverAddr.isEmpty()) {
                    return 0;
                }
                return VibeQuicNativeBridge.notifyPathHandover(
                        vspClientHandle,
                        networkHandle,
                        epoch,
                        serverAddr);
            }

            @Override
            public void onHandoverCompleted(long networkHandle, int epoch) {
                if (postHandoverAction != null) {
                    try {
                        postHandoverAction.run();
                    } catch (Throwable ignored) {
                    }
                }
            }
        };
    }

    /** Delegates to {@link VibeNetworkPolicy#canonicalizeRawNetworkHandle(long)}. */
    static long canonicalizeRawHandle(long networkHandle) {
        return VibeNetworkPolicy.canonicalizeRawNetworkHandle(networkHandle);
    }

    public void start() {
        synchronized (stateLock) {
            if (active) {
                return;
            }
            active = true;
        }
        if (appContext == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
            return;
        }
        try {
            final ConnectivityManager cm =
                    (ConnectivityManager) appContext.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (cm == null) {
                return;
            }
            Network current = cm.getActiveNetwork();
            if (current != null) {
                EasyTierController.getInstance(appContext).observeNetwork(extractNetworkHandle(current));
                seedInitialNetworkHandle(
                        extractNetworkHandle(current),
                        VibeNetworkPolicy.isCellularOrMeteredNetwork(cm, current));
            }
            ConnectivityManager.NetworkCallback cb = new ConnectivityManager.NetworkCallback() {
                @Override
                public void onAvailable(@NonNull Network network) {
                    onNetworkCandidateObserved(
                            extractNetworkHandle(network),
                            extractDnsIps(cm, network),
                            VibeNetworkPolicy.isCellularOrMeteredNetwork(cm, network));
                }

                @Override
                public void onCapabilitiesChanged(@NonNull Network network, @NonNull NetworkCapabilities caps) {
                    onNetworkCandidateObserved(
                            extractNetworkHandle(network),
                            extractDnsIps(cm, network),
                            VibeNetworkPolicy.isCellularOrMeteredCapabilities(caps));
                }

                @Override
                public void onLinkPropertiesChanged(@NonNull Network network, @NonNull LinkProperties lp) {
                    onNetworkCandidateObserved(
                            extractNetworkHandle(network),
                            toNonEmptyArray(NetHelper.extractDnsServers(lp)),
                            VibeNetworkPolicy.isCellularOrMeteredNetwork(cm, network));
                }

                @Override
                public void onLost(@NonNull Network network) {
                    onNetworkLost(network);
                }
            };
            cm.registerDefaultNetworkCallback(cb);
            synchronized (stateLock) {
                if (active) {
                    registeredCallback = cb;
                } else {
                    cm.unregisterNetworkCallback(cb);
                }
            }
        } catch (Throwable t) {
            LimeLog.warning("NetworkHandoverCoordinator: failed to register default network callback: " + t.getMessage());
        }
    }

    public void stop() {
        ConnectivityManager.NetworkCallback cbToUnregister;
        synchronized (stateLock) {
            active = false;
            if (pendingDebounceTask != null) {
                pendingDebounceTask.cancel(false);
                pendingDebounceTask = null;
            }
            pendingCandidateHandle = 0L;
            pendingCandidateCellular = false;
            pendingDnsServers = null;
            cbToUnregister = registeredCallback;
            registeredCallback = null;
        }
        if (appContext != null && cbToUnregister != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            try {
                ConnectivityManager cm =
                        (ConnectivityManager) appContext.getSystemService(Context.CONNECTIVITY_SERVICE);
                if (cm != null) {
                    cm.unregisterNetworkCallback(cbToUnregister);
                }
            } catch (Throwable ignored) {
            }
        }
        if (ownsWorker) {
            worker.shutdownNow();
        }
    }

    public void seedInitialNetworkHandle(long initialNetworkHandle) {
        seedInitialNetworkHandle(
                initialNetworkHandle,
                VibeNetworkPolicy.hasCellularOrMeteredHint(initialNetworkHandle));
    }

    public void seedInitialNetworkHandle(long initialNetworkHandle, boolean isCellularOrMetered) {
        if (initialNetworkHandle == 0L) {
            return;
        }
        long canonical = VibeNetworkPolicy.canonicalizeRawNetworkHandle(initialNetworkHandle);
        boolean effectiveCellular = isCellularOrMetered
                || VibeNetworkPolicy.hasCellularOrMeteredHint(initialNetworkHandle);
        synchronized (stateLock) {
            if (!baselineSeeded && committedNetworkHandle == 0L) {
                committedNetworkHandle = canonical;
                committedCellularOrMetered = effectiveCellular;
                baselineSeeded = true;
            }
        }
    }

    public void onNetworkLost(@Nullable Network network) {
        if (network != null) {
            onNetworkHandleLost(extractNetworkHandle(network));
        }
    }

    public void onNetworkHandleLost(long lostNetworkHandle) {
        if (lostNetworkHandle == 0L) {
            return;
        }
        long canonical = VibeNetworkPolicy.canonicalizeRawNetworkHandle(lostNetworkHandle);
        synchronized (stateLock) {
            if (committedNetworkHandle == canonical) {
                committedNetworkHandle = 0L;
                committedCellularOrMetered = false;
            }
            if (pendingCandidateHandle == canonical) {
                if (pendingDebounceTask != null) {
                    pendingDebounceTask.cancel(false);
                    pendingDebounceTask = null;
                }
                pendingCandidateHandle = 0L;
                pendingCandidateCellular = false;
                pendingDnsServers = null;
            }
        }
        SessionHandover updates = sessionUpdates;
        if (updates != null) updates.clearNetworkIfCanonical(canonical);
    }

    public void onNetworkHandleAvailable(long networkHandle) {
        onNetworkCandidateObserved(networkHandle, null);
    }

    public void onNetworkCandidateObserved(long networkHandle, @Nullable String[] dnsServers) {
        onNetworkCandidateObserved(
                networkHandle,
                dnsServers,
                VibeNetworkPolicy.hasCellularOrMeteredHint(networkHandle));
    }

    public void onNetworkCandidateObserved(
            long networkHandle,
            @Nullable String[] dnsServers,
            boolean isCellularOrMetered
    ) {
        if (networkHandle == 0L) {
            return;
        }
        long canonical = VibeNetworkPolicy.canonicalizeRawNetworkHandle(networkHandle);
        boolean effectiveCellular = isCellularOrMetered
                || VibeNetworkPolicy.hasCellularOrMeteredHint(networkHandle);
        synchronized (stateLock) {
            if (!active) {
                return;
            }
            if (!baselineSeeded && committedNetworkHandle == 0L && pendingCandidateHandle == 0L) {
                committedNetworkHandle = canonical;
                committedCellularOrMetered = effectiveCellular;
                baselineSeeded = true;
                return;
            }
            if (canonical == committedNetworkHandle && effectiveCellular == committedCellularOrMetered) {
                if (pendingDebounceTask != null) {
                    pendingDebounceTask.cancel(false);
                    pendingDebounceTask = null;
                }
                pendingCandidateHandle = 0L;
                pendingCandidateCellular = false;
                pendingDnsServers = null;
                return;
            }
            long observedHandle = vspClientHandleSupplier.getAsLong();
            boolean sameCandidate = pendingCandidateHandle == canonical && pendingSession == observedHandle;
            if (!sameCandidate) pendingDnsServers = null;
            if (dnsServers != null && dnsServers.length > 0) pendingDnsServers = dnsServers.clone();
            // NetworkCapabilities and LinkProperties can repeat faster than
            // the debounce period. Keep the first deadline and latest DNS.
            if (sameCandidate && pendingCandidateCellular == effectiveCellular && pendingDebounceTask != null)
                return;
            if (pendingDebounceTask != null) pendingDebounceTask.cancel(false);
            pendingSession = observedHandle;
            pendingCandidateHandle = canonical;
            pendingCandidateCellular = effectiveCellular;
            VspStreamRoute prior = observedHandle > 0 ? backend.snapshot(observedHandle) : null;
            pendingDebounceTask = worker.schedule(
                    () -> executeDebouncedHandover(canonical, observedHandle, prior),
                    debounceMs,
                    TimeUnit.MILLISECONDS);
        }
    }

    private void executeDebouncedHandover(long expectedCanonicalHandle, long observedHandle, VspStreamRoute prior) {
        final String[] dnsSnapshot;
        final boolean isCellularSnapshot;
        final int epoch;
        synchronized (stateLock) {
            if (!active
                    || pendingCandidateHandle != expectedCanonicalHandle
                    || pendingSession != observedHandle
                    || expectedCanonicalHandle == 0L
                    || (expectedCanonicalHandle == committedNetworkHandle
                            && pendingCandidateCellular == committedCellularOrMetered)) {
                return;
            }
            isCellularSnapshot = pendingCandidateCellular;
            committedNetworkHandle = expectedCanonicalHandle;
            committedCellularOrMetered = isCellularSnapshot;
            baselineSeeded = true;
            pendingCandidateHandle = 0L;
            pendingCandidateCellular = false;
            dnsSnapshot = pendingDnsServers;
            pendingDnsServers = null;
            pendingDebounceTask = null;
        }

        // Step 1: Refresh EasyTier zero-TUN underlay sockets, DNS servers, and STUN/P2P routes
        backend.refreshEasyTierRoutes(expectedCanonicalHandle, dnsSnapshot);
        synchronized (stateLock) {
            if (!active || committedNetworkHandle != expectedCanonicalHandle || pendingCandidateHandle != 0L) {
                rollbackUncommittedHandle(expectedCanonicalHandle);
                return;
            }
        }
        // Changing the tablet's cellular/Wi-Fi uplink does not invalidate
        // a functioning hotspot downlink. Preserve the socket, epoch and IDR.
        if (vspClientHandleSupplier.getAsLong() != observedHandle) {
            rollbackUncommittedHandle(expectedCanonicalHandle);
            return;
        }
        if (prior != null) {
            VspStreamRoute current = backend.snapshot(observedHandle);
            if (VspStreamRoute.stillReceivingOnLan(prior, current)) return;
            // A still desktop may not send a single packet in the debounce
            // window. An attached LAN on another interface remains usable.
            // Independent QUIC liveness monitoring still handles a real stall.
            if (VspStreamRoute.sameLanPeer(prior,current) && backend.independentLan(prior.endpoint)) return;
        }

        // Step 2: Resolve direct/fallback endpoint, then re-verify active + live VSP handle so a
        // session closed mid-probe never receives a stale notifyVspPathHandover call!
        SessionHandover updates = sessionUpdates;
        int ticket = updates == null ? 0 : updates.begin();
        String endpoint = serverEndpointSupplier.get();
        synchronized (stateLock) {
            if (!active || committedNetworkHandle != expectedCanonicalHandle || pendingCandidateHandle != 0L) {
                rollbackUncommittedHandle(expectedCanonicalHandle);
                return;
            }
        }
        long vspHandle = vspClientHandleSupplier.getAsLong();
        if (vspHandle != observedHandle || (updates != null && !updates.current(vspHandle, ticket))) {
            rollbackUncommittedHandle(expectedCanonicalHandle);
            return;
        }
        epoch = updates == null ? handoverEpoch.incrementAndGet() : ticket;
        long hintedHandle = VibeNetworkPolicy.encodeHintedNetworkHandle(
                expectedCanonicalHandle, isCellularSnapshot);
        int result = backend.notifyVspPathHandover(
                vspHandle,
                hintedHandle,
                epoch,
                endpoint != null ? endpoint : "");

        // Step 3: Post-handover foreground recovery hook
        synchronized (stateLock) {
            if (!active || committedNetworkHandle != expectedCanonicalHandle || pendingCandidateHandle != 0L) {
                rollbackUncommittedHandle(expectedCanonicalHandle);
                return;
            }
            if (result < 0) {
                // A failed native rebind must not suppress the next network callback.
                rollbackUncommittedHandle(expectedCanonicalHandle);
                return;
            }
        }
        if (vspClientHandleSupplier.getAsLong() != vspHandle) {
            rollbackUncommittedHandle(expectedCanonicalHandle);
            return;
        }
        if (updates != null) {
            if (!updates.accepted(vspHandle, ticket, endpoint)) {
                rollbackUncommittedHandle(expectedCanonicalHandle);
                return;
            }
            updates.noteNetwork(hintedHandle);
            handoverEpoch.set(ticket);
        }
        backend.onHandoverCompleted(expectedCanonicalHandle, epoch);
    }

    private void rollbackUncommittedHandle(long expectedCanonicalHandle) {
        synchronized (stateLock) {
            if (committedNetworkHandle == expectedCanonicalHandle) {
                committedNetworkHandle = 0L;
                committedCellularOrMetered = false;
            }
        }
        SessionHandover updates = sessionUpdates;
        if (updates != null) updates.clearNetworkIfCanonical(expectedCanonicalHandle);
    }

    public int getHandoverEpoch() {
        return handoverEpoch.get();
    }

    public long getCommittedNetworkHandle() {
        synchronized (stateLock) {
            return committedNetworkHandle;
        }
    }

    private static long extractNetworkHandle(@NonNull Network network) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            long h = network.getNetworkHandle();
            if (h != 0L) {
                return VibeNetworkPolicy.canonicalizeRawNetworkHandle(h);
            }
        }
        return network.hashCode() & 0xFFFF_FFFFL;
    }

    @Nullable
    private static String[] extractDnsIps(@NonNull ConnectivityManager cm, @NonNull Network network) {
        try {
            LinkProperties lp = cm.getLinkProperties(network);
            return lp != null ? toNonEmptyArray(NetHelper.extractDnsServers(lp)) : null;
        } catch (Throwable ignored) {
            return null;
        }
    }

    @Nullable
    private static String[] toNonEmptyArray(@NonNull List<String> dnsList) {
        return dnsList.isEmpty() ? null : dnsList.toArray(new String[0]);
    }
}
