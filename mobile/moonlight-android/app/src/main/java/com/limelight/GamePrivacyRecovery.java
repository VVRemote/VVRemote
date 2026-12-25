package com.limelight;

import android.content.SharedPreferences;
import androidx.appcompat.app.AlertDialog;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.utils.VibeDialogs;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import java.util.concurrent.atomic.AtomicLong;

/** An explicit way out of a locked display before the first picture makes the sidebar available. */
final class GamePrivacyRecovery {
    private final Game game;
    private volatile long offered, holding;
    private long applying;
    private final AtomicLong renewed = new AtomicLong();
    private AlertDialog confirmation;

    GamePrivacyRecovery(Game game) { this.game = game; }

    // Called by the first-frame waiter. Merely offering the button never delays the normal timeout.
    boolean poll(VibeSessionCoordinator session, long handle, boolean rendered, boolean relayWaiting) {
        long next = !rendered && !relayWaiting && !game.streamBackgrounded
                && session.canReleaseStartupPrivacy(handle) ? handle : 0;
        if (next != offered) {
            offered = next;
            game.runOnUiThread(() -> {
                if (offered != next) return;
                dismissConfirmation();
                VibeProgressDialog progress = game.connectionProgress;
                if (progress != null) progress.setPrivacyRecovery(applying != next && current(session, next, progress)
                        ? () -> ask(session, next, progress) : null);
            });
        }
        return handle > 0 && (holding == handle || renewed.compareAndSet(handle, 0L));
    }

    private boolean current(VibeSessionCoordinator session, long handle, VibeProgressDialog progress) {
        return handle > 0 && offered == handle && game.vibeSessionCoordinator == session
                && session.canReleaseStartupPrivacy(handle) && game.connectionProgress == progress
                && progress.isShowing() && game.connecting && !game.connected && !game.sessionTornDown
                && !game.explicitExitRequested && !game.streamBackgrounded && !game.isFinishing()
                && !game.isDestroyed() && (game.decoderRenderer == null || !game.decoderRenderer.hasRenderedFrame());
    }

    private void ask(VibeSessionCoordinator session, long handle, VibeProgressDialog progress) {
        if (!current(session, handle, progress) || holding != 0 || applying == handle) return;
        holding = handle;
        confirmation = VibeDialogs.builder(game)
                .setTitle(R.string.vibe_privacy_recovery_title)
                .setMessage(R.string.vibe_privacy_recovery_warning)
                .setNegativeButton(R.string.cancel, null)
                .setPositiveButton(R.string.vibe_privacy_recovery_confirm, (dialog, which) -> {
                    if (confirmation != dialog || !current(session, handle, progress)) return;
                    confirmation = null;
                    // Only the user's decision can wait indefinitely. Bound the RPC as well as the next frame.
                    applying = handle;
                    renewed.set(handle);
                    holding = 0;
                    progress.setPrivacyRecovery(null);
                    progress.setMessage(game.getString(R.string.vibe_privacy_recovery_progress));
                    release(session, handle, progress);
                }).show();
        confirmation.setOnDismissListener(dialog -> {
            if (dialog == confirmation) {
                confirmation = null;
                holding = 0;
            }
        });
    }

    private void release(VibeSessionCoordinator session, long handle, VibeProgressDialog progress) {
        String device = DeviceStreamSettings.deviceId(game);
        SharedPreferences local = game.isOnExternalDisplay() ? null : DeviceStreamSettings.storage(game, device);
        new Thread(() -> {
            boolean ok = offered == handle && !game.sessionTornDown && !game.explicitExitRequested
                    && session.releaseStartupPrivacy(handle);
            if (ok) {
                synchronized (DeviceStreamSettings.class) {
                    if (local != null && local == DeviceStreamSettings.storage(game, device)
                            && session.getActiveVspClientHandle() == handle && !session.isClosed()) {
                        local.edit().putBoolean(StreamPrefContract.KEY_VSP_HOST_PRIVACY_SCREEN, false)
                                .putBoolean(StreamPrefContract.KEY_VSP_HOST_PRIVACY_CURTAIN, false).apply();
                    }
                }
                if (session.getActiveVspClientHandle() == handle && VibeQuicNativeBridge.isNativeLoaded())
                    VibeQuicNativeBridge.nativeRequestVideoRepair(handle);
            }
            game.runOnUiThread(() -> {
                if (applying != handle) return;
                applying = 0;
                renewed.set(handle);
                if (game.connectionProgress != progress || session.getActiveVspClientHandle() != handle
                        || session.isClosed() || game.sessionTornDown || game.isFinishing()) return;
                if (ok) {
                    progress.setMessage(game.getString(R.string.vibe_status_retry_video));
                } else if (current(session, handle, progress)) {
                    progress.setMessage(game.getString(R.string.vibe_privacy_recovery_error));
                    progress.setPrivacyRecovery(() -> ask(session, handle, progress));
                }
            });
        }, "VV-PrivacyRecovery").start();
    }

    void finish() {
        offered = 0;
        game.runOnUiThread(() -> {
            applying = 0;
            dismissConfirmation();
            if (game.connectionProgress != null) game.connectionProgress.setPrivacyRecovery(null);
        });
    }

    private void dismissConfirmation() {
        if (confirmation != null) {
            confirmation.dismiss();
            confirmation = null;
            holding = 0;
        }
    }
}
