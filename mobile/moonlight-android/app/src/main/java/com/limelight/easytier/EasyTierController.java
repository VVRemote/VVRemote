package com.limelight.easytier;

import android.content.Context;
import android.net.LinkProperties;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.easytier.jni.EasyTierJNI;
import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.diagnostics.StartupCircuitBreaker;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.utils.NetHelper;

import java.util.Collections;
import java.util.List;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Process-wide lifecycle, peer-discovery, one-shot relay policy, and underlay route/DNS controller
 * for the embedded EasyTier v2.7.2 Route A+ zero-TUN capability pipe.
 *
 * <h3>Unified Networking Architecture</h3>
 * <ul>
 *     <li><b>Zero-TUN Capability Pipe</b>: Reconciles {@link EasyTierConfig} via
 *         {@link EasyTierTomlBuilder} into {@link EasyTierJNI#startPeerPipeJson(String)} on a single
 *         serialized background thread ({@code "EasyTier-Controller"}), avoiding Android
 *         {@code VpnService} slot contention and coexisting with Clash/Mihomo {@code 198.18.0.0/15}
 *         Fake-IP TUN routes.</li>
 *     <li><b>Active-Stream Reload Deferral &amp; One-Shot Relay</b>: Tracks live tunnel sessions via
 *         {@link #onTunnelStreamStarted(String)} / {@link #onTunnelStreamEnded(StreamSessionHandle)}
 *         so config edits defer restarts until {@value EasyTierConfig#STREAM_END_RELOAD_GRACE_MS} ms
 *         after stream teardown and {@code relayOnlyOnce} automatically reverts to direct P2P.</li>
 *     <li><b>Coherent Handover Synchronization</b>: Delegates underlay DNS cache deduplication and
 *         bit-63-canonicalized network-handle tracking to {@link EasyTierUnderlayTracker} so
 *         {@link #refreshRoutesForSessionHandover(long, String[])} refreshes underlay sockets cleanly
 *         before VSP/1 QUIC path probes fire.</li>
 * </ul>
 */
public final class EasyTierController {
    private static volatile EasyTierController instance;
    private static volatile boolean enforceMainThreadGuard = true;

    public static void setEnforceMainThreadGuardForTest(boolean enforce) {
        enforceMainThreadGuard = enforce;
    }

    private static void assertNotUiMainThread(@NonNull String methodName) {
        Looper mainLooper = Looper.getMainLooper();
        if (enforceMainThreadGuard && mainLooper != null && Looper.myLooper() == mainLooper) {
            throw new IllegalStateException("EasyTierController." + methodName
                    + "() is forbidden on the UI main thread; use syncAsync/queryNetworkSnapshotAsync");
        }
    }

    public interface StateListener {
        void onEasyTierStateChanged();
    }

    public interface SnapshotCallback {
        void onSnapshotReady(@NonNull EasyTierPeerInspector.NetworkSnapshot snapshot);
    }

    public interface PeerDiscoveryListener {
        void onEasyTierPeerCandidate(@NonNull String virtualIp, @NonNull ComputerDetails.AddressTuple loopbackAddress);
    }

    public interface DiscoveryDoneCallback {
        void onDiscoveryScanComplete(int dispatchedCandidates);
    }

    /** Token guarding an active tunnel streaming session and its armed one-shot relay generation. */
    public static final class StreamSessionHandle {
        public final long token;
        public final long armedGeneration;

        StreamSessionHandle(long token, long armedGeneration) {
            this.token = token;
            this.armedGeneration = armedGeneration;
        }
    }

    private static final class CachedSnapshot {
        final long fetchedAtElapsedMs;
        final EasyTierPeerInspector.NetworkSnapshot snapshot;

        CachedSnapshot(long fetchedAtElapsedMs, EasyTierPeerInspector.NetworkSnapshot snapshot) {
            this.fetchedAtElapsedMs = fetchedAtElapsedMs;
            this.snapshot = snapshot;
        }
    }

    private final Context appContext;
    private final EasyTierLoopbackRegistry loopbackRegistry = new EasyTierLoopbackRegistry();
    private final EasyTierHostBindingStore hostBindingStore;
    private final EasyTierUnderlayTracker underlayTracker;
    private final EasyTierNetworkRecovery networkRecovery = new EasyTierNetworkRecovery();
    private final AtomicBoolean startupGuardChecked = new AtomicBoolean(false);
    private volatile Thread workerThread;
    private final ScheduledExecutorService worker = Executors.newSingleThreadScheduledExecutor(r -> {
        Thread t = new Thread(() -> {
            workerThread = Thread.currentThread();
            r.run();
        }, "EasyTier-Controller");
        t.setDaemon(true);
        return t;
    });
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final CopyOnWriteArrayList<StateListener> listeners = new CopyOnWriteArrayList<>();
    private final EasyTierProbeSchedule peerProbes = new EasyTierProbeSchedule();

    private final AtomicBoolean relayOnlyOnce = new AtomicBoolean(false);
    private final AtomicLong relayArmedGeneration = new AtomicLong(0L);
    private final AtomicLong streamTokenGenerator = new AtomicLong(1L);
    private final Set<Long> activeTunnelSessions = ConcurrentHashMap.newKeySet();
    private volatile ScheduledFuture<?> pendingPostStreamReload = null;
    private volatile ScheduledFuture<?> pendingStartupHealthCheck = null;
    private volatile boolean deferredReloadAfterStream = false;

    private volatile CachedSnapshot recentSnapshot = null;
    private final Object snapshotQueryLock = new Object();

    private volatile boolean instanceRunning = false;
    private volatile String lastKnownLocalVirtualIp = null;
    private volatile String lastAppliedConfigDigest = null;
    private volatile boolean lastAppliedRelayOnly = false;
    private volatile String lastError = null;

    private EasyTierController(@NonNull Context context) {
        this.appContext = context.getApplicationContext();
        this.hostBindingStore = new EasyTierHostBindingStore(this.appContext, this.loopbackRegistry);
        this.underlayTracker = new EasyTierUnderlayTracker(this.appContext);
    }

    @NonNull
    public static EasyTierController getInstance(@NonNull Context context) {
        if (instance == null) {
            synchronized (EasyTierController.class) {
                if (instance == null) {
                    instance = new EasyTierController(context);
                }
            }
        }
        return instance;
    }

    private void ensureHostBindingsPreloaded() {
        if (startupGuardChecked.compareAndSet(false, true)) {
            StartupCircuitBreaker.checkAndApplyStartupGuard(appContext);
        }
        hostBindingStore.ensurePreloaded();
    }

    public void addStateListener(@NonNull StateListener listener) {
        listeners.addIfAbsent(listener);
    }

    public void removeStateListener(@NonNull StateListener listener) {
        listeners.remove(listener);
    }

    @NonNull
    public EasyTierConfig getConfig() {
        ensureHostBindingsPreloaded();
        return EasyTierConfig.read(appContext);
    }

    @NonNull
    public EasyTierLoopbackRegistry getLoopbackRegistry() {
        return loopbackRegistry;
    }

    boolean hasActiveMeshSession() { return !activeTunnelSessions.isEmpty(); }
    public boolean isRelayOnlyOnce() {
        return relayOnlyOnce.get() && getConfig().hasRelayServer();
    }

    /**
     * Returns {@code true} when {@code host} is an active EasyTier tunnel target (either a
     * {@code 127.26.x.y} loopback alias or a registered Route A+ peer virtual IPv4).
     */
    public boolean isActiveManagedTunnelHost(@Nullable String host) {
        return loopbackRegistry.isManagedTunnelHost(host, instanceRunning && getConfig().isReadyToStart());
    }

    @Nullable
    public String getLastError() {
        return lastError;
    }

    public boolean isLocalEasyTierVirtualIp(@Nullable String rawHost) {
        String unwrapped = NetHelper.extractCanonicalIpv4FromHost(rawHost);
        String cleanIp = EasyTierLoopbackRegistry.normalizeIpv4Literal(unwrapped != null ? unwrapped : rawHost);
        if (cleanIp == null) {
            return false;
        }
        String runtimeLocal = lastKnownLocalVirtualIp;
        return runtimeLocal != null && cleanIp.equals(runtimeLocal);
    }

    @Nullable
    public String lookupPeerHostname(@Nullable String rawVirtualIp) {
        String cleanIp = EasyTierLoopbackRegistry.normalizeIpv4Literal(rawVirtualIp);
        CachedSnapshot cached = recentSnapshot;
        if (cleanIp == null || cached == null) return null;
        for (EasyTierPeerInspector.PeerSnapshot p : cached.snapshot.peers) {
            if (cleanIp.equals(EasyTierLoopbackRegistry.normalizeIpv4Literal(p.virtualIpv4))
                    && p.hostname != null && !p.hostname.trim().isEmpty()) {
                return p.hostname.trim();
            }
        }
        return null;
    }

    @Nullable public EasyTierPeerInspector.NetworkSnapshot currentRoutes() {
        CachedSnapshot cached = recentSnapshot;
        return instanceRunning && cached != null && cached.snapshot.running
                && SystemClock.elapsedRealtime() - cached.fetchedAtElapsedMs <= 10_000 ? cached.snapshot : null;
    }

    /** No network work on the UI thread, and never substitute the first unrelated peer. */
    public int peerRouteCost(String ip) {
        EasyTierPeerInspector.NetworkSnapshot current = currentRoutes();
        return current == null ? 0 : current.routeCost(ip);
    }

    ScheduledFuture<?> watchIdleRoutes() {
        return MeshRouteRecovery.watch(worker,
                () -> !instanceRunning || !activeTunnelSessions.isEmpty() || !getConfig().isReadyToStart(),
                this::queryNetworkSnapshotBlocking,
                () -> { resetDiscoveredPeerCache(); reconcileInternal(true); });
    }

    public boolean toggleRelayOnlyOnce() {
        setRelayOnlyOnce(!isRelayOnlyOnce());
        return isRelayOnlyOnce();
    }

    public void setRelayOnlyOnce(boolean enableRelayOnly) {
        if (enableRelayOnly && !getConfig().hasRelayServer()) enableRelayOnly = false;
        if (enableRelayOnly) {
            relayArmedGeneration.incrementAndGet();
        }
        cancelPendingPostStreamReload();
        boolean prev = relayOnlyOnce.getAndSet(enableRelayOnly);
        if (prev != enableRelayOnly) {
            LimeLog.info(LogSubsystem.EASYTIER, "ET_MODE_SWITCH",
                    "EasyTier transport policy switched to: "
                            + (enableRelayOnly ? "ONE-SHOT RELAY" : "RAW-FRAME P2P"));
            notifyListeners();
            if (!activeTunnelSessions.isEmpty()) {
                deferredReloadAfterStream = true;
            } else {
                syncAsync(false);
            }
        }
    }

    /**
     * Marks a tunnel streaming session active, promoting the target peer binding and synchronously
     * applying any pending one-shot relay policy switch before media sockets open.
     */
    @NonNull
    public StreamSessionHandle onTunnelStreamStarted(@Nullable String tunnelHost) {
        cancelPendingPostStreamReload();
        EasyTierLoopbackRegistry.HostBinding binding = loopbackRegistry.getByHostOrLoopbackIp(tunnelHost);
        if (binding != null) {
            loopbackRegistry.promoteActiveHost(binding.virtualIp);
        }
        boolean desiredRelay = isRelayOnlyOnce();
        if (deferredReloadAfterStream || networkRecovery.pending()
                || (instanceRunning && lastAppliedRelayOnly != desiredRelay)) {
            deferredReloadAfterStream = false;
            if (Thread.currentThread() == workerThread) {
                reconcileInternal(activeTunnelSessions.isEmpty() && networkRecovery.claim(0));
            } else {
                try {
                    worker.submit(() -> reconcileInternal(activeTunnelSessions.isEmpty() && networkRecovery.claim(0)))
                            .get(EasyTierConfig.PRE_STREAM_RELOAD_TIMEOUT_MS, TimeUnit.MILLISECONDS);
                } catch (Exception e) {
                    if (e instanceof InterruptedException) {
                        Thread.currentThread().interrupt();
                    }
                    LimeLog.warn(LogSubsystem.EASYTIER, "ET_PRE_STREAM_RELOAD_TIMEOUT",
                            "EasyTier pre-stream reload timed out", e);
                }
            }
        }
        long token = streamTokenGenerator.getAndIncrement();
        long gen = relayArmedGeneration.get();
        activeTunnelSessions.add(token);
        return new StreamSessionHandle(token, gen);
    }

    /**
     * Releases a tunnel streaming session token and schedules a grace-delayed revert back to direct
     * P2P if {@code relayOnlyOnce} was armed for the completed session.
     */
    public void onTunnelStreamEnded(@Nullable StreamSessionHandle handle) {
        if (handle == null || handle.token == 0L || !activeTunnelSessions.remove(handle.token)) {
            return;
        }
        if (!activeTunnelSessions.isEmpty()) {
            return;
        }
        boolean reverted = relayArmedGeneration.get() == handle.armedGeneration
                && relayOnlyOnce.compareAndSet(true, false);
        if (reverted) {
            notifyListeners();
        }
        if (reverted || deferredReloadAfterStream || networkRecovery.pending()) {
            deferredReloadAfterStream = false;
            cancelPendingPostStreamReload();
            pendingPostStreamReload = worker.schedule(() -> {
                if (activeTunnelSessions.isEmpty()) {
                    reconcileInternal(networkRecovery.claim(0));
                }
            }, EasyTierConfig.STREAM_END_RELOAD_GRACE_MS, TimeUnit.MILLISECONDS);
        }
    }

    private void cancelPendingPostStreamReload() {
        ScheduledFuture<?> pending = pendingPostStreamReload;
        if (pending != null) {
            pending.cancel(false);
            pendingPostStreamReload = null;
        }
    }

    private boolean cancelPendingStartupHealthCheck() {
        ScheduledFuture<?> pending = pendingStartupHealthCheck;
        if (pending != null) {
            pending.cancel(false);
            pendingStartupHealthCheck = null;
            return true;
        }
        return false;
    }

    public void bindComputerVirtualIp(@NonNull String computerUuid, @Nullable String rawVirtualIp, int basePort) {
        bindComputerVirtualIp(computerUuid, rawVirtualIp, basePort, 0, false);
    }

    public void bindComputerVirtualIp(
            @NonNull String computerUuid,
            @Nullable String rawVirtualIp,
            int basePort,
            int httpsPort,
            boolean removeEntryCompletely
    ) {
        ensureHostBindingsPreloaded();
        if (hostBindingStore.bindComputerVirtualIp(
                computerUuid, rawVirtualIp, basePort, httpsPort, removeEntryCompletely,
                this::isLocalEasyTierVirtualIp, peerProbes::remove)) {
            syncAsync(false);
        }
    }

    @Nullable
    public ComputerDetails.AddressTuple getBoundVirtualAddress(@Nullable String computerUuid) {
        HostBindingRecord rec = getHostBindingRecord(computerUuid);
        return rec != null ? rec.toAddressTuple() : null;
    }

    public boolean isExplicitlyCleared(@Nullable String computerUuid) {
        HostBindingRecord rec = getHostBindingRecord(computerUuid);
        return rec != null && rec.cleared;
    }

    @Nullable
    public HostBindingRecord getHostBindingRecord(@Nullable String computerUuid) {
        ensureHostBindingsPreloaded();
        return hostBindingStore.getRecord(computerUuid);
    }

    private boolean isPersistedActiveVirtualIp(@NonNull String cleanIp) {
        ensureHostBindingsPreloaded();
        return hostBindingStore.isPersistedActiveVirtualIp(cleanIp);
    }

    @Nullable
    public ComputerDetails.AddressTuple resolveTunnelAddress(@NonNull ComputerDetails details) {
        ensureHostBindingsPreloaded();
        ComputerDetails.AddressTuple target = hostBindingStore.resolveTunnelAddress(
                details,
                getConfig(),
                this::isLocalEasyTierVirtualIp,
                () -> { if (!instanceRunning) syncAsync(false); });
        // LAN discovery must not wait for startup, or probe a virtual address via an OS socket.
        if (!instanceRunning || target == null) return null;
        EasyTierPeerInspector.NetworkSnapshot current = currentRoutes();
        if (current == null) return target;
        for (EasyTierPeerInspector.PeerSnapshot peer : current.peers) {
            if (target.address.equals(peer.virtualIpv4)) return target;
        }
        return null;
    }

    public void prepareManualComputer(
            @NonNull ComputerDetails details,
            @NonNull String rawHost,
            int port,
            boolean explicitEtScheme
    ) {
        ensureHostBindingsPreloaded();
        hostBindingStore.prepareManualComputer(
                details, rawHost, port, explicitEtScheme,
                getConfig(), this::isLocalEasyTierVirtualIp, () -> reconcileBlocking(false));
    }

    /**
     * Handles background {@code ComputerManagerService} default-network switches via
     * {@link EasyTierUnderlayTracker} (stripping bit-63 hints before change detection).
     */
    public void onDefaultNetworkAvailable(long netHandle, @Nullable LinkProperties linkProperties) {
        observeNetwork(netHandle);
        if (underlayTracker.onDefaultNetworkObserved(netHandle)) {
            resetDiscoveredPeerCache();
            recentSnapshot = null;
        }
        onDefaultLinkPropertiesChanged(linkProperties);
    }

    public void observeNetwork(long handle) {
        long generation = networkRecovery.observe(handle);
        if (generation == 0) return;
        worker.schedule(() -> {
            if (instanceRunning && activeTunnelSessions.isEmpty() && networkRecovery.claim(generation))
                reconcileInternal(true);
        }, 350, TimeUnit.MILLISECONDS);
    }

    public void recoverDetachedTunnel(@Nullable StreamSessionHandle session) {
        if (session != null && activeTunnelSessions.size() == 1 && activeTunnelSessions.contains(session.token)
                && networkRecovery.claim(0)) reconcileBlocking(true);
    }

    public void onDefaultLinkPropertiesChanged(@Nullable LinkProperties linkProperties) {
        underlayTracker.scheduleLinkPropertiesSync(linkProperties, worker, () -> instanceRunning);
    }

    /**
     * Synchronously executes Step 1 of {@code NetworkHandoverCoordinator}'s {@code 80 ms} debounced
     * streaming handover on the handover worker thread before VSP/1 QUIC path migration fires.
     */
    public int refreshRoutesForSessionHandover(long networkHandle, @Nullable String[] dnsServers) {
        observeNetwork(networkHandle);
        recentSnapshot = null;
        return underlayTracker.refreshRoutesForSessionHandover(
                networkHandle, dnsServers, this::resetDiscoveredPeerCache);
    }

    public void syncAsync(final boolean forceRestart) {
        worker.execute(() -> reconcileInternal(forceRestart));
    }

    public void reconcileBlocking(final boolean forceRestart) {
        assertNotUiMainThread("reconcileBlocking");
        if (Thread.currentThread() == workerThread) {
            reconcileInternal(forceRestart);
            return;
        }
        try {
            Future<?> fut = worker.submit(() -> reconcileInternal(forceRestart));
            fut.get(EasyTierConfig.BLOCKING_RECONCILE_TIMEOUT_MS, TimeUnit.MILLISECONDS);
        } catch (Exception e) {
            if (e instanceof InterruptedException) {
                Thread.currentThread().interrupt();
            }
            LimeLog.warn(LogSubsystem.EASYTIER, "ET_RECONCILE_TIMEOUT",
                    "EasyTier bounded reconcile timed out or interrupted", e);
        }
    }

    public void discoverPeersAsync(@NonNull final PeerDiscoveryListener discoveryListener) {
        discoverPeersAsync(discoveryListener, null);
    }

    /**
     * Queries the zero-TUN capability pipe peer table and dispatches rate-limited remote peer
     * virtual IPv4 candidates to {@code ComputerManagerService} for background host discovery.
     */
    public void discoverPeersAsync(
            @NonNull final PeerDiscoveryListener discoveryListener,
            @Nullable final DiscoveryDoneCallback doneCallback
    ) {
        worker.execute(() -> {
            int dispatched = 0;
            try {
                ensureHostBindingsPreloaded();
                EasyTierLogBridge.drainNativeEvents();
                EasyTierConfig config = getConfig();
                if (!config.isReadyToStart() || !config.autoDiscoverPeers || !instanceRunning) {
                    return;
                }
                if (!activeTunnelSessions.isEmpty() || !EasyTierJNI.isNativeAvailable()) {
                    return;
                }
                EasyTierPeerInspector.NetworkSnapshot snapshot = queryNetworkSnapshotBlocking();
                List<String> peerIps = snapshot.discoverablePeerVirtualIps();
                peerProbes.observe(peerIps, snapshot.peers);
                if (peerIps.isEmpty()) return;
                long now = SystemClock.elapsedRealtime();
                for (String peerIp : peerIps) {
                    if (isLocalEasyTierVirtualIp(peerIp)) {
                        continue;
                    }
                    if (!peerProbes.claim(peerIp, now)) continue;
                    loopbackRegistry.registerHost(peerIp, EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT, 0);
                    dispatched++;
                    discoveryListener.onEasyTierPeerCandidate(
                            peerIp,
                            new ComputerDetails.AddressTuple(peerIp, EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT)
                    );
                }
            } catch (Throwable t) {
                LimeLog.warn(LogSubsystem.EASYTIER, "ET_DISCOVER_PEERS_ERR",
                        "EasyTier peer auto-discovery failed", t);
            } finally {
                if (doneCallback != null) {
                    doneCallback.onDiscoveryScanComplete(dispatched);
                }
            }
        });
    }

    public void markPeerDiscoveryAccepted(@NonNull String virtualIp) {
        peerProbes.accepted(virtualIp, SystemClock.elapsedRealtime());
    }

    public void discardUnacceptedPeerProbe(@NonNull final String virtualIp) {
        worker.execute(() -> {
            String cleanIp = EasyTierLoopbackRegistry.normalizeIpv4Literal(virtualIp);
            if (cleanIp != null && activeTunnelSessions.isEmpty() && !isPersistedActiveVirtualIp(cleanIp)) {
                loopbackRegistry.unregisterHost(cleanIp);
            }
        });
    }

    public void resetDiscoveredPeerCache() {
        peerProbes.clear();
    }

    public void queryNetworkSnapshotAsync(@NonNull final SnapshotCallback callback) {
        CachedSnapshot cached = recentSnapshot;
        if (cached != null
                && (SystemClock.elapsedRealtime() - cached.fetchedAtElapsedMs) <= EasyTierConfig.SNAPSHOT_COALESCE_TTL_MS) {
            mainHandler.post(() -> callback.onSnapshotReady(cached.snapshot));
            return;
        }
        worker.execute(() -> {
            final EasyTierPeerInspector.NetworkSnapshot snapshot = queryNetworkSnapshotBlocking();
            mainHandler.post(() -> callback.onSnapshotReady(snapshot));
        });
    }

    @NonNull
    public EasyTierPeerInspector.NetworkSnapshot queryNetworkSnapshotForDiagnostics() {
        assertNotUiMainThread("queryNetworkSnapshotForDiagnostics");
        if (Thread.currentThread() == workerThread) {
            return queryNetworkSnapshotBlocking();
        }
        try {
            return worker.submit(this::queryNetworkSnapshotBlocking)
                    .get(EasyTierConfig.DIAGNOSTIC_SNAPSHOT_TIMEOUT_MS, TimeUnit.MILLISECONDS);
        } catch (Exception e) {
            if (e instanceof InterruptedException) {
                Thread.currentThread().interrupt();
            }
            return new EasyTierPeerInspector.NetworkSnapshot(false, "", Collections.emptyList(), lastError);
        }
    }

    @NonNull
    private EasyTierPeerInspector.NetworkSnapshot queryNetworkSnapshotBlocking() {
        EasyTierConfig config = getConfig();
        if (!EasyTierJNI.isNativeAvailable()) {
            return new EasyTierPeerInspector.NetworkSnapshot(
                    false, "", Collections.emptyList(), EasyTierJNI.getLoadError());
        }
        EasyTierLogBridge.drainNativeEvents();
        if (!instanceRunning) {
            return new EasyTierPeerInspector.NetworkSnapshot(
                    false, "", Collections.emptyList(), lastError);
        }

        long nowElapsed = SystemClock.elapsedRealtime();
        CachedSnapshot cached = recentSnapshot;
        if (cached != null && (nowElapsed - cached.fetchedAtElapsedMs) <= EasyTierConfig.SNAPSHOT_COALESCE_TTL_MS) {
            return cached.snapshot;
        }

        synchronized (snapshotQueryLock) {
            nowElapsed = SystemClock.elapsedRealtime();
            cached = recentSnapshot;
            if (cached != null && (nowElapsed - cached.fetchedAtElapsedMs) <= EasyTierConfig.SNAPSHOT_COALESCE_TTL_MS) {
                return cached.snapshot;
            }
            try {
                String raw = EasyTierJNI.collectNetworkInfos();
                EasyTierPeerInspector.NetworkSnapshot snap = EasyTierPeerInspector.parse(raw, config.instanceName);
                String observedLocalVip = EasyTierLoopbackRegistry.normalizeIpv4Literal(snap.localVirtualIpv4);
                if (observedLocalVip != null) {
                    lastKnownLocalVirtualIp = observedLocalVip;
                }
                if (snap.presence == EasyTierPeerInspector.InstancePresence.STOPPED_WITH_RECORD) {
                    handleObservedNativeStop(snap.errorMsg);
                }
                recentSnapshot = new CachedSnapshot(SystemClock.elapsedRealtime(), snap);
                return snap;
            } catch (Throwable t) {
                LimeLog.warnRateLimited("et_snapshot_err", LogSubsystem.EASYTIER,
                        "ET_SNAPSHOT_QUERY_ERR", "collectNetworkInfos failed", t);
                return new EasyTierPeerInspector.NetworkSnapshot(
                        false, "", Collections.emptyList(), t.getMessage());
            }
        }
    }

    private void handleObservedNativeStop(@Nullable String nativeError) {
        if (nativeError != null && !nativeError.isEmpty()) {
            lastError = nativeError;
        }
        if (instanceRunning) {
            instanceRunning = false;
            lastAppliedConfigDigest = null;
            recentSnapshot = null;
            notifyListeners();
        }
    }

    private void reconcileInternal(boolean forceRestart) {
        ensureHostBindingsPreloaded();
        EasyTierConfig config = getConfig();
        if (!config.hasRelayServer()) relayOnlyOnce.set(false);
        if (!config.isReadyToStart()) {
            stopInstanceInternal();
            return;
        }

        if (!EasyTierJNI.isNativeAvailable()) {
            instanceRunning = false;
            lastError = EasyTierJNI.getLoadError();
            notifyListeners();
            return;
        }

        underlayTracker.flushQueuedOrActiveDnsServers();

        boolean desiredRelay = isRelayOnlyOnce();
        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(config, desiredRelay);

        if (plan.strippedLoopbackPeerCount > 0) {
            LimeLog.warn(LogSubsystem.EASYTIER, "ET_LOOPBACK_PEER_STRIPPED",
                    "Stripped " + plan.strippedLoopbackPeerCount
                            + " loopback/self-listen bootstrap peer URI(s) during PeerPipeConfig compile");
        }

        if (!forceRestart && instanceRunning && plan.configDigest.equals(lastAppliedConfigDigest)) {
            lastAppliedRelayOnly = desiredRelay;
            EasyTierLogBridge.drainNativeEvents();
            return;
        }

        if (instanceRunning && !forceRestart && !activeTunnelSessions.isEmpty()) {
            deferredReloadAfterStream = true;
            return;
        }

        cancelPendingStartupHealthCheck();
        StartupCircuitBreaker.beginStartupAttempt(appContext, config.instanceName);
        try {
            int runRet = EasyTierJNI.startPeerPipeJson(plan.pipeConfigJson);
            EasyTierLogBridge.drainNativeEvents();
            if (runRet == 0) {
                instanceRunning = true;
                lastAppliedConfigDigest = plan.configDigest;
                lastAppliedRelayOnly = desiredRelay;
                lastError = null;
                recentSnapshot = null;
                pendingStartupHealthCheck = worker.schedule(() -> {
                    pendingStartupHealthCheck = null;
                    if (instanceRunning && queryNetworkSnapshotBlocking().running) {
                        StartupCircuitBreaker.markStartupHealthy(appContext);
                    }
                }, EasyTierConfig.STARTUP_HEALTH_SETTLE_MS, TimeUnit.MILLISECONDS);
                LimeLog.info(LogSubsystem.EASYTIER, "ET_PIPE_RUNNING",
                        "EasyTier raw-frame P2P pipe running (relayOnlyOnce=" + desiredRelay
                                + ", peers=" + plan.payload.bootstrapPeers.size() + ")");
            } else {
                StartupCircuitBreaker.markStartupCleanlyAborted(appContext);
                if (!instanceRunning) {
                    lastAppliedConfigDigest = null;
                }
                lastError = EasyTierLogBridge.describeLastNativeError();
                LimeLog.error(LogSubsystem.EASYTIER, "ET_PIPE_START_FAILED",
                        "EasyTier startPeerPipeJson failed: " + lastError, null);
            }
        } catch (Throwable t) {
            StartupCircuitBreaker.markStartupCleanlyAborted(appContext);
            instanceRunning = false;
            lastError = t.getMessage();
            LimeLog.error(LogSubsystem.EASYTIER, "ET_JNI_EXCEPTION",
                    "EasyTier JNI exception during PeerPipeConfig reconcile", t);
        }
        notifyListeners();
    }

    private static void stopNativeInstanceQuietly() {
        try {
            EasyTierJNI.retainNetworkInstance(new String[0]);
            EasyTierLogBridge.drainNativeEvents();
        } catch (Throwable ignored) {
        }
    }

    private void stopInstanceInternal() {
        if (cancelPendingStartupHealthCheck()) {
            StartupCircuitBreaker.markStartupCleanlyAborted(appContext);
        }
        if (instanceRunning && EasyTierJNI.isNativeAvailable()) {
            stopNativeInstanceQuietly();
        }
        boolean changed = instanceRunning || lastAppliedConfigDigest != null;
        instanceRunning = false;
        lastKnownLocalVirtualIp = null;
        recentSnapshot = null;
        lastAppliedConfigDigest = null;
        lastAppliedRelayOnly = false;
        lastError = null;
        underlayTracker.clearDnsCache();
        peerProbes.clear();
        if (changed || !getConfig().enabled) {
            notifyListeners();
        }
    }

    private void notifyListeners() {
        mainHandler.post(() -> {
            for (StateListener listener : listeners) {
                listener.onEasyTierStateChanged();
            }
        });
    }
}
