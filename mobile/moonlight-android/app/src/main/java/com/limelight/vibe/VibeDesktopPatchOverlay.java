package com.limelight.vibe;

import android.graphics.Bitmap;
import android.graphics.drawable.BitmapDrawable;
import android.view.View;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;

/** A replaceable batch of independent BGRA rectangles over a matching video frame. */
final class VibeDesktopPatchOverlay {
    static final int MAX_PIXELS = VibeDesktopUpdate.MAX_PIXELS;
    private final View target;
    private final Runnable present = this::apply;
    private VibeDesktopUpdate next = new VibeDesktopUpdate(), pending = new VibeDesktopUpdate();
    private final BitmapDrawable[] layers = new BitmapDrawable[VibeDesktopUpdate.MAX_RECTS];
    private int displayed;
    private int[] pixels;
    private boolean scheduled;
    private boolean visible;
    private int currentFrame, ackSerial;
    private long ackHandle;
    private VibeVideoReceiveLoop.FrameSink submitted;
    private boolean haveBase;
    private BitmapDrawable drawable;

    VibeDesktopPatchOverlay(View target) {
        this.target = target;
    }

    static boolean parse(byte[] data, int length, int[] rect) {
        return VibeDesktopUpdate.single(data, length, rect);
    }

    synchronized void video(int frameId) {
        submitted = null;
        currentFrame = frameId;
        haveBase = true;
        if (visible) {
            visible = false;
            schedule();
        }
    }

    synchronized void clear() {
        submitted = null;
        haveBase = false;
        visible = false;
        if (drawable != null || scheduled) schedule();
    }

    void update(int base, byte[] data, int length) { update(0,base,0,data,length); }

    void update(long handle, int base, int serial, byte[] data, int length) {
        update(handle, base, serial, data, length, null);
    }

    synchronized void update(long handle, int base, int serial, byte[] data, int length,
                             VibeVideoReceiveLoop.FrameSink sink) {
        if (!haveBase || base != currentFrame || !next.parse(data, length) || next.moveCount != 0) return;
        // Validate into scratch first. A truncated second rectangle must
        // leave the already scheduled batch and its pixels intact.
        VibeDesktopUpdate old = pending;
        pending = next;
        next = old;
        if (pixels == null) pixels = new int[MAX_PIXELS];
        int at = pending.pixelOffset;
        ByteBuffer.wrap(data, at, length - at).order(ByteOrder.LITTLE_ENDIAN)
                .asIntBuffer().get(pixels, 0, (length - at) / 4);
        submitted = sink;
        ackHandle = handle;
        ackSerial = serial;
        visible = true;
        schedule();
    }

    private void schedule() {
        if (!scheduled) {
            scheduled = true;
            target.postOnAnimation(present);
        }
    }

    private static int scale(int value, int extent) {
        return Math.round(value * (extent / 65535f));
    }

    private synchronized void apply() {
        scheduled = false;
        final int n = visible && target.isAttachedToWindow() ? pending.count : 0;
        for (int i = n; i < displayed; ++i) {
            target.getOverlay().remove(layers[i]);
            layers[i] = null;
        }
        int offset = 0;
        for (int i = 0; i < n; ++i) {
            int[] bounds = pending.rects[i];
            int w = bounds[0], h = bounds[1];
            BitmapDrawable layer = layers[i];
            if (layer == null || layer.getBitmap().getWidth() != w || layer.getBitmap().getHeight() != h) {
                if (layer != null) target.getOverlay().remove(layer);
                Bitmap image = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
                image.setHasAlpha(false);
                layer = new BitmapDrawable(target.getResources(), image);
                layer.setFilterBitmap(true);
                layers[i] = layer;
                target.getOverlay().add(layer);
            }
            layer.getBitmap().setPixels(pixels, offset, w, 0, 0, w, h);
            offset += w*h;
            layer.setBounds(scale(bounds[2], target.getWidth()), scale(bounds[3], target.getHeight()),
                    scale(bounds[4], target.getWidth()), scale(bounds[5], target.getHeight()));
            layer.invalidateSelf();
        }
        displayed = n;
        drawable = layers[0];
        if (n != 0 && target.getWidth() > 0 && target.getHeight() > 0) {
            if (submitted != null) submitted.onDesktopSubmitted();
            if (ackSerial != 0 && ackHandle != 0) {
                VibeQuicNativeBridge.nativePatchPresented(ackHandle, currentFrame, ackSerial);
                ackSerial = 0;
            }
        }
        submitted = null;
    }
}
