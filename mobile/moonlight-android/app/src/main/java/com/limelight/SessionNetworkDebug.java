package com.limelight;

import android.os.SystemClock;
import android.widget.Toast;

import androidx.annotation.Nullable;

import com.limelight.binding.video.VideoPerfHudFormatter.PerfHudSnapshot;
import com.limelight.diagnostics.DiagnosticLogManager;
import com.limelight.diagnostics.LogLevel;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.vibe.VibeObservabilityController;
import com.limelight.vibe.VibeObservabilityController.E2eDiagnosticReport;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;

import java.util.Locale;
import java.util.concurrent.Executor;
import java.util.concurrent.Executors;

/** One session only. Reuse the HUD and route ticks without a new timer or saved preference. */
final class SessionNetworkDebug {
    interface Probe { boolean set(long handle, boolean enabled); }
    private static final Executor RPC = Executors.newSingleThreadExecutor(r -> new Thread(r, "Vibe-Probe"));
    private final Game game;
    private final Probe probe;
    private final Executor executor;
    private volatile long requested;
    private int generation;
    private long lastFrame = -1L, lastLogTime = -1L;

    SessionNetworkDebug(Game game) {
        this(game, (handle, on) -> VibeQuicNativeBridge.isNativeLoaded() &&
                VibeQuicNativeBridge.nativeSetWireObservability(handle, on,
                        on ? VibeObservabilityController.DEFAULT_SAMPLE_INTERVAL_FRAMES : 0) == 0, RPC);
    }

    SessionNetworkDebug(Game game, Probe probe, Executor executor) {
        this.game = game;
        this.probe = probe;
        this.executor = executor;
    }

    private volatile long sharedHandle;
    private volatile String lastPair;
    private volatile boolean reading;
    private String lastId = "";

    boolean shared() {
        VibeSessionCoordinator s = game.getVibeSessionCoordinator();
        return sharedHandle > 0 && s != null && sharedHandle == s.getActiveVspClientHandle();
    }

    boolean hasRecord() { return lastPair != null; }

    /** Uses the existing one-second active-session tick. Native returns null when disabled. */
    void poll(VibeSessionCoordinator session) {
        long handle = session.getActiveVspClientHandle();
        if (handle <= 0 || reading || !VibeQuicNativeBridge.isNativeLoaded()) return;
        reading = true;
        executor.execute(() -> {
            String row = VibeQuicNativeBridge.nativeNetworkDebugJson(handle, false);
            game.runOnUiThread(() -> {
                reading = false;
                if (game.sessionTornDown || session != game.getVibeSessionCoordinator()
                        || session.getActiveVspClientHandle() != handle) return;
                if (row == null || row.isEmpty()) {
                    if (sharedHandle == handle) {
                        sharedHandle = 0;
                        requested = 0;
                        generation++;
                        session.getObservabilityController().confirmSessionProbe(handle, false);
                        refreshMenu();
                    }
                    return;
                }
                if (sharedHandle != handle) {
                    if (requested != handle) {
                        Toast.makeText(game, R.string.session_debug_remote, Toast.LENGTH_SHORT).show();
                    }
                    sharedHandle = handle;
                    session.getObservabilityController().confirmSessionProbe(handle, true);
                }
                if (row.equals(lastPair)) return;
                lastPair = row;
                try {
                    org.json.JSONObject obj = new org.json.JSONObject(row);
                    String id = obj.getString("session") + "/" + obj.getLong("sample");
                    if (!id.equals(lastId)) {
                        lastId = id;
                        log(row);
                    }
                } catch (org.json.JSONException ignored) {
                    return;
                }
                refreshMenu();
            });
        });
    }

    private void refreshMenu() {
        if (game.isSidebarMenuOpen() && game.gameMenuCallbacks != null)
            game.gameMenuCallbacks.refreshStateIfOpen();
    }

    void copy() {
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        if (session == null) return;
        long handle = session.getActiveVspClientHandle();
        executor.execute(() -> {
            String text = handle > 0 && VibeQuicNativeBridge.isNativeLoaded()
                    ? VibeQuicNativeBridge.nativeNetworkDebugJson(handle, true) : null;
            String logs = text == null || text.isEmpty() ? lastPair : text;
            game.runOnUiThread(() -> {
                if (game.isFinishing() || game.sessionTornDown) return;
                int message = R.string.session_debug_empty;
                if (logs != null && !logs.isEmpty()) {
                    try {
                        android.content.ClipboardManager cm = (android.content.ClipboardManager)
                                game.getSystemService(android.content.Context.CLIPBOARD_SERVICE);
                        if (cm != null) {
                            cm.setPrimaryClip(android.content.ClipData.newPlainText("VV Remote network", logs));
                            message = R.string.session_debug_copied;
                        }
                    } catch (RuntimeException ignored) {
                        message = R.string.session_debug_copy_failed;
                    }
                }
                Toast.makeText(game, message, Toast.LENGTH_SHORT).show();
            });
        });
    }

    boolean enabled() {
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        return game.isHudEnabled() && requested > 0 && session != null
                && session.getActiveVspClientHandle() == requested;
    }

    void toggle(Runnable refresh) {
        if (enabled() || shared()) {
            stop();
            refresh.run();
            return;
        }
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        if (session == null || !game.isHudEnabled() || game.sessionTornDown) return;
        long handle = session.getActiveVspClientHandle();
        if (handle <= 0) return;
        int ticket = ++generation;
        lastFrame = lastLogTime = -1L;
        requested = handle;
        refresh.run();
        executor.execute(() -> {
            boolean acknowledged = probe.set(handle, true);
            game.runOnUiThread(() -> {
                if (generation != ticket || game.sessionTornDown) return;
                if (!acknowledged || !enabled()
                        || !session.getObservabilityController().confirmSessionProbe(handle, true)) {
                    stop();
                    if (!game.isFinishing()) Toast.makeText(game, R.string.session_debug_failure, Toast.LENGTH_SHORT).show();
                } else {
                    log("start");
                }
                refresh.run();
            });
        });
    }

    void stop() {
        long handle = requested > 0 ? requested : sharedHandle;
        if (handle <= 0) return;
        sharedHandle = 0;
        requested = 0L;
        generation++;
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        if (session != null) session.getObservabilityController().confirmSessionProbe(handle, false);
        log("stop");
        // A late enable ACK must never reactivate a hidden HUD or the next connection.
        executor.execute(() -> {
            if (!probe.set(handle, false) && !game.sessionTornDown) log("stop not acknowledged");
        });
    }

    @Nullable String record(@Nullable PerfHudSnapshot snapshot, @Nullable E2eDiagnosticReport report) {
        boolean valid = report != null && report.wireObservabilityActive;
        String line = valid ? report.formatCompactHudLine(game) : null;
        if (!enabled()) return line;
        long now = SystemClock.elapsedRealtime();
        if (lastLogTime < 0 || now - lastLogTime >= 800) {
            lastLogTime = now;
            String window = snapshot == null ? "" : String.format(Locale.ROOT,
                    " fps=%.1f rx=%.1f frame_gaps=%d received=%d dgram_missing=%d dgram_expected=%d",
                    snapshot.renderedFps, snapshot.receivedFps, snapshot.framesLost, snapshot.totalFramesReceived,
                    snapshot.mediaLoss < 0 ? -1L : snapshot.mediaLoss >>> 32,
                    snapshot.mediaLoss < 0 ? -1L : snapshot.mediaLoss & 0xffffffffL);
            if (valid && report.frameId != lastFrame) {
                lastFrame = report.frameId;
                log("frame=" + report.frameId + " " + line + " jitter_us=" + report.netJitterAboveMinUs
                        + " reassembly_us=" + report.clientReassemblyUs + " queue_us=" + report.clientDecodeQueueUs
                        + " present_us=" + report.presentUs + " p50_us=" + report.p50Us
                        + " p95_us=" + report.p95Us + " p99_us=" + report.p99Us
                        + " max_submit_gap_us=" + report.maxSubmitGapUs + " samples=" + report.samples
                        + " peak_pending=" + report.peakPending + " render_drops=" + report.presentationDrops
                        + " stale_repairs=" + report.staleRepairs + " max_queue_us=" + report.maxQueueUs
                        + (report.inputToSubmitUs < 0xffffffffL && report.samples > 0
                           ? " input_to_submit_us=" + report.inputToSubmitUs : "") + window);
            } else {
                log("no new probe" + window);
            }
        }
        return line;
    }

    private static void log(String message) {
        DiagnosticLogManager.getInstance().log(LogLevel.INFO, LogSubsystem.VIDEO,
                "VSP_NETWORK_DEBUG", message, null, false);
    }
}
