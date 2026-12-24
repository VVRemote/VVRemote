package com.limelight;

import android.content.DialogInterface;
import android.os.SystemClock;
import androidx.appcompat.app.AlertDialog;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.MeshProbePolicy;
import com.limelight.preferences.StreamRouteProfile;
import com.limelight.utils.VibeDialogs;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VspStreamRoute;

/** Keeps the authenticated session open while the user waits for a direct path. */
final class GameRelayConsent {
    private final Game game;
    private volatile long waitingHandle;
    private long nextPoll, since;
    private boolean applying;
    private AlertDialog dialog;

    GameRelayConsent(Game game) { this.game = game; }

    // Called by the first-picture waiter and the foreground route monitor.
    synchronized boolean poll(long handle) {
        long now = SystemClock.uptimeMillis();
        if (handle <= 0 || game.sessionTornDown || game.explicitExitRequested) {
            if (waitingHandle != 0) reset();
            return false;
        }
        if (handle == waitingHandle && now < nextPoll) return true;
        if (waitingHandle == 0 && now < nextPoll) return false;
        nextPoll = now + 200;
        VspStreamRoute route = VspStreamRoute.read(handle);
        if (route == null || route.kind != VspStreamRoute.RELAY_BLOCKED) {
            if (waitingHandle != 0) reset();
            return false;
        }
        EasyTierConfig config = EasyTierController.getInstance(game).getConfig();
        if (!config.enabled || MeshProbePolicy.directOnly(config, false)) {
            reset();
            return false;
        }
        if (waitingHandle != handle) {
            reset();
            since = now;
            waitingHandle = handle;
        }
        // Do not flash a dialog for a transient relay hop on startup.
        if (now - since >= 300 && !game.streamBackgrounded) game.runOnUiThread(() -> show(handle));
        return true;
    }

    synchronized void reset() {
        waitingHandle = 0;
        nextPoll = 0;
        game.runOnUiThread(() -> {
            if (dialog != null) dialog.dismiss();
            dialog = null;
            applying = false;
        });
    }

    private boolean current(long handle) {
        return waitingHandle == handle && !game.isFinishing() && !game.isDestroyed()
                && !game.sessionTornDown && game.vibeSessionCoordinator != null
                && game.vibeSessionCoordinator.getActiveVspClientHandle() == handle;
    }

    private void show(long handle) {
        if (!current(handle) || dialog != null || game.streamBackgrounded) return;
        dialog = VibeDialogs.builder(game)
                .setTitle(R.string.relay_choice_title)
                .setMessage(R.string.relay_choice_body)
                .setPositiveButton(R.string.relay_choice_once, null)
                .setNegativeButton(R.string.relay_choice_wait, null)
                .setNeutralButton(R.string.sidebar_exit_disconnect_only, (d, w) -> game.disconnect())
                .setCancelable(false).show();
        dialog.getButton(DialogInterface.BUTTON_NEGATIVE).setOnClickListener(view -> {
            if (dialog == null) return;
            dialog.setMessage(game.getString(R.string.relay_choice_waiting));
            view.setEnabled(false);
        });
        dialog.getButton(DialogInterface.BUTTON_POSITIVE).setOnClickListener(view -> approve(handle));
    }

    private void approve(long handle) {
        if (!current(handle) || applying || dialog == null) return;
        applying = true;
        dialog.getButton(DialogInterface.BUTTON_POSITIVE).setEnabled(false);
        VibeSessionCoordinator coord = game.vibeSessionCoordinator;
        StreamRouteProfile profile = game.prefConfig.routeProfile;
        int cap = profile == null ? game.prefConfig.bitrate
                : profile.effectiveBitrateKbps(StreamRouteProfile.TIER_RELAY);
        new Thread(() -> {
            VspStreamRoute active = VspStreamRoute.read(handle);
            int result = -1;
            if (coord.getActiveVspClientHandle() == handle && active != null
                    && active.kind == VspStreamRoute.RELAY_BLOCKED) {
                result = coord.setSingleSessionRelayAllowed(true, cap);
                if (result >= 0) VibeQuicNativeBridge.nativeRequestVideoRepair(handle);
            }
            boolean confirmed = result >= 0;
            game.runOnUiThread(() -> {
                if (!current(handle)) return;
                applying = false;
                if (confirmed) reset();
                else if (dialog != null) {
                    dialog.setMessage(game.getString(R.string.relay_choice_failed));
                    dialog.getButton(DialogInterface.BUTTON_POSITIVE).setEnabled(true);
                }
            });
        }, "VV-RelayConsent").start();
    }
}
