package com.limelight;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.vibe.VibeEd25519IdentityManager;

/** A retained Activity can outlive its transport, or still be playing while
 * the device list's presence snapshot has expired. */
public final class StreamResume {
    private StreamResume() {}

    static boolean ownsSession(Game game) {
        return game != null && !game.explicitExitRequested && !game.sessionTornDown
                && !game.displayedFailureDialog && !game.isFinishing() && !game.isDestroyed();
    }

    public static boolean blocksDiscovery() {
        Game game = Game.getActiveSession();
        // The player registers before the first Surface, and a reconnect can
        // temporarily have no handle. Neither is a terminal session.
        return ownsSession(game) && (!game.attemptedConnection || game.restartingSession || live(game));
    }

    private static boolean live(Game game) {
        if (game.connecting || game.connected) return true;
        com.limelight.vibe.VibeSessionCoordinator coordinator = game.vibeSessionCoordinator;
        return coordinator != null && coordinator.isReconnecting() && !coordinator.isClosed();
    }

    public static boolean available(Context context, ComputerDetails device) {
        Game game = Game.getActiveSession();
        if (!ownsSession(game) || device == null || device.uuid == null || device.uuid.isEmpty()
                || !device.uuid.equals(game.pcUuid) || !live(game)) {
            return false;
        }
        // A newly loaded card may have neither pairState nor runningGameId.
        // Only the saved identity counts, never a shared address or a host name.
        if (VibeEd25519IdentityManager.requiresPairing(context, device.uuid)) return false;
        return new VibeEd25519IdentityManager(context).getPinnedHost(device.uuid) != null
                || (game.conn != null && device.serverCert != null);
    }

    public static boolean open(Activity activity, ComputerDetails device) {
        // Recheck on the UI thread: the user may have revoked the pairing
        // after the row was drawn. No launch payload, probe or new handshake.
        if (!available(activity, device)) return false;
        activity.startActivity(new Intent(activity, Game.class).addFlags(
                Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT));
        return true;
    }
}
