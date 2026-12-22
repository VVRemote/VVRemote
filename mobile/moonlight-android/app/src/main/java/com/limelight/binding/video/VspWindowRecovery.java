package com.limelight.binding.video;

import android.opengl.EGL14;

/** State confined to the compositor thread. Only a successful swap can
 * acknowledge a picture. A lost GL context needs the existing full recovery. */
final class VspWindowRecovery {
    private static final int[] DELAY_MS = {8, 16, 32, 64, 128, 256};
    private int attempts;
    private boolean scheduled;
    private boolean pendingVideo;

    int failed(int error, boolean validTarget, boolean video) {
        pendingVideo |= video;
        if (!validTarget || error == EGL14.EGL_CONTEXT_LOST || error == EGL14.EGL_BAD_CONTEXT
                || error == EGL14.EGL_BAD_DISPLAY || scheduled || attempts == DELAY_MS.length) {
            return -1;
        }
        scheduled = true;
        return DELAY_MS[attempts++];
    }

    boolean takeRetry() {
        if (!scheduled) return false;
        scheduled = false;
        return true;
    }

    boolean submitted(boolean video) {
        boolean acknowledge = video || pendingVideo;
        reset();
        return acknowledge;
    }

    void reset() {
        scheduled = pendingVideo = false;
        attempts = 0;
    }
}
