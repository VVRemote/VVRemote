package com.limelight;

import android.content.Context;
import android.widget.Toast;

import androidx.annotation.Nullable;

import android.content.SharedPreferences;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.vibe.HostScaleState;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;

/** Acknowledged per-PC Windows DPI preferences, independent of decoder geometry. */
public final class GameDisplayScale {
    private final Game game;
    private HostScaleState state;
    private boolean busy;
    private int revision;
    private int restoredOutput;
    private Runnable listener;
    private Runnable retry;

    GameDisplayScale(Game game) { this.game = game; }

    @Nullable public HostScaleState current() { return state; }
    public boolean isBusy() { return busy; }

    public boolean available() {
        VibeSessionCoordinator session = game.getVibeSessionCoordinator();
        return game.connected && !game.sessionTornDown && !game.isFinishing() && !game.isDestroyed()
                && session != null && !session.isClosed() && session.getActiveVspClientHandle() > 0
                && session.getLastSessionAttachMode() == VibeSessionCoordinator.SessionAttachMode.VSP_PRIMARY_STANDALONE;
    }

    public void listen(Runnable callback) {
        listener = callback;
        refresh();
    }

    public void unlisten(Runnable callback) {
        if (listener == callback) listener = null;
    }

    private void changed() { if (listener != null) listener.run(); }

    public int savedPercent() {
        return state == null ? 0 : saved(game, game.pcUuid, state.virtual);
    }

    static int saved(Context context, String pc, boolean virtual) {
        SharedPreferences local = DeviceStreamSettings.storage(context, pc);
        return local == null ? 0 : local.getInt(DeviceStreamSettings.scaleKey(virtual), 0);
    }

    static boolean saveConfirmed(Context context, String pc, HostScaleState reply, int percent, int output) {
        if (reply == null || !reply.confirms(percent, output)) return false;
        SharedPreferences local = DeviceStreamSettings.storage(context, pc);
        if (local == null) return false;
        String key = DeviceStreamSettings.scaleKey(reply.virtual);
        if (percent == HostScaleState.FOLLOW) local.edit().remove(key).apply();
        else local.edit().putInt(key, percent).apply();
        return true;
    }

    public void refresh() {
        if (!busy && available()) request(HostScaleState.QUERY, 0, false, 1);
    }

    public void select(int percent, int output) {
        if (!available() || busy || state == null || state.output != output
                || (percent != HostScaleState.FOLLOW && !state.supports(percent))) return;
        if (!state.matchesOutput(expectsVirtual(), game.displayWidth, game.displayHeight)) {
            Toast.makeText(game, R.string.host_scale_failed, Toast.LENGTH_SHORT).show();
            refresh();
            return;
        }
        request(percent, output, true, 0);
    }

    private boolean expectsVirtual() {
        return game.getVibeSessionCoordinator().isPrivacyAvailable() && game.prefConfig != null
                && (game.prefConfig.useVirtualDisplay || game.prefConfig.virtualDisplayAsSecondary
                        || game.isVspHostPrivacyScreenEnabled());
    }

    boolean acceptQuery(@Nullable HostScaleState reply, boolean expectVirtual, int retries) {
        if (reply != null && reply.matchesOutput(expectVirtual, game.displayWidth, game.displayHeight)) {
            state = reply;
            return true;
        }
        if (retries > 0) {
            scheduleQuery(420, retries - 1);
        } else {
            // An app may have changed the desktop mode. Display what Windows
            // reported, but do not consume the saved DPI for a pending output.
            state = reply;
            changed();
        }
        return false;
    }

    private void request(int percent, int output, boolean manual, int retries) {
        final long handle = game.getVibeSessionCoordinator().getActiveVspClientHandle();
        final int operation = ++revision;
        busy = true;
        changed();
        Thread task = new Thread(() -> {
            long result = 0;
            int[] desktopSize = new int[2];
            try {
                if (VibeQuicNativeBridge.isNativeLoaded())
                    result = VibeQuicNativeBridge.nativeDisplayScale(handle, percent, output, desktopSize);
            } catch (UnsatisfiedLinkError unavailable) {
                // A missing runtime is reported by the panel without touching the saved value.
            }
            HostScaleState reply = HostScaleState.unpack(result, desktopSize[0], desktopSize[1]);
            game.runOnUiThread(() -> {
                if (operation != revision) return;
                busy = false;
                if (!available() || handle != game.getVibeSessionCoordinator().getActiveVspClientHandle()) return;
                if (percent == HostScaleState.QUERY) {
                    if (!acceptQuery(reply, expectsVirtual(), retries)) return;
                    game.displayTransition.confirmed(reply.virtual);
                    if (reply.output != restoredOutput) {
                        restoredOutput = reply.output;
                        int saved = savedPercent();
                        if (saved > 0 && saved != reply.current && reply.supports(saved)) {
                            request(saved, reply.output, false, 0);
                            return;
                        }
                    }
                } else {
                    state = reply;
                    if (reply == null || !reply.confirms(percent, output)
                            || !reply.matchesOutput(expectsVirtual(), game.displayWidth, game.displayHeight)) {
                        Toast.makeText(game, R.string.host_scale_failed, Toast.LENGTH_SHORT).show();
                        scheduleQuery(300, 0);
                        return;
                    }
                    if (manual && !saveConfirmed(game, game.pcUuid, reply, percent, output)) {
                        Toast.makeText(game, R.string.host_scale_unsaved, Toast.LENGTH_SHORT).show();
                    }
                }
                changed();
            });
        }, "VVRemote-DisplayScale");
        task.setDaemon(true);
        task.start();
    }

    private void scheduleQuery(long delay, int retries) {
        if (game.timerHandler == null) { changed(); return; }
        if (retry != null) game.timerHandler.removeCallbacks(retry);
        final int expected = revision;
        busy = true;
        changed();
        retry = () -> {
            retry = null;
            if (expected != revision) return;
            busy = false;
            if (available()) request(HostScaleState.QUERY, 0, false, retries);
        };
        game.timerHandler.postDelayed(retry, delay);
    }

    void onOutputChanging() {
        ++revision;
        state = null;
        scheduleQuery(300, 2);
    }

    void close() {
        ++revision;
        if (retry != null && game.timerHandler != null) game.timerHandler.removeCallbacks(retry);
        retry = null;
        listener = null;
        state = null;
        busy = false;
        restoredOutput = 0;
    }
}
