package com.limelight;

import android.os.Build;
import android.os.SystemClock;
import android.view.View;
import android.view.Window;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;

/** Immersive video never takes control of the IME or disables system gestures. */
final class StreamImmersion {
    private final Game game;
    private View anchor;
    private WindowInsetsControllerCompat controller;
    private int retries;
    private long due;
    private boolean applying;
    private boolean imeWasVisible;
    private int visibleBars;
    private final Runnable hide = this::run;
    private final WindowInsetsControllerCompat.OnControllableInsetsChangedListener controls =
            (source, mask) -> {
                if (!applying && (mask & WindowInsetsCompat.Type.navigationBars()) != 0) restore();
            };

    StreamImmersion(Game game) { this.game = game; }

    static boolean fullscreen(Game game) {
        return game.prefConfig != null && game.prefConfig.fullScreen
                && !game.isHidingOverlays && !game.streamBackgrounded && !game.sessionTornDown
                && (Build.VERSION.SDK_INT < 24 || !game.isInMultiWindowMode())
                && (Build.VERSION.SDK_INT < 26 || !game.isInPictureInPictureMode());
    }

    void install(View listenerView) {
        close();
        anchor = listenerView;
        controller = WindowCompat.getInsetsController(game.getWindow(), game.getWindow().getDecorView());
        // Observe a leaf so the keyboard and sidebar retain their own insets.
        ViewCompat.setOnApplyWindowInsetsListener(listenerView, (v, insets) -> {
            boolean ime = insets.isVisible(WindowInsetsCompat.Type.ime());
            int bars = (insets.isVisible(WindowInsetsCompat.Type.navigationBars()) ? 1 : 0)
                    | (insets.isVisible(WindowInsetsCompat.Type.statusBars()) ? 2 : 0);
            if (ime) cancel();
            else if (!applying && fullscreen(game) && !game.isSidebarMenuOpen()) {
                if (imeWasVisible) restore();
                else if ((bars & ~visibleBars) != 0) {
                    // A swipe can reveal navigation independently of the status bar.
                    // Give the gesture a chance to finish and retry once after its animation.
                    retries = Math.max(1, retries);
                    request(350);
                }
            }
            imeWasVisible = ime;
            visibleBars = bars;
            return insets;
        });
        if (Build.VERSION.SDK_INT >= 30) controller.addOnControllableInsetsChangedListener(controls);
        apply(game);
        restore();
    }

    // A progress dialog can still own navigation bars after the first frame.
    // Retry only around focus/IME/session transitions, never per video frame.
    void restore() {
        if (anchor == null || applying || game.sessionTornDown || game.streamBackgrounded) return;
        retries = 2;
        request(0);
    }

    void request(int delay) {
        if (anchor == null || game.sessionTornDown || game.streamBackgrounded) return;
        long next = SystemClock.uptimeMillis() + delay;
        if (due != 0 && due <= next) return;
        if (due != 0) anchor.removeCallbacks(hide);
        due = next;
        anchor.postDelayed(hide, delay);
    }

    private void run() {
        due = 0;
        if (anchor == null || !game.hasWindowFocus() || game.isFinishing() || game.sessionTornDown
                || game.streamBackgrounded || game.isHidingOverlays || game.isSidebarMenuOpen()) return;
        if (imeVisible(game)) return;
        applying = true;
        try {
            apply(game);
        } finally {
            applying = false;
        }
        if (retries > 0 && fullscreen(game)) {
            request(retries-- == 2 ? 120 : 350);
        }
    }

    void cancel() {
        if (anchor != null) anchor.removeCallbacks(hide);
        due = 0;
        retries = 0;
    }

    void close() {
        cancel();
        if (controller != null && Build.VERSION.SDK_INT >= 30)
            controller.removeOnControllableInsetsChangedListener(controls);
        if (anchor != null) ViewCompat.setOnApplyWindowInsetsListener(anchor, null);
        controller = null;
        anchor = null;
        imeWasVisible = false;
        visibleBars = 0;
    }

    private static boolean imeVisible(Game game) {
        WindowInsetsCompat insets = ViewCompat.getRootWindowInsets(game.getWindow().getDecorView());
        // A keyboard-open request can outlive the old surface after a resume.
        return insets != null ? insets.isVisible(WindowInsetsCompat.Type.ime())
                : game.overlaySidebarHelper.isImeCurrentlyVisible();
    }

    static void apply(Game game) {
        if (game.isFinishing() || game.sessionTornDown || game.streamBackgrounded || game.isHidingOverlays) return;
        Window window = game.getWindow();
        View decor = window.getDecorView();
        boolean enabled = fullscreen(game);
        if (enabled && (game.isSidebarMenuOpen() || imeVisible(game))) return;
        WindowInsetsControllerCompat controller = WindowCompat.getInsetsController(window, decor);
        WindowCompat.setDecorFitsSystemWindows(window, !enabled);
        if (enabled) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) window.setNavigationBarContrastEnforced(false);
            controller.setSystemBarsBehavior(WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            controller.hide(WindowInsetsCompat.Type.systemBars());
        } else {
            controller.setSystemBarsBehavior(WindowInsetsControllerCompat.BEHAVIOR_DEFAULT);
            controller.show(WindowInsetsCompat.Type.systemBars());
        }
    }
}
