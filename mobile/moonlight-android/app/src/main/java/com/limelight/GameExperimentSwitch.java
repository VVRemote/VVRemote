package com.limelight;

import android.view.Surface;
import android.widget.Toast;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeVideoReceiveLoop;

/** Serializes protocol changes with the existing resolution editor. The window,
 * QUIC connection, input, audio and host display all remain attached. */
final class GameExperimentSwitch {
    private final Game game;
    private final VibeSessionCoordinator session;
    private final long handle;
    private final long before;
    private final VibeVideoReceiveLoop.FrameSink originalSink;
    private int requested;
    private boolean recovering;
    private boolean repairingOutput;

    static boolean available(Game game) {
        VibeSessionCoordinator s = game.vibeSessionCoordinator;
        return game.connected && !game.streamBackgrounded && !game.sessionTornDown
                && !game.bootstrapHelper.changingProfile && !game.isFinishing()
                && s != null && !s.isClosed() && s.getActiveVspClientHandle() > 0
                && s.getLastSessionAttachMode() == VibeSessionCoordinator.SessionAttachMode.VSP_PRIMARY_STANDALONE;
    }

    GameExperimentSwitch(Game game) {
        this.game = game;
        session = game.vibeSessionCoordinator;
        handle = session.getActiveVspClientHandle();
        before = session.videoPlan.current();
        originalSink = session.currentSink();
    }

    static int wire(int request, boolean restart) {
        return (request < 0 ? 0 : request & 255) | (restart ? 0x100 : 0);
    }

    void apply(int requests, boolean restart) {
        if (!available(game)) return;
        game.bootstrapHelper.changingProfile = true;
        requested = requests;
        game.prefConfig.experimentRequests = requests;
        if (restart) {
            game.drainAllActiveInputs(true);
            toast(R.string.experiment_switching);
        }
        dispatch(wire(requests, restart), restart);
    }

    private boolean current() {
        return !game.sessionTornDown && !game.isFinishing() && game.vibeSessionCoordinator == session
                && !session.isClosed() && handle == session.getActiveVspClientHandle();
    }

    void repairOutput() {
        if (!available(game) || !current()) return;
        game.bootstrapHelper.changingProfile = true;
        repairingOutput = true;
        game.drainAllActiveInputs(true);
        new Thread(() -> {
            if (current()) session.attachStandaloneVideoSink(null);
            game.runOnUiThread(() -> {
                if (!current() || game.streamBackgrounded) {
                    if (current()) session.attachStandaloneVideoSink(originalSink);
                    finish(0);
                    return;
                }
                try {
                    if (rebuild(before)) {
                        VibeQuicNativeBridge.nativeRequestVideoRepair(handle);
                        return;
                    }
                } catch (RuntimeException ignored) {}
                finish(0);
                if (current()) game.connectionTerminated(com.limelight.nvstream.jni.MoonBridge.ML_ERROR_FRAME_CONVERSION);
            });
        }, "Vsp-RepairOutput").start();
    }

    private void dispatch(int command, boolean restart) {
        new Thread(() -> {
            if (!current()) return;
            if (restart) session.attachStandaloneVideoSink(null);
            long plan = VibeQuicNativeBridge.nativeApplyExperiments(handle, command);
            game.runOnUiThread(() -> onResult(plan, restart));
        }, "Vibe-ExperimentSwitch").start();
    }

    private void onResult(long plan, boolean restart) {
        if (!current()) return;
        if (plan <= 0) {
            if (restart) {
                if (!recovering) session.attachStandaloneVideoSink(originalSink);
                else session.attachStandaloneVideoSink(session.videoPlan.sink(game.decoderRenderer));
            }
            finish(recovering ? R.string.experiment_waiting : R.string.experiment_failed);
            return;
        }
        long previous = session.videoPlan.current();
        session.videoPlan.updateExperiments(plan);
        com.limelight.profiles.DeviceStreamSettings.capabilities(game, game.pcUuid, plan);
        if (restart && (((previous ^ plan) & 0xffb0L) != 0 || recovering)) {
            try {
                if (!rebuild(plan)) { rollback(); return; }
            } catch (RuntimeException e) {
                rollback();
                return;
            }
        } else {
            if (restart) session.attachStandaloneVideoSink(session.videoPlan.sink(game.decoderRenderer));
            complete(plan, restart);
        }
    }

    static boolean resizeOutput(Game game, VibeSessionCoordinator session,
                                com.limelight.vibe.VibeStreamProfile next, boolean resize) {
        game.displayModeHelper.refreshDisplayRequest();
        if (resize && session.videoPlan.resizeNeedsPresenter()) {
            game.displayScale.onOutputChanging();
            return new GameExperimentSwitch(game).rebuildForResize();
        }
        session.videoPlan.resize(game.decoderRenderer, next);
        game.displayScale.onOutputChanging();
        if (resize) session.attachStandaloneVideoSink(session.videoPlan.sink(game.decoderRenderer));
        return true;
    }

    // The profile RPC already detached the receiver and queued a new
    // keyframe. Rebuild the output only when direct AV1 now needs cropping.
    private boolean rebuildForResize() {
        if (!current()) return false;
        game.bootstrapHelper.changingProfile = true;
        repairingOutput = true;
        try {
            if (rebuild(before)) return true;
        } catch (RuntimeException ex) {
            com.limelight.LimeLog.warning("Rebuilding AV1 output after resize: " + ex);
        }
        finish(0);
        if (current()) session.recoverUnresponsiveSession(handle);
        return false;
    }

    private boolean rebuild(long plan) {
        Surface target = game.streamContainer.getSurface();
        if (target == null || !target.isValid()) return false;
        MediaCodecDecoderRenderer previous = game.decoderRenderer;
        if (previous != null) {
            previous.stop();
            previous.cleanup();
        }
        session.videoPlan.detachPresenter();
        MediaCodecDecoderRenderer decoder = game.bootstrapHelper.decoderFactory.get();
        game.decoderRenderer = decoder;
        game.displayModeHelper.refreshDisplayRequest();
        decoder.setVsyncFramePacer(session.getVsyncFramePacer());
        decoder.setRenderTarget(target);
        if (session.videoPlan.setup(decoder, session.getStreamProfile(), target) != 0) return false;
        // The render callback releases the configuration lock immediately.
        // The delayed callback is only a watchdog for a missing first picture.
        final java.util.concurrent.atomic.AtomicBoolean finished = new java.util.concurrent.atomic.AtomicBoolean();
        Runnable result = () -> {
            if (!finished.compareAndSet(false,true)) return;
            if (!current() || decoder != game.decoderRenderer) {
                if (repairingOutput) finish(0);
                return;
            }
            decoder.onFirstPicture(null);
            if (repairingOutput) {
                finish(0);
                if (!game.streamBackgrounded && !decoder.hasRenderedFrame())
                    session.recoverUnresponsiveSession(handle);
                return;
            }
            if (!game.streamBackgrounded && !decoder.hasRenderedFrame()) rollback();
            else complete(plan, true);
        };
        decoder.onFirstPicture(() -> game.timerHandler.post(result));
        decoder.start();
        session.attachStandaloneVideoSink(session.videoPlan.sink(decoder));
        game.timerHandler.postDelayed(result, 2800L);
        return true;
    }

    private void rollback() {
        if (!current()) return;
        if (recovering) {
            finish(R.string.experiment_waiting);
            return;
        }
        recovering = true;
        dispatch(wire((int)before & 255, true), true);
    }

    private void complete(long plan, boolean restart) {
        int actual = (int)plan & 255;
        int wanted = Math.max(0, requested);
        if (recovering) finish(R.string.experiment_failed);
        else if (!restart && ((wanted ^ actual) & StreamExperimentDialog.RECONNECT) != 0)
            finish(R.string.experiment_pending);
        else {
            finish(0);
            Toast.makeText(game, game.getString(R.string.experiment_done, StreamExperimentDialog.numbers(game, actual)),
                    Toast.LENGTH_LONG).show();
        }
    }

    private void finish(int message) {
        game.bootstrapHelper.changingProfile = false;
        if (message != 0) toast(message);
        if (game.gameMenuCallbacks != null) game.gameMenuCallbacks.refreshStateIfOpen();
    }
    private void toast(int message) { Toast.makeText(game, message, Toast.LENGTH_LONG).show(); }
}
