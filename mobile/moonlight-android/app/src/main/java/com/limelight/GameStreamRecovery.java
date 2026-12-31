package com.limelight;

import android.os.SystemClock;
import android.view.MotionEvent;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.vibe.VibeQuicNativeBridge;

/** Only actual interaction arms the check. Idle video has no output deadline. */
final class GameStreamRecovery implements Runnable {
    enum Step { IDLE, REQUEST_PICTURE, REBUILD_OUTPUT, RECONNECT }
    static Step decide(int interactions, boolean requested, boolean changed, boolean arrived, boolean retried) {
        if (changed || interactions < 2) return Step.IDLE;
        if (!requested) return Step.REQUEST_PICTURE;
        if (arrived) return Step.REBUILD_OUTPUT;
        return retried ? Step.RECONNECT : Step.IDLE;
    }

    private final Game game;
    private MediaCodecDecoderRenderer renderer;
    private long handle, submitted, received, nextAllowed;
    private int inputs, atRepair;
    private boolean requested;

    GameStreamRecovery(Game game) { this.game = game; }

    void note(int action) {
        if (action != MotionEvent.ACTION_DOWN && action != MotionEvent.ACTION_MOVE) return;
        if (renderer != null) { ++inputs; return; }
        if (game.timerHandler == null || game.decoderRenderer == null || !game.connected
                || game.conn != null || SystemClock.uptimeMillis() < nextAllowed
                || !GameExperimentSwitch.available(game)) return;
        renderer = game.decoderRenderer;
        handle = game.vibeSessionCoordinator.getActiveVspClientHandle();
        submitted = renderer.progress.outputs();
        received = renderer.progress.inputs();
        inputs = 1;
        requested = false;
        game.timerHandler.postDelayed(this, 1100);
    }

    @Override public void run() {
        if (renderer == null) return;
        if (!GameExperimentSwitch.available(game) || renderer != game.decoderRenderer
                || game.vibeSessionCoordinator.getActiveVspClientHandle() != handle
                || game.vibeSessionCoordinator.isReconnecting() || game.isHidingOverlays
                || game.isSidebarMenuOpen() || !game.grabbedInput) {
            renderer = null;
            return;
        }
        if (GameDisplayTransition.waiting(handle)) {
            game.overlaySidebarHelper.showStreamRecoveryBanner(R.string.vibe_waiting_for_windows, false);
            renderer = null;
            return;
        }
        Step step = decide(inputs, requested, renderer.progress.outputs() != submitted,
                renderer.progress.inputs() != received, inputs > atRepair);
        if (step == Step.REQUEST_PICTURE) {
            atRepair = inputs;
            requested = true;
            received = renderer.progress.inputs();
            nextAllowed = SystemClock.uptimeMillis() + 10_000;
            VibeQuicNativeBridge.nativeRequestVideoRepair(handle);
            game.timerHandler.postDelayed(this, 1700);
            return;
        }
        renderer = null;
        if (step == Step.REBUILD_OUTPUT) {
            game.overlaySidebarHelper.showStreamRecoveryBanner(R.string.vibe_status_retry_video, false);
            new GameExperimentSwitch(game).repairOutput();
        } else if (step == Step.RECONNECT) {
            game.drainAllActiveInputs(true);
            game.vibeSessionCoordinator.recoverUnresponsiveSession(handle);
        }
    }
}
