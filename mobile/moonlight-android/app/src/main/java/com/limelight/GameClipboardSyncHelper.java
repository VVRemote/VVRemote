package com.limelight;

import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.os.Build;
import android.os.PersistableBundle;
import android.widget.Toast;

import com.limelight.nvstream.http.NvHTTP;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;

import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** The UI thread owns the Android clipboard. Network writes are serialized
 * separately from the blocking receive stream and never run on the UI thread. */
final class GameClipboardSyncHelper {
    static final int STOP = 0, SEND = 1, SUBSCRIBE = 3, WAIT = 4;
    static final int LIMIT = 256 * 1024;
    static final String SENSITIVE = "android.content.extra.IS_SENSITIVE";
    interface Channel {
        byte[] command(long handle, int action, byte[] data);
    }

    private final Game game;
    private final Channel channel;
    private final ClipboardManager.OnPrimaryClipChangedListener changes;
    private final ExecutorService outgoing = Executors.newSingleThreadExecutor(task -> {
        Thread thread = new Thread(task, "VSP-ClipboardSend");
        thread.setDaemon(true);
        return thread;
    });

    private volatile int generation;
    private volatile boolean closed;
    private boolean focused, listening, dirtyWhileAway;
    private long seenAt, pendingAt, subscribed;
    private String pending, lastRemote;
    private volatile int localRevision;

    GameClipboardSyncHelper(Game game) {
        this(game, VibeQuicNativeBridge::nativeClipboard);
    }

    GameClipboardSyncHelper(Game game, Channel channel) {
        this.game = game;
        this.channel = channel;
        changes = () -> game.runOnUiThread(this::localChanged);
    }

    private long handle() {
        VibeSessionCoordinator session = game.vibeSessionCoordinator;
        return session != null && !session.isClosed() && game.conn == null
                ? session.getActiveVspClientHandle() : 0;
    }

    private boolean live() {
        return game.connected && !closed && !game.sessionTornDown && game.prefConfig != null
                && !game.isFinishing() && !game.isDestroyed() && game.clipboardManager != null;
    }

    private boolean current(int epoch, long client) {
        return epoch == generation && live() && handle() == client;
    }

    private byte[] command(long client, int action, byte[] text) {
        try {
            return channel.command(client, action, text);
        } catch (RuntimeException | UnsatisfiedLinkError unavailable) {
            return null;
        }
    }

    void start() {
        if (!live()) return;
        focused = game.hasWindowFocus();
        if (game.prefConfig.smartClipboardSync) enable();
    }

    void toggle() {
        if (!live()) return;
        boolean next = !game.prefConfig.smartClipboardSync;
        game.prefConfig.smartClipboardSync = next;
        ProfilesManager.getInstance().writeScopedBoolean(game, StreamPrefContract.KEY_SMART_CLIPBOARD_SYNC, next);
        if (next) enable(); else stop();
    }

    void rebindIfNeeded() {
        if (!listening || !live()) return;
        final long client = handle();
        if (client <= 0 || subscribed == client) return;
        final int epoch = ++generation;
        subscribed = client;
        outgoing.execute(() -> {
            if (closed || generation != epoch) return;
            if (command(client, SUBSCRIBE, null) == null) {
                game.runOnUiThread(() -> subscriptionEnded(epoch, client));
                return;
            }
            if (generation != epoch || closed) {
                command(client, STOP, null);
                return;
            }
            Thread worker = new Thread(() -> receive(epoch, client), "VSP-ClipboardReceive");
            worker.setDaemon(true);
            worker.start();
        });
    }

    private void enable() {
        if (listening || !live()) return;
        final int epoch = ++generation;
        final long client = handle();
        // Do not upload a pre-existing clipboard just because a connection opened.
        seenAt = System.currentTimeMillis();
        dirtyWhileAway = false;
        listening = true;
        game.clipboardManager.addPrimaryClipChangedListener(changes);
        if (client <= 0) return; // Only VSP has a remote change feed.
        subscribed = client;
        outgoing.execute(() -> {
            if (closed || generation != epoch) return;
            boolean accepted = command(client, SUBSCRIBE, null) != null;
            if (!accepted) {
                game.runOnUiThread(() -> subscriptionEnded(epoch, client));
                return;
            }
            if (generation != epoch || closed) {
                command(client, STOP, null);
                return;
            }
            Thread worker = new Thread(() -> receive(epoch, client), "VSP-ClipboardReceive");
            worker.setDaemon(true);
            worker.start();
        });
    }

    private void receive(int epoch, long client) {
        while (!closed && generation == epoch) {
            // Native WAIT sleeps until QUIC delivers a change or the session is cancelled.
            byte[] bytes = command(client, WAIT, null);
            if (bytes == null) break;
            if (bytes.length == 0 || bytes.length > LIMIT) continue;
            String text = new String(bytes, StandardCharsets.UTF_8);
            long arrival = System.currentTimeMillis();
            game.runOnUiThread(() -> {
                if (current(epoch, client) && listening) acceptRemote(text, arrival);
            });
        }
        game.runOnUiThread(() -> subscriptionEnded(epoch, client));
    }

    private void subscriptionEnded(int epoch, long client) {
        if (!current(epoch, client) || !listening) return;
        stop();
        // Only a user action changes the saved preference. Failure stops this subscription only.
        game.prefConfig.smartClipboardSync = false;
        if (game.gameMenuCallbacks != null) game.gameMenuCallbacks.refreshStateIfOpen();
        feedback(R.string.clip_sync_denied, true);
    }

    private void stop() {
        ++generation;
        ++localRevision;
        if (listening && game.clipboardManager != null) {
            game.clipboardManager.removePrimaryClipChangedListener(changes);
        }
        listening = false;
        pending = lastRemote = null;
        dirtyWhileAway = false;
        if (subscribed > 0) command(subscribed, STOP, null);
        subscribed = 0;
    }

    void close() {
        if (closed) return;
        closed = true;
        stop();
        outgoing.shutdownNow();
    }

    boolean handleFocusChange(boolean hasFocus) {
        boolean regained = hasFocus && !focused;
        focused = hasFocus;
        if (!regained || !live() || !listening) return false;
        long stamp = timestamp();
        boolean newLocal = dirtyWhileAway || stamp > seenAt;
        dirtyWhileAway = false;
        String remote = pending;
        pending = null;
        if (remote != null && (!newLocal || stamp < pendingAt)) {
            acceptRemote(remote, pendingAt);
            return true;
        }
        if (newLocal) return sendLocalChange();
        return false;
    }

    private void localChanged() {
        if (!live() || !listening) return;
        if (!focused) {
            dirtyWhileAway = true;
            return;
        }
        sendLocalChange();
    }

    private long timestamp() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return 0;
        try {
            ClipDescription desc = game.clipboardManager.getPrimaryClipDescription();
            return desc == null ? 0 : desc.getTimestamp();
        } catch (RuntimeException blocked) { return 0; }
    }

    static boolean received(ClipDescription desc) {
        if (desc == null) return false;
        if (Build.VERSION.SDK_INT >= 24 && desc.getExtras() != null
                && desc.getExtras().getBoolean(Game.CLIPBOARD_IDENTIFIER)) return true;
        return Game.CLIPBOARD_IDENTIFIER.contentEquals(desc.getLabel() == null ? "" : desc.getLabel());
    }

    static boolean sensitive(ClipDescription desc) {
        return Build.VERSION.SDK_INT >= 24 && desc != null && desc.getExtras() != null
                && desc.getExtras().getBoolean(SENSITIVE);
    }

    static String localText(ClipData clip) {
        if (clip == null || clip.getItemCount() != 1) return null;
        ClipDescription desc = clip.getDescription();
        if (received(desc) || sensitive(desc)) return null;
        CharSequence raw = clip.getItemAt(0).getText();
        if (raw == null || raw.length() == 0 || raw.length() > LIMIT) return null;
        String text = raw.toString();
        return text.indexOf('\0') < 0 && text.getBytes(StandardCharsets.UTF_8).length <= LIMIT ? text : null;
    }

    private boolean sendLocalChange() {
        if (!live() || !focused || !listening) return false;
        String text;
        try {
            ClipDescription desc = game.clipboardManager.getPrimaryClipDescription();
            seenAt = Math.max(seenAt, timestamp());
            if (received(desc) || sensitive(desc)) return false;
            text = localText(game.clipboardManager.getPrimaryClip());
        } catch (RuntimeException blocked) { text = null; }
        if (text == null || text.equals(lastRemote)) return false;
        lastRemote = null;
        final String value = text;
        final int epoch = generation, revision = ++localRevision;
        final long client = handle();
        final NvHTTP legacy = game.conn == null ? null : game.httpConn;
        outgoing.execute(() -> {
            if (closed || generation != epoch || revision != localRevision) return;
            boolean success = false;
            try {
                success = client > 0 ? command(client, SEND, value.getBytes(StandardCharsets.UTF_8)) != null
                        : legacy != null && Boolean.TRUE.equals(legacy.sendClipboard(value));
            } catch (Exception ignored) { /* Never include clipboard contents in logs or errors. */ }
            final boolean sent = success;
            game.runOnUiThread(() -> {
                if (current(epoch, client)) feedback(sent ? R.string.send_clipboard_success : R.string.clip_sync_failed, false);
            });
        });
        return true;
    }

    private void acceptRemote(String text, long arrival) {
        if (!focused || game.streamBackgrounded) {
            pending = text;
            pendingAt = arrival;
            return;
        }
        if (text.equals(lastRemote)) return;
        ClipData clip = ClipData.newPlainText(Game.CLIPBOARD_IDENTIFIER, text);
        if (Build.VERSION.SDK_INT >= 24) {
            PersistableBundle flags = new PersistableBundle();
            flags.putBoolean(Game.CLIPBOARD_IDENTIFIER, true);
            if (game.prefConfig.hideClipboardContent) flags.putBoolean(SENSITIVE, true);
            clip.getDescription().setExtras(flags);
        }
        try {
            lastRemote = text;
            game.clipboardManager.setPrimaryClip(clip);
            seenAt = Math.max(seenAt, timestamp());
            feedback(R.string.get_clipboard_success, false);
        } catch (RuntimeException blocked) {
            lastRemote = null;
            feedback(R.string.clip_sync_failed, false);
        }
    }

    private void feedback(int id, boolean always) {
        if (live() && (always || game.prefConfig.smartClipboardSyncToast))
            Toast.makeText(game, id, Toast.LENGTH_SHORT).show();
    }
}
