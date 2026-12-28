package com.limelight.computers;

import android.content.Context;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.binding.PlatformBinding;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.utils.CacheHelper;
import com.limelight.utils.ServerHelper;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.io.OutputStream;
import java.io.StringReader;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Modularized background application-list poller with raw XML deduplication and disk cache persistence.
 */
public class ComputerAppListPoller {
    private static final int APPLIST_POLLING_PERIOD_MS = 30000;
    private static final int VSP_CATALOG_POLL_MS = 5000;
    private static final int APPLIST_FAILED_POLLING_RETRY_MS = 2000;
    private static final int EMPTY_LIST_THRESHOLD = 3;

    public interface HostBridge {
        @NonNull Context getContext();
        @NonNull String getUniqueId();
        @Nullable Object resolveNetworkLock(@NonNull ComputerDetails details);
        void notifyComputerUpdated(@NonNull ComputerDetails details);
    }

    private volatile Thread thread;
    private final ComputerDetails computer;
    private final HostBridge hostBridge;
    private final Object pollEvent = new Object();
    private boolean receivedAppList = false;
    private String lastDispatchedRawAppList = null;
    private boolean refreshRequested;
    private final AtomicBoolean reportNext = new AtomicBoolean();
    private volatile Runnable onFailure;

    public ComputerAppListPoller(@NonNull ComputerDetails computer, @NonNull HostBridge hostBridge) {
        this.computer = computer;
        this.hostBridge = hostBridge;
    }

    public void pollNow() {
        synchronized (pollEvent) {
            refreshRequested = true;
            reportNext.set(true);
            pollEvent.notifyAll();
        }
    }

    public void setOnFailure(@Nullable Runnable listener) {
        onFailure = listener;
    }

    private boolean current() {
        return thread == Thread.currentThread() && !Thread.currentThread().isInterrupted();
    }

    private void failed() {
        reportNext.set(true);
        Runnable listener = onFailure;
        if (listener != null && current()) listener.run();
    }

    private boolean waitPollingDelay() {
        try {
            synchronized (pollEvent) {
                int interval = VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer)
                        ? VSP_CATALOG_POLL_MS : APPLIST_POLLING_PERIOD_MS;
                if (current() && !refreshRequested) {
                    pollEvent.wait(receivedAppList ? interval : APPLIST_FAILED_POLLING_RETRY_MS);
                }
                refreshRequested = false;
            }
        } catch (InterruptedException e) {
            return false;
        }
        return current();
    }

    public synchronized void start() {
        if (thread != null && thread.isAlive()) { pollNow(); return; }
        Thread worker = new Thread(() -> {
            int emptyAppListResponses = 0;
            do {
                if (!current()) break;
                if (computer.state != ComputerDetails.State.ONLINE
                        || computer.pairState != PairingManager.PairState.PAIRED
                        || VibeEd25519IdentityManager.requiresPairing(hostBridge.getContext(), computer.uuid)) {
                    if (computer.state != ComputerDetails.State.UNKNOWN) {
                        hostBridge.notifyComputerUpdated(computer);
                    }
                    continue;
                }
                if (computer.uuid == null) {
                    continue;
                }
                if (VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer)) {
                    VspAppCatalog catalog = VspAppCatalog.fetch(hostBridge.getContext(), computer);
                    if (!current()) break;
                    if (catalog == null) {
                        // A desktop shortcut is a UI fallback, never an authoritative catalog.
                        failed();
                        continue;
                    }
                    publish(catalog.xml, catalog.running);
                    continue;
                }

                Object netLock = hostBridge.resolveNetworkLock(computer);
                try {
                    Context ctx = hostBridge.getContext();
                    NvHTTP http = new NvHTTP(
                            ServerHelper.getCurrentAddressFromComputer(computer),
                            computer.httpsPort,
                            hostBridge.getUniqueId(),
                            computer.serverCert,
                            PlatformBinding.getCryptoProvider(ctx)
                    );

                    final String appList;
                    if (netLock != null) {
                        synchronized (netLock) {
                            appList = http.getAppListRaw();
                        }
                    } else {
                        appList = http.getAppListRaw();
                    }

                    if (!current()) break;
                    if (appList == null || appList.isEmpty()) {
                        failed();
                        continue;
                    }

                    if (receivedAppList && appList.equals(lastDispatchedRawAppList)) {
                        emptyAppListResponses = 0;
                        publish(appList, null);
                        continue;
                    }

                    List<NvApp> list = NvHTTP.getAppListByReader(new StringReader(appList));
                    if (list.isEmpty()) {
                        LimeLog.warning("Empty app list received from " + computer.uuid);
                        emptyAppListResponses++;
                    }
                    if (!list.isEmpty() || emptyAppListResponses >= EMPTY_LIST_THRESHOLD) {
                        emptyAppListResponses = 0;
                        publish(appList, null);
                    }
                } catch (IOException | XmlPullParserException | NumberFormatException error) {
                    failed();
                }
            } while (waitPollingDelay());
        }, "App list polling thread for " + computer.name);
        this.thread = worker;
        worker.start();
    }

    private void publish(String xml, @Nullable Integer running) {
        Context ctx = hostBridge.getContext();
        if (!current() || computer.state != ComputerDetails.State.ONLINE
                || computer.pairState != PairingManager.PairState.PAIRED
                || VibeEd25519IdentityManager.requiresPairing(ctx, computer.uuid)) return;
        boolean changed = !xml.equals(lastDispatchedRawAppList);
        boolean runningChanged = running != null && computer.runningGameId != running;
        if (changed) {
            try (OutputStream out = CacheHelper.openCacheFileForOutput(ctx.getCacheDir(), "applist", computer.uuid)) {
                CacheHelper.writeStringToOutputStream(out, xml);
            } catch (IOException ignored) {
                // Disk caching is optional. Still deliver the received catalog.
            }
            if (!current()) return;
            lastDispatchedRawAppList = xml;
        }
        if (running != null) computer.runningGameId = running;
        computer.rawAppList = xml;
        receivedAppList = true;
        // A retry returning an unchanged catalog also ends the waiting state.
        if (reportNext.getAndSet(false) || changed || runningChanged) hostBridge.notifyComputerUpdated(computer);
    }

    public synchronized void stop() {
        Thread current = thread;
        if (current != null) {
            current.interrupt();
            thread = null;
        }
    }
}
