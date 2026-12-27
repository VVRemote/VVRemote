package com.limelight;

import android.graphics.RectF;
import android.view.View;
import android.view.ViewGroup;

import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;
import com.limelight.vibe.VibeLocalCursorOverlayView;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;

import java.util.ArrayDeque;

/** Local cursor, independent of the video decoder and of the floating three-button mouse. */
final class GameCursorRenderer {
    private final Game game;
    private final RectF image = new RectF();
    private final RectF clip = new RectF();
    private final float[] point = new float[2];
    private final View.OnLayoutChangeListener layout = (v,l,t,r,b,ol,ot,or,ob) -> position();
    private VibeLocalCursorOverlayView overlay;
    private View surface;
    private volatile long handle;
    private float x = -1, y = -1;
    private final ArrayDeque<Update> updates = new ArrayDeque<>();
    private boolean scheduled, changingMode;
    private int lastKind;
    private long lastHash;
    private int lastHotX, lastHotY;
    private final Runnable draw = this::drain;

    private static final class Update {
        final int[] meta;
        final byte[] pixels;
        Update(int[] meta, byte[] pixels) { this.meta = meta; this.pixels = pixels; }
    }

    GameCursorRenderer(Game game) { this.game = game; }

    boolean available() {
        VibeSessionCoordinator session = game.vibeSessionCoordinator;
        return game.conn == null && session != null && !session.isClosed()
                && session.getActiveVspClientHandle() > 0L;
    }

    boolean toggleIfAvailable() {
        if (!available() || game.prefConfig == null) return false;
        if (changingMode) return true;
        final long current = game.vibeSessionCoordinator.getActiveVspClientHandle();
        boolean next = !game.prefConfig.enableVspLocalHwCursor;
        changingMode = true;
        new Thread(() -> {
            int result = VibeQuicNativeBridge.nativeSetCursorMode(current, next);
            game.runOnUiThread(() -> {
                changingMode = false;
                if (!available() || current != game.vibeSessionCoordinator.getActiveVspClientHandle()) return;
                if (result == 0) {
                    game.prefConfig.enableVspLocalHwCursor = next;
                    ProfilesManager.getInstance().writeScopedBoolean(game, StreamPrefContract.KEY_VSP_LOCAL_HW_CURSOR, next);
                    game.vibeSessionCoordinator.setLocalCursorOverlayEnabled(next);
                    position();
                } else {
                    android.widget.Toast.makeText(game, R.string.cursor_mode_failed, android.widget.Toast.LENGTH_SHORT).show();
                }
                if (game.gameMenuCallbacks != null) game.gameMenuCallbacks.refreshStateIfOpen();
            });
        }, "Vibe-CursorMode").start();
        return true;
    }

    boolean start() {
        if (!available() || game.streamContainer == null || !VibeQuicNativeBridge.isNativeLoaded()) return false;
        long current = game.vibeSessionCoordinator.getActiveVspClientHandle();
        if (handle == current) return false;
        close();
        overlay = game.vibeSessionCoordinator.getLocalCursorOverlay();
        surface = game.streamContainer.getSurfaceView();
        if (overlay == null || surface == null) return false;
        handle = current;
        lastKind = 0;
        lastHash = 0;
        x = y = -1;
        // The system pointer is restored by the normal input-release path.
        game.cursorVisible = false;
        if (game.grabbedInput && game.inputCaptureProvider != null) game.inputCaptureProvider.hideCursor();
        overlay.setUserEnabled(game.prefConfig.enableVspLocalHwCursor);
        overlay.setSuppressed(false);
        game.touchPointerController.refreshVirtualMouse();
        surface.addOnLayoutChangeListener(layout);
        game.streamContainer.addOnLayoutChangeListener(layout);
        Thread worker = new Thread(() -> receive(current), "Vibe-Cursor");
        worker.setDaemon(true);
        worker.start();
        return true;
    }

    void close() {
        handle = 0;
        if (surface != null) surface.removeOnLayoutChangeListener(layout);
        if (game.streamContainer != null) game.streamContainer.removeOnLayoutChangeListener(layout);
        if (overlay != null) {
            overlay.removeCallbacks(draw);
            overlay.updatePointerPosition(-1, -1);
            overlay.clearCursorCache();
        }
        synchronized (updates) { updates.clear(); scheduled = false; }
        surface = null;
        overlay = null;
    }

    private void receive(long current) {
        while (handle == current) {
            int[] meta = new int[11];
            byte[] pixels = VibeQuicNativeBridge.nativeWaitCursor(current, meta);
            if (pixels == null) break;
            synchronized (updates) {
                if (handle != current || overlay == null) return;
                Update last = updates.peekLast();
                if (pixels.length == 0 && last != null && last.pixels.length == 0 && last.meta[0] == meta[0]) {
                    updates.removeLast();
                }
                if (updates.size() >= 32) updates.removeFirst();
                updates.addLast(new Update(meta, pixels));
                if (!scheduled) {
                    scheduled = true;
                    overlay.postOnAnimation(draw);
                }
            }
        }
    }

    private void drain() {
        if (handle == 0 || overlay == null || !available()
                || game.vibeSessionCoordinator.getActiveVspClientHandle() != handle) {
            synchronized (updates) { updates.clear(); scheduled = false; }
            return;
        }
        Update next;
        while (true) {
            synchronized (updates) {
                next = updates.pollFirst();
                if (next == null) { scheduled = false; break; }
            }
            int[] m = next.meta;
            long hash = ((long)m[8] << 32) | (m[7] & 0xffffffffL);
            int kind = m[2] == 0 ? VibeProtocolConstants.CURSOR_KIND_HIDDEN : m[1];
            if (kind != lastKind || lastHash != hash || lastHotX != m[3] || lastHotY != m[4]
                    || next.pixels.length > 0) {
                overlay.applyWireCursorShapeMessage(m[0], hash, m[2] != 0, m[1],
                        m[5], m[6], m[3], m[4], next.pixels);
                lastKind = kind;
                lastHash = hash;
                lastHotX = m[3];
                lastHotY = m[4];
            }
            if (m[9] >= 0 && m[10] >= 0) {
                x = m[9] / 65535f;
                y = m[10] / 65535f;
            }
        }
        position();
    }

    void predict(float u, float v) {
        if (handle == 0 || overlay == null || !overlay.isUserEnabled()) return;
        x = u;
        y = v;
        position();
    }

    static boolean project(View surface, ViewGroup parent, float u, float v, float[] point, RectF bounds, RectF clip) {
        if (!(u >= 0 && u <= 1 && v >= 0 && v <= 1) || surface.getWidth() <= 0 || surface.getHeight() <= 0) return false;
        point[0] = u * (surface.getWidth() - 1);
        point[1] = v * (surface.getHeight() - 1);
        bounds.set(0, 0, surface.getWidth(), surface.getHeight());
        View child = surface;
        while (child != parent) {
            if (!(child.getParent() instanceof ViewGroup)) return false;
            ViewGroup group = (ViewGroup) child.getParent();
            child.getMatrix().mapPoints(point);
            child.getMatrix().mapRect(bounds);
            int dx = child.getLeft() - group.getScrollX(), dy = child.getTop() - group.getScrollY();
            point[0] += dx;
            point[1] += dy;
            bounds.offset(dx, dy);
            if (!bounds.intersect(0, 0, group.getWidth(), group.getHeight())) return false;
            child = group;
        }
        clip.set(bounds);
        return bounds.contains(point[0], point[1]);
    }

    private void position() {
        if (overlay == null || surface == null || !(overlay.getParent() instanceof ViewGroup)) return;
        if (game.isHidingOverlays || game.streamBackgrounded || !project(surface, (ViewGroup) overlay.getParent(),
                x, y, point, image, clip)) {
            overlay.updatePointerPosition(-1, -1);
            return;
        }
        if (game.displayWidth > 0 && game.displayHeight > 0) {
            float sx = surface.getWidth() * Math.abs(surface.getScaleX() * game.streamContainer.getScaleX()) / game.displayWidth;
            float sy = surface.getHeight() * Math.abs(surface.getScaleY() * game.streamContainer.getScaleY()) / game.displayHeight;
            overlay.setVideoScale(Math.min(sx, sy));
        }
        overlay.updatePointerPosition(point[0], point[1]);
        overlay.clipToImage(clip);
    }
}
