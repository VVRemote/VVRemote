package com.limelight.binding.input.touch;

public interface TouchContext {
    int getActionIndex();
    void setPointerCount(int pointerCount);
    boolean touchDownEvent(int eventX, int eventY, long eventTime, boolean isNewFinger);
    boolean touchMoveEvent(int eventX, int eventY, long eventTime);
    void touchUpEvent(int eventX, int eventY, long eventTime);
    void cancelTouch();
    boolean isCancelled();

    /**
     * Deterministically cancels all active gestures, momentum/tap/drag timers, and flushes any
     * held mouse button releases when entering overlays, PiP, backgrounding, or session teardown.
     */
    default void cancelActiveGestureAndTimers() {
        cancelTouch();
        setPointerCount(0);
    }
}
