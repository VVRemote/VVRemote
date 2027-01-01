package com.limelight;

import com.limelight.utils.VibeConnectionStatus;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeProtocolConstants;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.view.View;

/** Windows can return a valid all-black desktop while changing its primary
 * display. Give the viewer brief status without delaying video or reading pixels. */
final class GameDisplayTransition {
    private final Game game;
    private static final long MAX_SWITCH_MS = 2800;
    private long expires, initialOutputs;
    private boolean prepared, expected;
    private long warnedHandle;
    private volatile boolean waitingForWindows;
    private View indicator;
    private final Runnable hide = this::checkProgress;

    GameDisplayTransition(Game game) { this.game = game; }

    static boolean expectsVirtual(long mode, boolean privacy, boolean secondary, boolean virtual) {
        return (mode & VibeProtocolConstants.HOST_PRIVACY_UNSUPPORTED) == 0 &&
                (privacy || secondary || virtual || (mode & VibeProtocolConstants.HOST_PRIVACY_LOCKED) != 0);
    }

    void prepare(VibeSessionCoordinator session) {
        long handle = session.getActiveVspClientHandle();
        long mode = handle > 0 && VibeQuicNativeBridge.isNativeLoaded()
                ? VibeQuicNativeBridge.nativeHostDisplayMode(handle) : 0;
        prepare(mode);
    }

    void prepare(long mode) {
        clear();
        prepared = true;
        expected = game.prefConfig != null && !game.isInputOnly && expectsVirtual(mode,
                game.isVspHostPrivacyScreenEnabled(), game.prefConfig.virtualDisplayAsSecondary,
                game.prefConfig.useVirtualDisplay);
        if (game.connectionProgress != null) {
            game.connectionProgress.setMessage(game.getString(expected
                    ? R.string.vibe_creating_virtual_display : R.string.vibe_status_first_frame));
        }
    }

    boolean creating() { return prepared && expected; }

    // Reuse the one-second foreground tick. This reads only the local
    // session flags; a mode warning must not start video recovery.
    void checkSizeWarning(long handle) {
        if (handle <= 0 || !VibeQuicNativeBridge.isNativeLoaded() || game.prefConfig == null
                || game.prefConfig.disableWarnings || game.isHidingOverlays) return;
        if (shouldWarnSize(handle, VibeQuicNativeBridge.nativeHostDisplayMode(handle))) {
            android.widget.Toast.makeText(game, R.string.vibe_display_mismatch, android.widget.Toast.LENGTH_LONG).show();
        }
    }

    boolean shouldWarnSize(long handle, long mode) {
        if ((mode & VibeProtocolConstants.HOST_DISPLAY_MISMATCH) == 0) {
            warnedHandle = 0;
            return false;
        }
        if (handle == warnedHandle || (mode & VibeProtocolConstants.HOST_DISPLAY_WAIT) != 0) return false;
        warnedHandle = handle;
        return true;
    }

    static boolean waiting(long handle) {
        return handle > 0 && VibeQuicNativeBridge.isNativeLoaded() &&
                (VibeQuicNativeBridge.nativeHostDisplayMode(handle) & VibeProtocolConstants.HOST_DISPLAY_WAIT) != 0;
    }

    boolean pollDisplayWait(long handle, boolean eligible) {
        boolean next = eligible && waiting(handle);
        if (next != waitingForWindows) {
            waitingForWindows = next;
            game.runOnUiThread(() -> {
                VibeSessionCoordinator session = game.vibeSessionCoordinator;
                if (session == null || session.isClosed() || session.getActiveVspClientHandle() != handle ||
                        game.connectionProgress == null || game.connected || waitingForWindows != next) return;
                game.connectionProgress.setMessage(game.getString(next ? R.string.vibe_waiting_for_windows
                        : creating() ? R.string.vibe_creating_virtual_display : R.string.vibe_status_first_frame));
            });
        }
        return next;
    }

    void begin() {
        boolean switching = prepared ? expected : game.prefConfig != null && !game.isInputOnly &&
                (game.isVspHostPrivacyScreenEnabled() ||
                 (game.prefConfig.useVirtualDisplay && !game.prefConfig.virtualDisplayAsSecondary));
        clear();
        if (!switching || game.conn != null || game.sessionTornDown || !game.connected
                || game.streamBackgrounded || game.isHidingOverlays || game.isSidebarMenuOpen()
                || !(game.rootView instanceof FrameLayout)) return;
        // The first frame can be the blank desktop Windows submits before the
        // virtual monitor is ready. Do not wait for a separate DPI RPC to show progress.
        expires = SystemClock.uptimeMillis() + MAX_SWITCH_MS;
        initialOutputs = outputs();
        FrameLayout root = (FrameLayout) game.rootView;
        indicator = VibeConnectionStatus.create(root.getContext(),
                root.getResources().getText(R.string.vibe_status_switch_display),
                root.getResources().getText(R.string.virtual_display_connecting), true);
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER);
        int margin = Math.round(16 * root.getResources().getDisplayMetrics().density);
        params.setMargins(margin, 0, margin, 0);
        root.addView(indicator, params);
        indicator.postDelayed(hide, 400L);
    }

    void confirmed(boolean virtual) {
        if (!virtual) clear();
    }

    private long outputs() {
        return game.decoderRenderer == null ? 0 : game.decoderRenderer.progress.outputs();
    }

    private void checkProgress() {
        if (indicator == null) return;
        long remaining = expires - SystemClock.uptimeMillis();
        if (remaining <= 0 || outputs() - initialOutputs >= 3 || game.sessionTornDown ||
                game.streamBackgrounded || !game.connected || game.isHidingOverlays) {
            clear();
        } else {
            indicator.postDelayed(hide, Math.min(remaining, 200L));
        }
    }

    void clear() {
        waitingForWindows = false;
        prepared = expected = false;
        expires = 0;
        if (indicator != null) {
            indicator.removeCallbacks(hide);
            if (game.connected) game.immersion.restore();
            if (indicator.getParent() instanceof ViewGroup) {
                ((ViewGroup) indicator.getParent()).removeView(indicator);
            }
            indicator = null;
        }
    }
}
