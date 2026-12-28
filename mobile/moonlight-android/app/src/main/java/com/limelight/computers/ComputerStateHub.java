package com.limelight.computers;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.os.Build;
import android.os.SystemClock;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.StreamResume;
import com.limelight.LimeLog;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierPollHelper;
import com.limelight.nvstream.http.ComputerDetails;

import java.util.ArrayList;
import java.util.List;
import java.util.Objects;
import java.util.concurrent.CopyOnWriteArraySet;

/**
 * Multi-subscriber computer state broadcaster, authoritative snapshot provider, and
 * {@link EasyTierController} / OS default-network reactivity hub for {@link ComputerManagerService}.
 */
final class ComputerStateHub {
    private final Context context;
    private final List<PollingTuple> pollingTuples;
    private final ComputerMeshRoutes meshRoutes;
    private final Runnable triggerDiscoveryScan;
    private final CopyOnWriteArraySet<ComputerManagerListener> subscribers = new CopyOnWriteArraySet<>();
    private final ComputerManagerListener broadcaster = this::broadcast;
    @Nullable private ConnectivityManager.NetworkCallback networkCallback;
    @Nullable private EasyTierController.StateListener easyTierListener;

    ComputerStateHub(
            @NonNull Context context,
            @NonNull List<PollingTuple> pollingTuples,
            @NonNull ComputerMeshRoutes meshRoutes,
            @NonNull Runnable triggerDiscoveryScan
    ) {
        this.context = context;
        this.pollingTuples = pollingTuples;
        this.meshRoutes = meshRoutes;
        this.triggerDiscoveryScan = triggerDiscoveryScan;
    }

    @NonNull
    ComputerManagerListener asBroadcaster() {
        return broadcaster;
    }

    boolean hasSubscribers() {
        return !subscribers.isEmpty();
    }

    boolean shouldRunBackgroundProbes() {
        return !subscribers.isEmpty() && !StreamResume.blocksDiscovery();
    }

    void addSubscriber(@Nullable ComputerManagerListener listener) {
        if (listener != null) {
            subscribers.add(listener);
        }
    }

    /** Removes one subscriber; returns {@code true} when zero subscribers remain. */
    boolean removeSubscriber(@Nullable ComputerManagerListener listener) {
        if (listener != null) {
            subscribers.remove(listener);
        } else {
            subscribers.clear();
        }
        return subscribers.isEmpty();
    }

    void clearAllSubscribers() {
        subscribers.clear();
    }

    void broadcast(@Nullable ComputerDetails details) {
        if (details == null) return;
        for (ComputerManagerListener sub : subscribers) {
            sub.notifyComputerUpdated(details);
        }
    }

    @NonNull
    List<ComputerDetails> snapshotComputers() {
        synchronized (pollingTuples) {
            List<ComputerDetails> list = new ArrayList<>(pollingTuples.size());
            for (PollingTuple tuple : pollingTuples) {
                list.add(tuple.computer);
            }
            return list;
        }
    }

    void installSystemObservers() {
        final EasyTierController etCtrl = EasyTierController.getInstance(context);
        easyTierListener = () -> onEasyTierStateChanged(etCtrl);
        etCtrl.addStateListener(easyTierListener);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            final ConnectivityManager connMgr =
                    (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
            networkCallback = new ConnectivityManager.NetworkCallback() {
                private Network current;

                @Override
                public void onAvailable(@NonNull Network network) {
                    if (network.equals(current)) return;
                    current = network;
                    meshRoutes.invalidate();
                    LimeLog.info("Resetting PC state for new available network");
                    LinkProperties lp = connMgr != null ? connMgr.getLinkProperties(network) : null;
                    EasyTierController controller = EasyTierController.getInstance(context);
                    controller.onDefaultNetworkAvailable(network.getNetworkHandle(), lp);
                    boolean meshEnabled = controller.getConfig().isReadyToStart();
                    synchronized (pollingTuples) {
                        for (PollingTuple tuple : pollingTuples) {
                            tuple.revision++;
                            tuple.recheck(SystemClock.elapsedRealtime(), false, meshEnabled);
                            tuple.vspPresencePushSubscribed = false;
                            broadcast(tuple.computer);
                        }
                    }
                    EasyTierPollHelper.refreshRoutesSoon();
                    if (shouldRunBackgroundProbes()) {
                        triggerDiscoveryScan.run();
                    }
                }

                @Override
                public void onLinkPropertiesChanged(@NonNull Network network, @NonNull LinkProperties lp) {
                    if (!network.equals(current)) return;
                    EasyTierController.getInstance(context).onDefaultLinkPropertiesChanged(lp);
                }

                @Override
                public void onLost(@NonNull Network network) {
                    if (!network.equals(current)) return;
                    current = null;
                    meshRoutes.invalidate();
                    LimeLog.info("Offlining PCs due to network loss");
                    synchronized (pollingTuples) {
                        for (PollingTuple tuple : pollingTuples) {
                            tuple.revision++;
                            tuple.computer.state = ComputerDetails.State.OFFLINE;
                            tuple.computer.meshRouteCost = 0;
                            tuple.computer.meshStage = ComputerDetails.MeshStage.NONE;
                            broadcast(tuple.computer);
                        }
                    }
                }
            };
            if (connMgr != null) {
                connMgr.registerDefaultNetworkCallback(networkCallback);
            }
        }
    }

    void teardownSystemObservers() {
        if (easyTierListener != null) {
            EasyTierController.getInstance(context).removeStateListener(easyTierListener);
            easyTierListener = null;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N && networkCallback != null) {
            ConnectivityManager connMgr =
                    (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (connMgr != null) {
                try {
                    connMgr.unregisterNetworkCallback(networkCallback);
                } catch (IllegalArgumentException ignored) {
                }
            }
            networkCallback = null;
        }
    }

    private void onEasyTierStateChanged(@NonNull EasyTierController controller) {
        meshRoutes.invalidate();
        boolean meshReady = controller.getConfig().isReadyToStart();
        if (!meshReady) {
            List<ComputerDetails> updated = new ArrayList<>();
            synchronized (pollingTuples) {
                for (PollingTuple tuple : pollingTuples) {
                    ComputerDetails d = tuple.computer;
                    boolean hadMesh = d.meshRouteCost != 0
                            || d.meshStage != ComputerDetails.MeshStage.NONE
                            || (d.easyTierAddress != null && Objects.equals(d.activeAddress, d.easyTierAddress));
                    if (!hadMesh) continue;
                    tuple.revision++;
                    tuple.vspPresencePushSubscribed = false;
                    tuple.lastSuccessfulPollMs = 0L;
                    d.meshRouteCost = 0;
                    d.meshStage = ComputerDetails.MeshStage.NONE;
                    if (d.easyTierAddress != null && Objects.equals(d.activeAddress, d.easyTierAddress)) {
                        if (d.localAddress != null) {
                            d.activeAddress = d.localAddress;
                        }
                        d.state = ComputerDetails.State.UNKNOWN;
                    }
                    updated.add(d);
                }
            }
            for (ComputerDetails d : updated) {
                broadcast(d);
            }
        }
        if (shouldRunBackgroundProbes()) {
            EasyTierPollHelper.refreshRoutesSoon();
            triggerDiscoveryScan.run();
        }
    }
}
