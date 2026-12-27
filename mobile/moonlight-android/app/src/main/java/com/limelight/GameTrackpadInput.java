package com.limelight;

import android.os.Build;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.ViewConfiguration;

import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.vibe.VibeMouseButtons;

/** External touchpad gestures and the physical mouse buttons shared across Android capture modes. */
final class GameTrackpadInput {
    private final Game game;
    private boolean dragging, moved, tracking, hardwareClick;
    private int hardwareButtons;
    private int deviceId = -1;
    private int fingers;
    private float x, y, startX, startY, scroll;
    private float remainderX, remainderY;
    private final Runnable holdPressRunnable = new Runnable() {
        @Override
        public void run() {
            if (fingers == 1 && !moved && !dragging && game.connected && game.grabbedInput && !game.isSidebarMenuOpen()) {
                dragging = true;
                GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_LEFT, true);
            }
        }
    };

    GameTrackpadInput(Game game) { this.game = game; }

    static boolean isExternalPointer(MotionEvent event) {
        return event.isFromSource(InputDevice.SOURCE_TOUCHPAD)
                || event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)
                || event.isFromSource(InputDevice.SOURCE_MOUSE)
                || event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE;
    }

    static boolean accepts(MotionEvent event) {
        if (event.isFromSource(InputDevice.SOURCE_TOUCHPAD)) return true;
        if (event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE))
            return event.getToolType(0) != MotionEvent.TOOL_TYPE_MOUSE;
        return event.isFromSource(InputDevice.SOURCE_MOUSE)
                && event.getToolType(0) == MotionEvent.TOOL_TYPE_FINGER;
    }

    private int dp(int value) {
        return Math.round(game.getResources().getDisplayMetrics().density * value);
    }

    private void cancelHoldTimer() {
        if (game.timerHandler != null) {
            game.timerHandler.removeCallbacks(holdPressRunnable);
        }
    }

    void cancel() {
        cancelHoldTimer();
        if (dragging) GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, MouseButtonPacket.BUTTON_LEFT, false);
        setButtons(0);
        dragging = moved = tracking = hardwareClick = false;
        fingers = 0;
        scroll = 0;
        remainderX = remainderY = 0;
        deviceId = -1;
    }

    void onDeviceRemoved(int id) {
        if (id == deviceId) cancel();
    }

    private void setButtons(int buttons) {
        if (buttons == hardwareButtons || game.vibeSessionCoordinator == null) return;
        int previous = game.vibeSessionCoordinator.getLastButtonFlags();
        int next = (previous & ~hardwareButtons) | buttons;
        hardwareButtons = buttons;
        if (next != previous)
            game.vibeSessionCoordinator.dispatchPointerKeyAndWheel(0, 0, 0, 0, next, false, 0, false);
    }

    private void updateHardwareButtons(MotionEvent event, int action, boolean mouseDown) {
        int raw = event.getButtonState();
        boolean press = action == MotionEvent.ACTION_BUTTON_PRESS;
        boolean release = action == MotionEvent.ACTION_BUTTON_RELEASE;
        int edge = Build.VERSION.SDK_INT >= Build.VERSION_CODES.M && (press || release)
                ? event.getActionButton() : 0;
        boolean click = action == MotionEvent.ACTION_DOWN && mouseDown;
        if (!press && !release && !click && raw == 0 && hardwareButtons == 0) return;

        int buttons = VibeMouseButtons.fromMotionEvent(raw, game.prefConfig.mouseNavButtons);
        int changed = VibeMouseButtons.fromMotionEvent(edge, game.prefConfig.mouseNavButtons);
        if (action == MotionEvent.ACTION_UP) {
            buttons = 0;
        } else if (press || click) {
            // Some clickpads only supply the action. A raw finger contact is
            // not a mechanical click and must still allow ordinary motion.
            buttons |= hardwareButtons | changed;
            if (raw == 0 && edge == 0 && buttons == 0) buttons = VibeMouseButtons.LEFT;
        } else if (release) {
            if (edge != 0) buttons = (buttons | hardwareButtons) & ~changed;
        } else if (raw == 0) {
            // A clickpad can alternate between hover and captured moves, both
            // without a button mask. Only an explicit release or UP ends it.
            return;
        }
        cancelHoldTimer();
        hardwareClick = true;
        if (dragging) {
            // Transfer ownership of an already pressed long-hold button.
            hardwareButtons |= VibeMouseButtons.LEFT;
            dragging = false;
        }
        setButtons(buttons);
    }

    // A touchpad can switch between TOUCHPAD, MOUSE and MOUSE_RELATIVE
    // within one press. Keep its button state independent of coordinate mode.
    private void beginEvent(MotionEvent event, int action) {
        if (deviceId != event.getDeviceId() || (action == MotionEvent.ACTION_DOWN && hardwareButtons == 0))
            cancel();
        deviceId = event.getDeviceId();
    }

    boolean handleMouseButtons(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_CANCEL || !game.connected || !game.grabbedInput || game.isSidebarMenuOpen()) {
            cancel();
            return true;
        }
        beginEvent(event, action);
        if (action == MotionEvent.ACTION_SCROLL) return scroll(event);
        updateHardwareButtons(event, action, true);
        if (action == MotionEvent.ACTION_UP) cancel();
        return true;
    }

    private static float relative(MotionEvent event, int axis) {
        float value = event.getAxisValue(axis);
        for (int i = 0; i < event.getHistorySize(); i++)
            value += event.getHistoricalAxisValue(axis, i);
        return value;
    }

    private void move(float dx, float dy, boolean twoFinger) {
        if (game.prefConfig.trackpadSwapAxis) {
            float t = dx;
            dx = dy;
            dy = t;
        }
        if (twoFinger) {
            scroll += dy / Math.max(1, dp(18));
            int ticks = (int) scroll;
            if (ticks != 0) game.mouseVScroll((byte) Math.max(-127, Math.min(127, ticks)));
            scroll -= ticks;
            return;
        }
        remainderX += dx * game.prefConfig.trackpadSensitivityX / 100f;
        remainderY += dy * game.prefConfig.trackpadSensitivityY / 100f;
        int sendX = Math.round(remainderX), sendY = Math.round(remainderY);
        if (sendX != 0 || sendY != 0) {
            game.mouseMove(sendX, sendY);
            remainderX -= sendX;
            remainderY -= sendY;
        }
    }

    boolean scroll(MotionEvent event) {
        cancelHoldTimer();
        if (fingers > 0) moved = true;
        int vertical = Math.round(event.getAxisValue(MotionEvent.AXIS_VSCROLL) * 120f);
        int horizontal = Math.round(event.getAxisValue(MotionEvent.AXIS_HSCROLL) * 120f);
        if (game.conn != null) {
            if (vertical != 0) game.conn.sendMouseHighResScroll((short) vertical);
            if (horizontal != 0) game.conn.sendMouseHighResHScroll((short) horizontal);
        } else if (game.vibeSessionCoordinator != null && (vertical != 0 || horizontal != 0)) {
            game.vibeSessionCoordinator.dispatchPointerKeyAndWheel(0, 0, vertical, horizontal,
                    game.vibeSessionCoordinator.getLastButtonFlags(), false, 0, false);
        }
        return true;
    }

    boolean handle(MotionEvent event) {
        if (!game.connected || !game.grabbedInput || game.isSidebarMenuOpen()) {
            cancel();
            return true;
        }
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_CANCEL) { cancel(); return true; }
        beginEvent(event, action);
        if (action == MotionEvent.ACTION_SCROLL) return scroll(event);
        // DOWN on a mouse source represents a press even if the clickpad
        // identifies the tool as a finger. Raw TOUCHPAD contacts remain taps.
        boolean mouseDown = action == MotionEvent.ACTION_DOWN && event.getPointerCount() == 1
                && !isSwipe(event) && (event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE
                || event.isFromSource(InputDevice.SOURCE_MOUSE)
                || event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE));
        updateHardwareButtons(event, action, mouseDown);
        if (action == MotionEvent.ACTION_HOVER_EXIT) { tracking = false; return true; }
        if (action == MotionEvent.ACTION_DOWN) {
            fingers = 1;
            tracking = true;
            x = startX = event.getX();
            y = startY = event.getY();
            if (!hardwareClick && game.timerHandler != null && game.prefConfig != null) {
                game.timerHandler.postDelayed(
                        holdPressRunnable,
                        Math.max(150, game.prefConfig.trackpadDragDropThreshold));
            }
        } else if (action == MotionEvent.ACTION_POINTER_DOWN) {
            cancelHoldTimer();
            fingers = Math.max(fingers, event.getPointerCount());
        } else if (action == MotionEvent.ACTION_MOVE || action == MotionEvent.ACTION_HOVER_MOVE
                || action == MotionEvent.ACTION_HOVER_ENTER) {
            float nx = event.getX(), ny = event.getY();
            boolean captured = event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE);
            float rx = relative(event, captured ? MotionEvent.AXIS_X : MotionEvent.AXIS_RELATIVE_X);
            float ry = relative(event, captured ? MotionEvent.AXIS_Y : MotionEvent.AXIS_RELATIVE_Y);
            boolean swipe = isSwipe(event);
            // A thumb pressing the clickpad while another finger moves is
            // a drag. Only unpressed two-finger motion is a scroll gesture.
            boolean scrollGesture = hardwareButtons == 0 && !dragging && (swipe || event.getPointerCount() == 2);
            if (captured || rx != 0 || ry != 0) {
                if (rx != 0 || ry != 0) {
                    startMotion(event, scrollGesture);
                    move(rx, ry, scrollGesture);
                }
                x = nx; y = ny; tracking = true;
                return true;
            }
            if (!tracking || action == MotionEvent.ACTION_HOVER_ENTER) {
                x = startX = nx; y = startY = ny; tracking = true;
                return true;
            }
            if (!moved && fingers > 0 && !dragging && hardwareButtons == 0 &&
                    Math.hypot(nx - startX, ny - startY) < ViewConfiguration.get(game).getScaledTouchSlop()) {
                return true;
            }
            startMotion(event, scrollGesture);
            if (hardwareButtons != 0 || fingers < 2 || (fingers == 2 && event.getPointerCount() == 2))
                move(nx - x, ny - y, scrollGesture);
            x = nx;
            y = ny;
        } else if (action == MotionEvent.ACTION_UP) {
            cancelHoldTimer();
            if (!hardwareClick && !moved && !dragging && (fingers == 1 || fingers == 2)) {
                byte button = fingers == 1 ? MouseButtonPacket.BUTTON_LEFT : MouseButtonPacket.BUTTON_RIGHT;
                GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, button, true);
                GameMouseModeSwitcher.sendMouseButtonPreferConnOrVsp(game, button, false);
            }
            cancel();
        }
        return true;
    }

    private static boolean isSwipe(MotionEvent event) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                && event.getClassification() == MotionEvent.CLASSIFICATION_TWO_FINGER_SWIPE;
    }

    private void startMotion(MotionEvent event, boolean scrollGesture) {
        if (moved) return;
        cancelHoldTimer();
        // A batched relative move can arrive before the delayed hold callback.
        if (!scrollGesture && !hardwareClick && !dragging && fingers == 1
                && event.getEventTime() - event.getDownTime() >= Math.max(150, game.prefConfig.trackpadDragDropThreshold)) {
            holdPressRunnable.run();
        }
        moved = true;
    }
}
