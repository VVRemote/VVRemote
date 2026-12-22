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

/** One stream only. Reuse the HUD's sample windows, never start a timer or save a preference. */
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

    boolean enabled() {
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        return game.isHudEnabled() && requested > 0 && session != null
                && session.getActiveVspClientHandle() == requested;
    }

    void toggle(Runnable refresh) {
        if (enabled()) {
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
        long handle = requested;
        if (handle <= 0) return;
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
