package com.limelight.vibe;

import android.app.Activity;
import android.os.SystemClock;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.R;

import java.util.concurrent.atomic.AtomicInteger;

/**
 * Bounded auto-reconnect and link-stall handover helper for {@link VibeSessionCoordinator}.
 *
 * <p>On peer unresponsiveness ({@code >= 3s}), shows the shared recovery status and triggers
 * background path handover. On QUIC session loss, drops the stale local handle WITHOUT sending
 * {@code NOTICE_CLIENT_TEARDOWN} (so the remote host preserves its virtual display and privacy
 * curtain) and retries session recovery for up to {@code 12s} before surfacing a terminal
 * disconnect notification.</p>
 */
final class VibeSessionReconnectController {

    private static final long RECONNECT_BUDGET_MS = 12_000L;
    private static final long RECONNECT_RETRY_INTERVAL_MS = 1_200L;

    private final Activity activity;
    private final Object lock = new Object();
    private volatile boolean reconnecting = false;
    private final AtomicInteger stallProbe = new AtomicInteger();
    private volatile boolean hostUpdating;
    private static final long UPDATE_BUDGET_MS = 90_000;
    @Nullable private Thread activeReconnectThread;
    @NonNull private volatile String lastPinnedServerPubKeyHex = "";
    private volatile int lastEffectiveAppId = 1;
    @Nullable private volatile Runnable onDisconnectedListener;
    @Nullable private volatile Runnable onHostDisconnectedListener;
    @Nullable private volatile Runnable onRecoveredListener;
    @Nullable private volatile Runnable onReconnectingNoticeListener;

    VibeSessionReconnectController(@NonNull Activity activity) {
        this.activity = activity;
    }

    boolean isReconnecting() { return reconnecting; }
    boolean isHostUpdating() { return hostUpdating; }

    VibeVideoReceiveLoop.TransportEventsListener events(VibeSessionCoordinator coord,
            VibeDirectPathBootstrapper bootstrap, java.util.function.BooleanSupplier test) {
        return new VibeVideoReceiveLoop.TransportEventsListener() {
            @Override public void onTransportStalled(long h) {
                VibeSessionReconnectController.this.onTransportStalled(coord, h);
            }
            @Override public void onTransportRecovered(long h) { onRecovered(coord, h); }
            @Override public void onDisplayUnavailable(long h) {
                endHostSession(coord, h, test.getAsBoolean(), R.string.vibe_display_unavailable);
            }
            @Override public void onHostDisconnected(long h) {
                VibeSessionReconnectController.this.onHostDisconnected(coord, h, test.getAsBoolean());
            }
            @Override public void onTransportLost(long h) {
                VibeSessionReconnectController.this.onTransportLost(coord, bootstrap, h, test.getAsBoolean(), false);
            }
            @Override public void onHostUpdating(long h) {
                VibeSessionReconnectController.this.onTransportLost(coord, bootstrap, h, test.getAsBoolean(), true);
            }
        };
    }

    void setOnDisconnectedListener(@Nullable Runnable listener) {
        this.onDisconnectedListener = listener;
    }

    void setHostDisconnectedListener(@Nullable Runnable listener) { onHostDisconnectedListener = listener; }
    void recover(VibeSessionCoordinator coord, long handle, VibeVideoReceiveLoop loop,
                 VibeDirectPathBootstrapper bootstrap, boolean test) {
        if (handle <= 0 || coord.isClosed() || reconnecting || coord.getActiveVspClientHandle() != handle) return;
        new Thread(() -> {
            if (coord.isClosed() || reconnecting || coord.getActiveVspClientHandle() != handle) return;
            if (loop.stopFor(handle)) onTransportLost(coord, bootstrap, handle, test, false);
        }, "Vsp-RecoverSession").start();
    }
    void setRecoveredListener(@Nullable Runnable listener) { onRecoveredListener = listener; }

    void onRecovered(@NonNull VibeSessionCoordinator coord, long handle) {
        Runnable listener = onRecoveredListener;
        if (handle > 0 && handle == coord.getActiveVspClientHandle() && !coord.isClosed()) {
            stallProbe.set(0);
            if (listener != null) listener.run();
        }
    }

    void setOnReconnectingNoticeListener(@Nullable Runnable listener) {
        this.onReconnectingNoticeListener = listener;
    }

    void notifyDisconnected(@NonNull VibeSessionCoordinator coord) {
        if (coord.isClosed()) return;
        Runnable listener = onDisconnectedListener;
        if (listener != null) listener.run();
        else activity.runOnUiThread(activity::finish);
    }

    void recordSessionTarget(@NonNull String pinnedHex, int appId) {
        this.lastPinnedServerPubKeyHex = pinnedHex;
        this.lastEffectiveAppId = appId;
    }

    void cancel() {
        stallProbe.set(0);
        final Thread toInterrupt;
        synchronized (lock) {
            reconnecting = false;
            hostUpdating = false;
            toInterrupt = activeReconnectThread;
            activeReconnectThread = null;
        }
        if (toInterrupt != null) {
            toInterrupt.interrupt();
        }
    }

    private void showReconnecting() {
        Runnable listener = onReconnectingNoticeListener;
        if (listener != null) listener.run();
    }

    void onTransportStalled(
            @NonNull VibeSessionCoordinator coord,
            long stalledHandle
    ) {
        if (coord.isClosed() || stalledHandle <= 0L || stalledHandle != coord.getActiveVspClientHandle()) {
            return;
        }
        int ticket = coord.handovers.begin();
        stallProbe.set(ticket);
        showReconnecting();
        Thread probe = new Thread(() -> {
            if (stallProbe.get() != ticket || !coord.handovers.current(stalledHandle, ticket)) return;
            String ep = coord.resolveEndpointForHandover();
            if (stallProbe.compareAndSet(ticket, 0)) {
                coord.handovers.apply(stalledHandle, ticket, coord.handovers.resolveHintedNetwork(), ep);
            }
        }, "Vsp-StallHandover");
        probe.setDaemon(true);
        probe.start();
    }

    void onHostDisconnected(
            @NonNull VibeSessionCoordinator coord,
            long closedHandle,
            boolean skipUninterceptedNative
    ) {
        endHostSession(coord, closedHandle, skipUninterceptedNative, R.string.vibe_host_ended_session);
    }

    private void endHostSession(VibeSessionCoordinator coord, long closedHandle,
                                boolean skipUninterceptedNative, int message) {
        if (coord.isClosed() || closedHandle <= 0L) {
            return;
        }
        if (!coord.detachLostHandleForReconnect(closedHandle)) {
            return;
        }
        // A late close from a superseded handle cannot cancel the new connection.
        cancel();
        VibeQuicNativeBridge.dropSessionAbrupt(closedHandle, skipUninterceptedNative);
        boolean displayFailed = message == R.string.vibe_display_unavailable;
        LimeLog.info(displayFailed ? "VSP/1.2 host display unavailable" : "VSP/1.2 remote host explicitly disconnected session");
        activity.runOnUiThread(() -> {
            if (!activity.isFinishing() && coord.getActiveVspClientHandle() == 0) {
                Toast.makeText(activity, message, displayFailed ? Toast.LENGTH_LONG : Toast.LENGTH_SHORT).show();
            }
        });
        Runnable listener = onHostDisconnectedListener;
        if (listener != null) listener.run();
        else notifyDisconnected(coord);
    }

    void onTransportLost(
            @NonNull VibeSessionCoordinator coord,
            @NonNull VibeDirectPathBootstrapper pathBootstrapper,
            long lostHandle,
            boolean skipUninterceptedNative, boolean updating
    ) {
        if (coord.isClosed() || coord.isSecurityPinMismatchAborted()
                || coord.isSelfLoopbackAborted() || lostHandle <= 0L) {
            return;
        }
        final String pinnedHex = this.lastPinnedServerPubKeyHex;
        final int appId = this.lastEffectiveAppId;
        if (coord.getLastSessionAttachMode() != VibeSessionCoordinator.SessionAttachMode.VSP_PRIMARY_STANDALONE
                || pinnedHex.isEmpty()) {
            return;
        }
        synchronized (lock) {
            if (!coord.detachLostHandleForReconnect(lostHandle)) {
                return;
            }
            // A newly bound handle can fail before the previous reconnect
            // worker has left its finally block. Never strand that handle.
            if (activeReconnectThread != null) activeReconnectThread.interrupt();
            reconnecting = true;
            hostUpdating = updating;
        }
        VibeQuicNativeBridge.dropSessionAbrupt(lostHandle, skipUninterceptedNative);
        showReconnecting();

        Thread worker = new Thread(() -> {
            final long deadlineMs = SystemClock.uptimeMillis() + (updating ? UPDATE_BUDGET_MS : RECONNECT_BUDGET_MS);
            try {
                if (updating) {
                    try { Thread.sleep(3000L); }
                    catch (InterruptedException e) { Thread.currentThread().interrupt(); return; }
                }
                if (!coord.isClosed()) pathBootstrapper.recoverDetachedTunnel();
                while (!coord.isClosed() && !Thread.currentThread().isInterrupted()
                        && SystemClock.uptimeMillis() < deadlineMs) {
                    String candidateEndpoint = coord.resolveEndpointForHandover();
                    if (coord.isClosed() || Thread.currentThread().isInterrupted()) return;
                    long newHandle = pathBootstrapper.launch(coord, candidateEndpoint, pinnedHex, appId);
                    if (newHandle > 0L) {
                        if (coord.getActiveVspClientHandle() != newHandle) return;
                        if (VibeQuicNativeBridge.isNativeLoaded()) {
                            VibeQuicNativeBridge.nativeRequestVideoRepair(newHandle);
                        }
                        LimeLog.info("VSP/1.2 session auto-reconnected on " + coord.getActiveServerEndpoint());
                        return;
                    }
                    if (newHandle == VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED
                            || VibeProtocolConstants.hostActionUnavailable(newHandle)
                            || newHandle == VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK) {
                        return;
                    }
                    long rem = deadlineMs - SystemClock.uptimeMillis();
                    if (rem <= 0L) break;
                    try {
                        Thread.sleep(Math.min(RECONNECT_RETRY_INTERVAL_MS, rem));
                    } catch (InterruptedException ie) {
                        Thread.currentThread().interrupt();
                        return;
                    }
                }
            } finally {
                synchronized (lock) {
                    if (activeReconnectThread == Thread.currentThread()) {
                        reconnecting = false;
                        hostUpdating = false;
                        activeReconnectThread = null;
                    }
                }
            }
            if (!coord.isClosed() && coord.getActiveVspClientHandle() == 0L) {
                LimeLog.severe("VSP/1.2 auto-reconnect timed out");
                if (updating) {
                    activity.runOnUiThread(() -> Toast.makeText(activity,
                            R.string.vibe_host_update_timeout, Toast.LENGTH_LONG).show());
                }
                Runnable listener = onDisconnectedListener;
                if (listener != null) listener.run();
                else activity.runOnUiThread(activity::finish);
            }
        }, "Vsp-AutoReconnect");
        worker.setDaemon(true);
        synchronized (lock) {
            if (coord.isClosed()) {
                reconnecting = false;
                return;
            }
            activeReconnectThread = worker;
        }
        worker.start();
    }
}
