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
import com.limelight.vibe.VibeHostDiscoveryBridge;

import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.io.OutputStream;
import java.io.StringReader;
import java.util.List;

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

    public ComputerAppListPoller(@NonNull ComputerDetails computer, @NonNull HostBridge hostBridge) {
        this.computer = computer;
        this.hostBridge = hostBridge;
    }

    public void pollNow() {
        synchronized (pollEvent) {
            pollEvent.notifyAll();
        }
    }

    private boolean waitPollingDelay() {
        try {
            synchronized (pollEvent) {
                int interval = VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer)
                        ? VSP_CATALOG_POLL_MS : APPLIST_POLLING_PERIOD_MS;
                pollEvent.wait(receivedAppList ? interval : APPLIST_FAILED_POLLING_RETRY_MS);
            }
        } catch (InterruptedException e) {
            return false;
        }
        Thread current = thread;
        return current == Thread.currentThread() && !current.isInterrupted();
    }

    public synchronized void start() {
        if (thread != null && thread.isAlive()) { pollNow(); return; }
        Thread worker = new Thread(() -> {
            int emptyAppListResponses = 0;
            do {
                if (computer.state != ComputerDetails.State.ONLINE
                        || computer.pairState != PairingManager.PairState.PAIRED) {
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
                    if (thread != Thread.currentThread() || Thread.currentThread().isInterrupted()) break;
                    if (catalog == null && (receivedAppList || computer.rawAppList != null)) continue;
                    String vspXml = catalog == null ? VibeHostDiscoveryBridge.SYNTHETIC_DESKTOP_APPLIST_XML : catalog.xml;
                    boolean changed = !vspXml.equals(lastDispatchedRawAppList);
                    boolean runningChanged = catalog != null && computer.runningGameId != catalog.running;
                    if (catalog != null) computer.runningGameId = catalog.running;
                    if (catalog == null) {
                        // A failed lookup must never replace the persisted list with Desktop.
                        computer.rawAppList = vspXml;
                        hostBridge.notifyComputerUpdated(computer);
                        continue;
                    }
                    if (!receivedAppList || changed) {
                        try (OutputStream cacheOut = CacheHelper.openCacheFileForOutput(
                                hostBridge.getContext().getCacheDir(), "applist", computer.uuid)) {
                            CacheHelper.writeStringToOutputStream(cacheOut, vspXml);
                        } catch (IOException ignored) {
                        }
                        computer.rawAppList = vspXml;
                        lastDispatchedRawAppList = vspXml;
                        receivedAppList = true;
                    }
                    if (changed || runningChanged) hostBridge.notifyComputerUpdated(computer);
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

                    if (appList == null || appList.isEmpty()) {
                        LimeLog.warning("Null or empty raw app list received from " + computer.uuid);
                        continue;
                    }

                    if (receivedAppList && appList.equals(lastDispatchedRawAppList)) {
                        computer.rawAppList = appList;
                        continue;
                    }

                    List<NvApp> list = NvHTTP.getAppListByReader(new StringReader(appList));
                    if (list.isEmpty()) {
                        LimeLog.warning("Empty app list received from " + computer.uuid);
                        emptyAppListResponses++;
                    }
                    if (!list.isEmpty() || emptyAppListResponses >= EMPTY_LIST_THRESHOLD) {
                        try (OutputStream cacheOut = CacheHelper.openCacheFileForOutput(
                                ctx.getCacheDir(), "applist", computer.uuid)) {
                            CacheHelper.writeStringToOutputStream(cacheOut, appList);
                        } catch (IOException ignored) {
                        }

                        if (!list.isEmpty()) {
                            emptyAppListResponses = 0;
                        }

                        computer.rawAppList = appList;
                        lastDispatchedRawAppList = appList;
                        receivedAppList = true;

                        if (thread != null) {
                            hostBridge.notifyComputerUpdated(computer);
                        }
                    }
                } catch (IOException | XmlPullParserException ignored) {
                }
            } while (waitPollingDelay());
        }, "App list polling thread for " + computer.name);
        this.thread = worker;
        worker.start();
    }

    public synchronized void stop() {
        Thread current = thread;
        if (current != null) {
            current.interrupt();
            thread = null;
        }
    }
}
