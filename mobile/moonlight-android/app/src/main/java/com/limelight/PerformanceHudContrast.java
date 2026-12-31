package com.limelight;

import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Handler;
import android.os.SystemClock;
import android.view.PixelCopy;
import android.view.Surface;
import android.view.SurfaceView;
import android.widget.TextView;

import androidx.annotation.RequiresApi;
import androidx.core.content.ContextCompat;
import androidx.core.view.OneShotPreDrawListener;

import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/** Sample only the video under the stats, never the composited window or the HUD itself. */
final class PerformanceHudContrast {
    private static final int COLS = 24, ROWS = 4;
    private static final ThreadPoolExecutor COPIES = new ThreadPoolExecutor(
            0, 1, 5, TimeUnit.SECONDS, new ArrayBlockingQueue<>(1),
            r -> new Thread(r, "VV-HudContrast"));
    private final int[] pixels = new int[COLS * ROWS];
    private final int[] origin = new int[2];
    private Bitmap sample;
    private TextView active;
    private boolean light, pending;
    private long nextSample;

    // Called on the existing stats tick, even when the numbers have not changed.
    void update(TextView target, SurfaceView video) {
        if (active != target) {
            active = target;
            applyPalette(target, light);
            nextSample = 0;
        }
        if (Build.VERSION.SDK_INT < 26 || video == null || pending ||
                !target.isShown() || !video.isShown() || SystemClock.uptimeMillis() < nextSample) return;
        if (target.isLayoutRequested()) {
            OneShotPreDrawListener.add(target, () -> sample(target, video));
        } else {
            sample(target, video);
        }
    }

    static void applyPalette(TextView target, boolean light) {
        target.setTextColor(light ? ContextCompat.getColor(target.getContext(), R.color.perf_hud_ink)
                : Color.WHITE);
        if (target.getBackground() instanceof GradientDrawable) {
            ((GradientDrawable) target.getBackground().mutate()).setColor(ContextCompat.getColor(
                    target.getContext(), light ? R.color.perf_hud_light : R.color.perf_hud_dark));
        }
    }

    private void select(boolean next) {
        if (light == next) return;
        light = next;
        applyPalette(active, light);
    }

    static boolean lightBackground(int[] samples, boolean previous) {
        long sum = 0;
        for (int pixel : samples) {
            sum += 54 * Color.red(pixel) + 183 * Color.green(pixel) + 19 * Color.blue(pixel);
        }
        // Hysteresis keeps midtones and scrolling text from flipping the palette each tick.
        return sum >= (previous ? 136L : 174L) * 256 * samples.length;
    }

    static Rect sourceRect(Rect hud, Rect video, int width, int height) {
        if (video.isEmpty() || width <= 0 || height <= 0) return null;
        Rect overlap = new Rect(hud);
        if (!overlap.intersect(video) ||
                2L * overlap.width() * overlap.height() < (long) hud.width() * hud.height()) return null;
        overlap.offset(-video.left, -video.top);
        double sx = (double) width / video.width(), sy = (double) height / video.height();
        return new Rect((int) (overlap.left * sx), (int) (overlap.top * sy),
                Math.min(width, (int) Math.ceil(overlap.right * sx)),
                Math.min(height, (int) Math.ceil(overlap.bottom * sy)));
    }

    @RequiresApi(26)
    private void sample(TextView target, SurfaceView video) {
        Handler ui = target.getHandler();
        if (target != active || ui == null || pending || !target.isShown() || !video.isShown()
                || target.getWindowVisibility() != android.view.View.VISIBLE) return;
        nextSample = SystemClock.uptimeMillis() + 800;
        target.getLocationInWindow(origin);
        Rect hud = new Rect(origin[0], origin[1], origin[0] + target.getWidth(), origin[1] + target.getHeight());
        video.getLocationInWindow(origin);
        Rect bounds = new Rect(origin[0], origin[1],
                origin[0] + Math.round(video.getWidth() * video.getScaleX()),
                origin[1] + Math.round(video.getHeight() * video.getScaleY()));
        Rect frame = new Rect(video.getHolder().getSurfaceFrame());
        Rect area = sourceRect(hud, bounds, frame.width(), frame.height());
        Surface surface = video.getHolder().getSurface();
        if (area == null || surface == null || !surface.isValid()) {
            select(false);
            return;
        }
        if (sample == null) sample = Bitmap.createBitmap(COLS, ROWS, Bitmap.Config.ARGB_8888);
        pending = true;
        PixelCopy.OnPixelCopyFinishedListener done = result -> {
            pending = false;
            if (target != active || !target.isShown() || !video.isShown() ||
                    surface != video.getHolder().getSurface() || !surface.isValid() ||
                    !frame.equals(video.getHolder().getSurfaceFrame())) return;
            target.getLocationInWindow(origin);
            if (origin[0] != hud.left || origin[1] != hud.top) return;
            if (result != PixelCopy.SUCCESS) {
                select(false);
                return;
            }
            sample.getPixels(pixels, 0, COLS, 0, 0, COLS, ROWS);
            select(lightBackground(pixels, light));
        };
        // Some platform implementations wait for a producer fence inside request().
        // Keep that off the UI, codec and presentation threads. Never queue another read.
        try {
            COPIES.execute(() -> {
                try {
                    PixelCopy.request(surface, area, sample, done, ui);
                } catch (RuntimeException unavailable) {
                    ui.post(() -> done.onPixelCopyFinished(PixelCopy.ERROR_SOURCE_INVALID));
                }
            });
        } catch (RejectedExecutionException busy) {
            pending = false;
        }
    }
}
