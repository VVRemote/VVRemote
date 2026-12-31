package com.limelight.computers;

import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.UnknownHostException;
import java.util.LinkedList;
import java.util.Objects;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.locks.Lock;
import java.util.concurrent.locks.ReentrantLock;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.discovery.DiscoveryService;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierPollHelper;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.mdns.MdnsComputer;
import com.limelight.nvstream.mdns.MdnsDiscoveryListener;
import com.limelight.utils.NetHelper;
import com.limelight.utils.SafeServiceBinder;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.VibeEd25519IdentityManager;

import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Binder;
import android.os.Build;
import android.os.IBinder;
import android.os.SystemClock;

public class ComputerManagerService extends Service {
    private static final int SERVERINFO_POLLING_PERIOD_MS = 1500;
    private static final int MDNS_QUERY_PERIOD_MS = 1000;
    private static final int OFFLINE_POLL_TRIES = 3;
    private static final int INITIAL_POLL_TRIES = 1;
    private static final int POLL_DATA_TTL_MS = 30000;

    private final ComputerManagerBinder binder = new ComputerManagerBinder();

    private ComputerDatabaseManager dbManager;
    private final AtomicInteger dbRefCount = new AtomicInteger(0);

    private IdentityManager idManager;
    private final LinkedList<PollingTuple> pollingTuples = new LinkedList<>();
    private final ComputerMeshRoutes meshRoutes = new ComputerMeshRoutes(pollingTuples);
    private final ComputerStateHub stateHub = new ComputerStateHub(
            this, pollingTuples, meshRoutes, this::triggerImmediateDiscoveryScan);
    private final AtomicInteger activePolls = new AtomicInteger(0);
    private volatile boolean pollingActive = false;
    private volatile Thread discoveryLoopThread = null;
    private final Lock defaultNetworkLock = new ReentrantLock();

    private final Object discoveryReadyMonitor = new Object();
    private volatile DiscoveryService.DiscoveryBinder discoveryBinder;
    private final SafeServiceBinder<DiscoveryService.DiscoveryBinder> discoveryServiceBinder =
            new SafeServiceBinder<>(DiscoveryService.DiscoveryBinder.class, "ComputerManagerService->DiscoveryService",
                    new SafeServiceBinder.Listener<DiscoveryService.DiscoveryBinder>() {
                        @Override
                        public void onConnected(DiscoveryService.DiscoveryBinder privateBinder) {
                            synchronized (discoveryReadyMonitor) {
                                privateBinder.setListener(createDiscoveryListener());
                                discoveryBinder = privateBinder;
                                discoveryReadyMonitor.notifyAll();
                            }
                            if (pollingActive) privateBinder.startDiscovery(MDNS_QUERY_PERIOD_MS);
                        }

                        @Override
                        public void onDisconnected() {
                            synchronized (discoveryReadyMonitor) { discoveryBinder = null; }
                        }
                    });

    private final ComputerAppListPoller.HostBridge appListHostBridge = new ComputerAppListPoller.HostBridge() {
        @NonNull @Override public Context getContext() { return ComputerManagerService.this; }
        @NonNull @Override public String getUniqueId() { return idManager.getUniqueId(); }

        @Nullable
        @Override
        public Object resolveNetworkLock(@NonNull ComputerDetails details) {
            synchronized (pollingTuples) {
                for (PollingTuple tuple : pollingTuples) {
                    if (details.uuid != null && details.uuid.equals(tuple.computer.uuid)) return tuple.networkLock;
                }
            }
            return null;
        }

        @Override
        public void notifyComputerUpdated(@NonNull ComputerDetails details) {
            stateHub.broadcast(details);
        }
    };

    public static class ApplistPoller extends ComputerAppListPoller {
        public ApplistPoller(@NonNull ComputerDetails computer, @NonNull HostBridge hostBridge) {
            super(computer, hostBridge);
        }
    }

    private boolean runPoll(PollingTuple tuple, int offlineCount) throws InterruptedException {
        ComputerDetails details = tuple.computer;
        long generation = tuple.revision;
        int initialCost = details.meshRouteCost;
        activePolls.incrementAndGet();
        try {
            ComputerDetails result = parallelPollPc(details);
            synchronized (pollingTuples) {
                // A network change, a fresh discovery, or a replacement worker supersedes this round.
                if (tuple.revision != generation || tuple.thread != Thread.currentThread()) return true;
                if (result == null) {
                    int retries = details.state == ComputerDetails.State.ONLINE ? OFFLINE_POLL_TRIES
                            : details.state == ComputerDetails.State.UNKNOWN ? INITIAL_POLL_TRIES : 0;
                    if (offlineCount < retries) return false;
                    details.state = ComputerDetails.State.OFFLINE;
                    ComputerMeshRoutes.probeFailed(tuple, EasyTierController.getInstance(this), initialCost);
                } else {
                    details.update(result);
                    tuple.lastSuccessfulPollMs = SystemClock.elapsedRealtime();
                }
            }
            return publishComputer(details, false);
        } finally {
            activePolls.decrementAndGet();
        }
    }

    private boolean publishComputer(ComputerDetails details, boolean newPc) {
        if (!getLocalDatabaseReference()) return false;
        try {
            return persistAndNotify(details, newPc);
        } finally {
            releaseLocalDatabaseReference();
        }
    }

    private boolean persistAndNotify(ComputerDetails details, boolean newPc) {
        if (details.state == ComputerDetails.State.ONLINE) {
            EasyTierController etCtrl = EasyTierController.getInstance(this);
            boolean explicitlyCleared = details.uuid != null && etCtrl.isExplicitlyCleared(details.uuid);
            if (explicitlyCleared) {
                details.easyTierAddress = null;
            } else if (details.httpsPort > 0 && details.easyTierAddress != null) {
                etCtrl.resolveTunnelAddress(details);
            }

            ComputerAddressSanitizer.sanitizePersistedComputer(details, etCtrl);
            if (!newPc && !isTupleTracked(details)) return false;
            boolean lookupIfNew = details.easyTierAddress == null && details.remoteAddress == null
                    && details.activeAddress != null
                    && !NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(details.activeAddress.address);
            boolean saved = persistOnline(details, etCtrl, !lookupIfNew);
            if (lookupIfNew && !saved) {
                // Never hold the database lock over DNS/STUN. Recheck pairing and
                // merge with any row that appeared while the lookup was running.
                try {
                    InetAddress addr = InetAddress.getByName(details.activeAddress.address);
                    if (addr.isSiteLocalAddress()) populateExternalAddress(details);
                } catch (UnknownHostException ignored) {
                }
                ComputerAddressSanitizer.sanitizePersistedComputer(details, etCtrl);
                if (!isTupleTracked(details)) return false;
                persistOnline(details, etCtrl, true);
            }
        }

        if (!newPc || details.state == ComputerDetails.State.ONLINE) {
            stateHub.broadcast(details);
        }
        return true;
    }

    private boolean canRefreshSavedComputer(ComputerDetails details) {
        if (VibeHostDiscoveryBridge.isComputerPaired(this, details)) return true;
        // A suspended credential is unusable. Never persist unauthenticated
        // discovery data over the last trusted address or forget the profile.
        details.pairState = PairingManager.PairState.NOT_PAIRED;
        details.runningGameId = 0;
        details.rawAppList = null;
        return false;
    }

    private boolean persistOnline(ComputerDetails details, EasyTierController etCtrl, boolean allowInsert) {
        synchronized (ComputerDatabaseManager.WRITE_LOCK) {
            if (!canRefreshSavedComputer(details)) return true;
            boolean cleared = etCtrl.isExplicitlyCleared(details.uuid);
            if (cleared) details.easyTierAddress = null;
            return dbManager.saveComputer(details.uuid, allowInsert ? details : null, stored -> {
                stored.update(details);
                if (cleared) stored.easyTierAddress = null;
                ComputerAddressSanitizer.sanitizePersistedComputer(stored, etCtrl);
            });
        }
    }

    private Thread createPollingThread(final PollingTuple tuple) {
        Thread t = new Thread(() -> {
            int offlineCount = 0;
            while (!Thread.currentThread().isInterrupted() && pollingActive && tuple.thread == Thread.currentThread()) {
                try {
                    if (stateHub.shouldRunBackgroundProbes()
                            && (!tuple.vspPresencePushSubscribed || tuple.computer.state == ComputerDetails.State.UNKNOWN)) {
                        synchronized (tuple.networkLock) {
                            if (!runPoll(tuple, offlineCount)) {
                                LimeLog.warning(tuple.computer.name + " is offline (try " + offlineCount + ")");
                                offlineCount++;
                            } else {
                                offlineCount = 0;
                            }
                        }
                    }
                    Thread.sleep(tuple.computer.state == ComputerDetails.State.UNKNOWN ? 350 : SERVERINFO_POLLING_PERIOD_MS);
                } catch (InterruptedException e) {
                    break;
                }
            }
        }, "Polling thread for " + tuple.computer.name);
        return t;
    }

    private void triggerImmediateDiscoveryScan() {
        if (!stateHub.shouldRunBackgroundProbes()) return;
        if (pollingActive) meshRoutes.refresh(EasyTierController.getInstance(this), stateHub.asBroadcaster());
        EasyTierPollHelper.triggerAutoDiscovery(ComputerManagerService.this);
        VibeHostDiscoveryBridge.triggerAsyncLanDiscovery(ComputerManagerService.this, d -> {
            try {
                addComputerBlocking(d, true);
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            }
        });
    }

    private synchronized void ensureDiscoveryLoopRunning() {
        if (!pollingActive || (discoveryLoopThread != null && discoveryLoopThread.isAlive())) {
            return;
        }
        Thread loop = new Thread(() -> {
            while (!Thread.currentThread().isInterrupted() && pollingActive) {
                try {
                    triggerImmediateDiscoveryScan();
                    Thread.sleep(SERVERINFO_POLLING_PERIOD_MS);
                } catch (InterruptedException e) {
                    break;
                }
            }
        }, "CMS-VspDiscoveryLoop");
        loop.setDaemon(true);
        discoveryLoopThread = loop;
        loop.start();
    }

    public class ComputerManagerBinder extends Binder {
        public void startPolling(ComputerManagerListener listener) {
            meshRoutes.invalidate();
            stateHub.addSubscriber(listener);
            pollingActive = true;
            DiscoveryService.DiscoveryBinder disc = discoveryBinder;
            if (disc != null && stateHub.shouldRunBackgroundProbes()) {
                disc.startDiscovery(MDNS_QUERY_PERIOD_MS);
            }
            EasyTierController controller = EasyTierController.getInstance(ComputerManagerService.this);
            controller.syncAsync(false);
            EasyTierPollHelper.refreshRoutesSoon();
            boolean meshEnabled = controller.getConfig().isReadyToStart();

            synchronized (pollingTuples) {
                for (PollingTuple tuple : pollingTuples) {
                    if (!tuple.vspPresencePushSubscribed
                            && SystemClock.elapsedRealtime() - tuple.lastSuccessfulPollMs > POLL_DATA_TTL_MS) {
                        tuple.recheck(SystemClock.elapsedRealtime(), true, meshEnabled);
                    }

                    if (listener != null) {
                        listener.notifyComputerUpdated(tuple.computer);
                    }

                    if (tuple.thread == null || !tuple.thread.isAlive()) {
                        tuple.thread = createPollingThread(tuple);
                        tuple.thread.start();
                    }
                }
            }
            triggerImmediateDiscoveryScan();
            ensureDiscoveryLoopRunning();
        }

        @NonNull
        public java.util.List<ComputerDetails> snapshotComputers() {
            return stateHub.snapshotComputers();
        }

        public void waitForReady() {
            synchronized (discoveryReadyMonitor) {
                try {
                    int waits = 0;
                    while (discoveryBinder == null && discoveryServiceBinder.isBindRequested() && waits++ < 5) {
                        discoveryReadyMonitor.wait(1000);
                    }
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
        }

        public void waitForPollingStopped() {
            while (activePolls.get() != 0) {
                try {
                    Thread.sleep(250);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    return;
                }
            }
        }

        public boolean addComputerBlocking(ComputerDetails fakeDetails) throws InterruptedException { return ComputerManagerService.this.addComputerBlocking(fakeDetails, false); }

        public void removeComputer(ComputerDetails computer) { ComputerManagerService.this.removeComputer(computer); }

        public void stopPolling() {
            stopPolling(null);
        }

        public void stopPolling(@Nullable ComputerManagerListener target) {
            if (stateHub.removeSubscriber(target)) {
                stopAllPollingWorkers();
            }
        }

        public ApplistPoller createAppListPoller(ComputerDetails computer) { return new ApplistPoller(computer, appListHostBridge); }

        public String getUniqueId() { return idManager.getUniqueId(); }

        public ComputerDetails getComputer(String uuid) {
            synchronized (pollingTuples) {
                for (PollingTuple tuple : pollingTuples) {
                    if (uuid.equals(tuple.computer.uuid)) {
                        return tuple.computer;
                    }
                }
            }
            return null;
        }

        public void invalidateStateForComputer(String uuid) {
            if (uuid == null) return;
            synchronized (pollingTuples) {
                for (PollingTuple tuple : pollingTuples) {
                    if (uuid.equals(tuple.computer.uuid)) {
                        tuple.revision++;
                        tuple.vspPresencePushSubscribed = false;
                        tuple.computer.state = ComputerDetails.State.UNKNOWN;
                    }
                }
            }
        }

        public void upsertPairedVspComputer(@NonNull ComputerDetails paired) {
            if (paired.uuid == null || paired.uuid.isEmpty()) return;
            addTuple(paired);
            if (getLocalDatabaseReference()) {
                try {
                    EasyTierController etCtrl = EasyTierController.getInstance(ComputerManagerService.this);
                    ComputerAddressSanitizer.sanitizePersistedComputer(paired, etCtrl);
                    dbManager.updateComputer(paired);
                } finally {
                    releaseLocalDatabaseReference();
                }
            }
            stateHub.broadcast(paired);
        }

        public void unpairVspComputer(@NonNull ComputerDetails target) {
            VibeHostDiscoveryBridge.forgetComputer(ComputerManagerService.this, target);
            if (getLocalDatabaseReference()) {
                try {
                    dbManager.deleteComputer(target);
                } finally {
                    releaseLocalDatabaseReference();
                }
            }
            ComputerDetails updated = null;
            synchronized (pollingTuples) {
                for (PollingTuple tuple : pollingTuples) {
                    if (tuple.computer == target || Objects.equals(tuple.computer.uuid, target.uuid)) {
                        tuple.vspPresencePushSubscribed = false;
                        tuple.computer.pairState = PairingManager.PairState.NOT_PAIRED;
                        updated = tuple.computer;
                        break;
                    }
                }
            }
            stateHub.broadcast(updated != null ? updated : target);
        }

        /** Event-driven VSP/1 Presence push ingress (`vsp.presence.v1`). */
        public void applyVspPresenceSnapshot(
                @NonNull String uuid,
                boolean subscriptionActive,
                boolean online,
                int runningAppId
        ) {
            ComputerDetails updated = null;
            synchronized (pollingTuples) {
                for (PollingTuple tuple : pollingTuples) {
                    if (uuid.equals(tuple.computer.uuid)) {
                        tuple.revision++;
                        tuple.vspPresencePushSubscribed = subscriptionActive;
                        tuple.computer.state = online ? ComputerDetails.State.ONLINE : ComputerDetails.State.OFFLINE;
                        tuple.computer.meshStage = ComputerDetails.MeshStage.NONE;
                        if (online) {
                            boolean denied = com.limelight.vibe.VibeEd25519IdentityManager
                                    .requiresPairing(ComputerManagerService.this, uuid);
                            tuple.computer.pairState = denied ? PairingManager.PairState.NOT_PAIRED
                                    : PairingManager.PairState.PAIRED;
                            tuple.computer.runningGameId = denied ? 0 : Math.max(0, runningAppId);
                            tuple.lastSuccessfulPollMs = SystemClock.elapsedRealtime();
                        }
                        updated = tuple.computer;
                        break;
                    }
                }
            }
            stateHub.broadcast(updated);
        }

        public void updateComputerEasyTierAddress(final String uuid, final ComputerDetails.AddressTuple rawEasyTierAddress) {
            if (uuid == null || uuid.isEmpty()) {
                return;
            }
            EasyTierController etCtrl = EasyTierController.getInstance(ComputerManagerService.this);
            final ComputerDetails.AddressTuple easyTierAddress =
                    ComputerAddressSanitizer.sanitizeEasyTierEndpoint(rawEasyTierAddress, etCtrl);
            synchronized (pollingTuples) {
                for (PollingTuple tuple : pollingTuples) {
                    if (uuid.equals(tuple.computer.uuid)) {
                        tuple.revision++;
                        tuple.computer.easyTierAddress = easyTierAddress;
                        break;
                    }
                }
            }
            new Thread(() -> {
                if (!getLocalDatabaseReference()) {
                    return;
                }
                try {
                    // Change just this address on the latest saved row. A delayed
                    // edit must not restore a deleted row or stale pairing fields.
                    dbManager.saveComputer(uuid, null, target -> {
                        target.easyTierAddress = easyTierAddress;
                        ComputerAddressSanitizer.sanitizePersistedComputer(target, etCtrl);
                    });
                } catch (Throwable t) {
                    LimeLog.error(LogSubsystem.STORAGE, "DB_UPDATE_ET_ADDR_ERR",
                            "Failed persisting EasyTier virtual IP update", t);
                } finally {
                    releaseLocalDatabaseReference();
                }
            }, "CMS-PersistEasyTierAddr").start();
        }
    }

    private void stopAllPollingWorkers() {
        DiscoveryService.DiscoveryBinder disc = discoveryBinder;
        if (disc != null) {
            disc.stopDiscovery();
        }
        pollingActive = false;
        meshRoutes.invalidate();
        Thread discLoop = discoveryLoopThread;
        discoveryLoopThread = null;
        if (discLoop != null) {
            discLoop.interrupt();
        }
        synchronized (pollingTuples) {
            for (PollingTuple tuple : pollingTuples) {
                if (tuple.thread != null) {
                    tuple.thread.interrupt();
                    tuple.thread = null;
                }
            }
        }
    }

    @Override
    public boolean onUnbind(Intent intent) {
        stateHub.clearAllSubscribers();
        stopAllPollingWorkers();
        return false;
    }

    private void populateExternalAddress(ComputerDetails details) {
        ComputerManagerDiscoveryHelper.populateExternalAddress(this, defaultNetworkLock, details);
    }

    private MdnsDiscoveryListener createDiscoveryListener() {
        return ComputerManagerDiscoveryHelper.createDiscoveryListener(this, defaultNetworkLock);
    }

    private boolean isTupleTracked(ComputerDetails details) {
        synchronized (pollingTuples) {
            for (PollingTuple t : pollingTuples) {
                if (t.computer == details || Objects.equals(t.computer.uuid, details.uuid)) return true;
            }
        }
        return false;
    }

    private void addTuple(ComputerDetails details) {
        LinkedList<String> staleUuidsToDelete = new LinkedList<>();
        synchronized (pollingTuples) {
            PollingTuple matched = null;
            for (PollingTuple tuple : pollingTuples) {
                if (tuple.computer == details || Objects.equals(tuple.computer.uuid, details.uuid)) {
                    matched = tuple;
                    break;
                }
            }
            for (java.util.Iterator<PollingTuple> it = pollingTuples.iterator(); it.hasNext(); ) {
                PollingTuple tuple = it.next();
                if (tuple == matched || !VibeHostDiscoveryBridge.matchesDiscoveredComputer(tuple.computer, details)) continue;
                boolean legacyGhost = !VibeHostDiscoveryBridge.isVspNativeOnlyComputer(details)
                        || !VibeHostDiscoveryBridge.isVspNativeOnlyComputer(tuple.computer);
                if (matched == null && legacyGhost && VibeHostDiscoveryBridge.isComputerPaired(this, tuple.computer)
                        && !VibeHostDiscoveryBridge.isComputerPaired(this, details)) return;
                if (matched == null) {
                    if (tuple.computer.uuid != null && !tuple.computer.uuid.equals(details.uuid)) staleUuidsToDelete.add(tuple.computer.uuid);
                    matched = tuple;
                } else {
                    if (tuple.thread != null) { tuple.thread.interrupt(); tuple.thread = null; }
                    if (tuple.computer.uuid != null) staleUuidsToDelete.add(tuple.computer.uuid);
                    it.remove();
                }
            }
            if (matched != null) {
                matched.revision++;
                matched.computer.update(details);
                if (pollingActive && matched.thread == null) { matched.thread = createPollingThread(matched); matched.thread.start(); }
            } else if (!isTupleTracked(details)) {
                PollingTuple tuple = new PollingTuple(details, null);
                if (pollingActive) tuple.thread = createPollingThread(tuple);
                pollingTuples.add(tuple);
                if (tuple.thread != null) tuple.thread.start();
            }
        }
        for (String staleUuid : staleUuidsToDelete) {
            if (!getLocalDatabaseReference()) break;
            try {
                if (!VibeEd25519IdentityManager.requiresPairing(this, staleUuid)) {
                    dbManager.removeDiscoveryRow(staleUuid);
                }
            } finally { releaseLocalDatabaseReference(); }
        }
    }

    public boolean addComputerBlocking(ComputerDetails fakeDetails) throws InterruptedException { return addComputerBlocking(fakeDetails, false); }

    public boolean addComputerBlocking(ComputerDetails fakeDetails, boolean fromAutoDiscovery) throws InterruptedException {
        EasyTierController etCtrl = EasyTierController.getInstance(this);
        fakeDetails.easyTierAddress = ComputerAddressSanitizer.sanitizeEasyTierEndpoint(fakeDetails.easyTierAddress, etCtrl);
        ComputerDetails found = parallelPollPc(fakeDetails);
        if (found == null || Thread.currentThread().isInterrupted()) return false;
        fakeDetails.update(found);
        boolean cleared = fakeDetails.uuid != null && etCtrl.isExplicitlyCleared(fakeDetails.uuid);
        if (fromAutoDiscovery && cleared && found.easyTierAddress != null) return false;
        if (cleared) fakeDetails.easyTierAddress = null;
        synchronized (pollingTuples) {
            for (PollingTuple tuple : pollingTuples) {
                if (!Objects.equals(tuple.computer.uuid, fakeDetails.uuid)) continue;
                if (!mergeDiscovery(tuple.computer, fakeDetails, cleared)) return false;
                break;
            }
        }
        if (found.easyTierAddress != null && !cleared) {
            etCtrl.bindComputerVirtualIp(fakeDetails.uuid, found.easyTierAddress.address, found.easyTierAddress.port);
        }
        // The successful probe already established identity. A second network round here used to
        // re-probe stale addresses and could throw away the only successful mesh response.
        addTuple(fakeDetails);
        return publishComputer(fakeDetails, true);
    }

    static boolean mergeDiscovery(ComputerDetails prior, ComputerDetails found, boolean cleared) {
        if (!Objects.equals(prior.uuid, found.uuid)) return false;
        if (found.easyTierAddress != null && prior.pairState == PairingManager.PairState.PAIRED
                && found.pairState != PairingManager.PairState.PAIRED) return false;
        found.serverCert = prior.serverCert;
        VibeHostDiscoveryBridge.mergeExistingComputerIntoDiscovered(prior, found);
        if (!cleared && found.easyTierAddress == null) found.easyTierAddress = prior.easyTierAddress;
        if (found.localAddress == null) found.localAddress = prior.localAddress;
        return true;
    }

    public void removeComputer(ComputerDetails computer) {
        VibeHostDiscoveryBridge.forgetComputer(this, computer);
        EasyTierController etCtrl = EasyTierController.getInstance(this);
        if (computer.uuid != null) {
            etCtrl.bindComputerVirtualIp(computer.uuid, null, 0, 0, true);
        }
        etCtrl.resetDiscoveredPeerCache();
        if (!getLocalDatabaseReference()) {
            return;
        }

        dbManager.deleteComputer(computer);

        synchronized (pollingTuples) {
            for (PollingTuple tuple : pollingTuples) {
                if (Objects.equals(tuple.computer.uuid, computer.uuid)
                        || VibeHostDiscoveryBridge.sharesPrimaryHostIp(tuple.computer, computer)) {
                    if (tuple.thread != null) {
                        tuple.thread.interrupt();
                        tuple.thread = null;
                    }
                    pollingTuples.remove(tuple);
                    break;
                }
            }
        }
        releaseLocalDatabaseReference();
        if (pollingActive) {
            triggerImmediateDiscoveryScan();
        }
    }

    private boolean getLocalDatabaseReference() {
        while (true) {
            int current = dbRefCount.get();
            if (current <= 0) return false;
            if (dbRefCount.compareAndSet(current, current + 1)) return true;
        }
    }

    private void releaseLocalDatabaseReference() {
        if (dbRefCount.decrementAndGet() == 0) dbManager.close();
    }

    private ComputerDetails parallelPollPc(ComputerDetails details) throws InterruptedException { return ParallelComputerPoller.parallelPollPc(this, idManager, details); }


    @Override
    public void onCreate() {
        discoveryServiceBinder.bind(this, new Intent(this, DiscoveryService.class),
                Service.BIND_AUTO_CREATE);

        idManager = new IdentityManager(this);
        dbManager = new ComputerDatabaseManager(this);
        dbRefCount.set(1);

        if (!getLocalDatabaseReference()) {
            return;
        }

        EasyTierController etCtrl = EasyTierController.getInstance(this);
        for (ComputerDetails computer : dbManager.getAllComputers()) {
            if (!canRefreshSavedComputer(computer)) {
                if (VibeEd25519IdentityManager.requiresPairing(this, computer.uuid)) {
                    ComputerAddressSanitizer.sanitizePersistedComputer(computer, etCtrl);
                    addTuple(computer);
                }
                continue;
            }
            com.limelight.profiles.DeviceStreamSettings.migrateExistingPair(this, computer.uuid);
            boolean dirty = false;
            if (computer.easyTierAddress != null && etCtrl.isExplicitlyCleared(computer.uuid)) {
                computer.easyTierAddress = null;
                dirty = true;
            }
            if (ComputerAddressSanitizer.sanitizePersistedComputer(computer, etCtrl)) {
                dirty = true;
            }
            if (dirty) {
                dbManager.updateComputer(computer);
            }
            addTuple(computer);
        }
        releaseLocalDatabaseReference();
        stateHub.installSystemObservers();
    }

    @Override
    public void onDestroy() {
        stateHub.teardownSystemObservers();
        discoveryServiceBinder.unbind(this);
        discoveryBinder = null;
        releaseLocalDatabaseReference();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) { return binder; }
}
