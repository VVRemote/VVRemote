package com.limelight.binding.input.touch;

import android.os.Handler;
import android.os.Looper;
import android.view.View;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.MouseButtonPacket;

public class AbsoluteTouchContext implements TouchContext {
    private int lastTouchDownX = 0;
    private int lastTouchDownY = 0;
    private long lastTouchDownTime = 0;
    private int lastTouchUpX = 0;
    private int lastTouchUpY = 0;
    private long lastTouchUpTime = 0;
    private int lastTouchLocationX = 0;
    private int lastTouchLocationY = 0;
    private boolean cancelled;
    private boolean confirmedLongPress;
    private boolean confirmedTap;

    private final byte buttonPrimary;
    private final byte buttonSecondary;

    private final Runnable longPressRunnable = new Runnable() {
        @Override
        public void run() {
            if (cancelled) {
                return;
            }
            cancelTapDownTimer();

            confirmedLongPress = true;
            if (confirmedTap) {
                confirmedTap = false;
                conn.sendMouseButtonUp(buttonPrimary);
            }
            conn.sendMouseButtonDown(buttonSecondary);
        }
    };

    private final Runnable tapDownRunnable = new Runnable() {
        @Override
        public void run() {
            if (!cancelled) {
                tapConfirmed();
            }
        }
    };

    private final NvConnection conn;
    private final int actionIndex;
    private final View targetView;
    private final Handler handler;

    private final Runnable leftButtonUpRunnable = new Runnable() {
        @Override
        public void run() {
            if (confirmedTap) {
                confirmedTap = false;
                conn.sendMouseButtonUp(buttonPrimary);
            }
        }
    };

    private static final int SCROLL_SPEED_FACTOR = 3;

    private static final int LONG_PRESS_TIME_THRESHOLD = 650;
    private static final int LONG_PRESS_DISTANCE_THRESHOLD = 30;

    private static final int DOUBLE_TAP_TIME_THRESHOLD = 250;
    private static final int DOUBLE_TAP_DISTANCE_THRESHOLD = 60;

    private static final int TOUCH_DOWN_DEAD_ZONE_TIME_THRESHOLD = 100;
    private static final int TOUCH_DOWN_DEAD_ZONE_DISTANCE_THRESHOLD = 20;

    public AbsoluteTouchContext(NvConnection conn, int actionIndex, View view, boolean swapped) {
        this.conn = conn;
        this.actionIndex = actionIndex;
        this.targetView = view;
        this.handler = new Handler(Looper.getMainLooper());

        if (swapped) {
            buttonPrimary = MouseButtonPacket.BUTTON_RIGHT;
            buttonSecondary = MouseButtonPacket.BUTTON_LEFT;
        } else {
            buttonPrimary = MouseButtonPacket.BUTTON_LEFT;
            buttonSecondary = MouseButtonPacket.BUTTON_RIGHT;
        }
    }

    @Override
    public int getActionIndex() {
        return actionIndex;
    }

    @Override
    public boolean touchDownEvent(int eventX, int eventY, long eventTime, boolean isNewFinger) {
        if (!isNewFinger) {
            return true;
        }
        if (confirmedTap) {
            handler.removeCallbacks(leftButtonUpRunnable);
            confirmedTap = false;
            conn.sendMouseButtonUp(buttonPrimary);
        }

        lastTouchLocationX = lastTouchDownX = eventX;
        lastTouchLocationY = lastTouchDownY = eventY;
        lastTouchDownTime = eventTime;
        cancelled = confirmedTap = confirmedLongPress = false;

        if (actionIndex == 0) {
            startTapDownTimer();
            startLongPressTimer();
        }

        return true;
    }

    private boolean distanceExceeds(int deltaX, int deltaY, double limit) {
        return Math.sqrt(Math.pow(deltaX, 2) + Math.pow(deltaY, 2)) > limit;
    }

    private void updatePosition(int eventX, int eventY) {
        eventX = Math.min(Math.max(eventX, 0), targetView.getWidth());
        eventY = Math.min(Math.max(eventY, 0), targetView.getHeight());

        conn.sendMousePosition((short) eventX, (short) eventY, (short) targetView.getWidth(), (short) targetView.getHeight());
    }

    @Override
    public void touchUpEvent(int eventX, int eventY, long eventTime) {
        if (cancelled) {
            return;
        }

        if (actionIndex == 0) {
            cancelLongPressTimer();
            cancelTapDownTimer();

            if (confirmedLongPress) {
                confirmedLongPress = false;
                conn.sendMouseButtonUp(buttonSecondary);
            } else if (confirmedTap) {
                confirmedTap = false;
                conn.sendMouseButtonUp(buttonPrimary);
            } else {
                tapConfirmed();
                handler.removeCallbacks(leftButtonUpRunnable);
                handler.postDelayed(leftButtonUpRunnable, 100);
            }
        }

        lastTouchLocationX = lastTouchUpX = eventX;
        lastTouchLocationY = lastTouchUpY = eventY;
        lastTouchUpTime = eventTime;
    }

    private void startLongPressTimer() {
        cancelLongPressTimer();
        handler.postDelayed(longPressRunnable, LONG_PRESS_TIME_THRESHOLD);
    }

    private void cancelLongPressTimer() {
        handler.removeCallbacks(longPressRunnable);
    }

    private void startTapDownTimer() {
        cancelTapDownTimer();
        handler.postDelayed(tapDownRunnable, TOUCH_DOWN_DEAD_ZONE_TIME_THRESHOLD);
    }

    private void cancelTapDownTimer() {
        handler.removeCallbacks(tapDownRunnable);
    }

    private void tapConfirmed() {
        if (confirmedTap || confirmedLongPress) {
            return;
        }

        confirmedTap = true;
        cancelTapDownTimer();

        if (lastTouchDownTime - lastTouchUpTime > DOUBLE_TAP_TIME_THRESHOLD ||
                distanceExceeds(lastTouchDownX - lastTouchUpX, lastTouchDownY - lastTouchUpY, DOUBLE_TAP_DISTANCE_THRESHOLD)) {
            updatePosition(lastTouchDownX, lastTouchDownY);
        }
        conn.sendMouseButtonDown(buttonPrimary);
    }

    @Override
    public boolean touchMoveEvent(int eventX, int eventY, long eventTime) {
        if (cancelled) {
            return true;
        }

        if (actionIndex == 0) {
            if (distanceExceeds(eventX - lastTouchDownX, eventY - lastTouchDownY, LONG_PRESS_DISTANCE_THRESHOLD)) {
                cancelLongPressTimer();
            }

            if (confirmedTap || distanceExceeds(eventX - lastTouchDownX, eventY - lastTouchDownY, TOUCH_DOWN_DEAD_ZONE_DISTANCE_THRESHOLD)) {
                tapConfirmed();
                updatePosition(eventX, eventY);
            }
        } else if (actionIndex == 1) {
            conn.sendMouseHighResScroll((short) ((eventY - lastTouchLocationY) * SCROLL_SPEED_FACTOR));
        }

        lastTouchLocationX = eventX;
        lastTouchLocationY = eventY;

        return true;
    }

    @Override
    public void cancelTouch() {
        cancelled = true;
        handler.removeCallbacksAndMessages(null);

        if (confirmedLongPress) {
            confirmedLongPress = false;
            conn.sendMouseButtonUp(buttonSecondary);
        } else if (confirmedTap) {
            confirmedTap = false;
            conn.sendMouseButtonUp(buttonPrimary);
        }
    }

    @Override
    public void cancelActiveGestureAndTimers() {
        cancelTouch();
    }

    @Override
    public boolean isCancelled() {
        return cancelled;
    }

    @Override
    public void setPointerCount(int pointerCount) {
        if (actionIndex == 0 && pointerCount > 1) {
            cancelTouch();
        }
    }
}
