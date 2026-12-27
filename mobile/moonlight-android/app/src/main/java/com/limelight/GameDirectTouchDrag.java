package com.limelight;

import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;

import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.vibe.VibeMouseButtons;
import com.limelight.vibe.VibeSessionCoordinator;

/** Promote a stationary single-finger hold to a left drag only once it moves. */
final class GameDirectTouchDrag {
    private final Game game;
    private final GameStylusAndTouchPacketSender sender;
    private long handle, heldAt;
    private int deviceId, pointerId, slopSquared;
    private float downX, downY;
    private boolean dragging;

    GameDirectTouchDrag(Game game, GameStylusAndTouchPacketSender sender) {
        this.game = game;
        this.sender = sender;
    }

    // Arm only after the touch transport has accepted the original DOWN.
    void onDown(MotionEvent event) {
        VibeSessionCoordinator session = game.vibeSessionCoordinator;
        if (game.conn != null || session == null || !session.canDispatchNativeTouchFrames()
                || !event.isFromSource(InputDevice.SOURCE_TOUCHSCREEN) || event.getPointerCount() != 1
                || event.getToolType(0) != MotionEvent.TOOL_TYPE_FINGER || session.getLastButtonFlags() != 0) return;
        handle = session.getActiveClientHandle();
        deviceId = event.getDeviceId();
        pointerId = event.getPointerId(0);
        downX = event.getX();
        downY = event.getY();
        int slop = ViewConfiguration.get(game).getScaledTouchSlop();
        slopSquared = slop * slop;
        heldAt = event.getEventTime() + Math.max(150, game.prefConfig.trackpadDragDropThreshold);
    }

    // The normal input drain already sent the button-up or cleared its local state.
    void reset() {
        handle = 0;
        dragging = false;
    }

    void onDeviceRemoved(int id) {
        if (handle != 0 && deviceId == id) cancel();
    }

    private void cancel() {
        VibeSessionCoordinator session = game.vibeSessionCoordinator;
        if (dragging && session != null && session.getActiveClientHandle() == handle
                && (session.getLastButtonFlags() & VibeMouseButtons.LEFT) != 0) {
            session.dispatchMouseButtonTransition(MouseButtonPacket.BUTTON_LEFT, false);
        }
        reset();
    }

    private boolean outside(float x, float y) {
        float dx = x - downX, dy = y - downY;
        return dx * dx + dy * dy > slopSquared;
    }

    private boolean send(View target, float x, float y, boolean down) {
        float[] xy = sender.getScratchNormXY();
        sender.mapViewPointToStreamNormalized(target, x, y, xy);
        game.cursorRenderer.predict(xy[0], xy[1]);
        return game.vibeSessionCoordinator.dispatchAbsoluteDrag(
                Math.round(xy[0] * 65535), Math.round(xy[1] * 65535), down);
    }

    boolean handle(View target, MotionEvent event, GameVirtualMouse virtualMouse) {
        if (handle == 0) return false;
        int action = event.getActionMasked();
        VibeSessionCoordinator session = game.vibeSessionCoordinator;
        if (session == null || session.getActiveClientHandle() != handle) {
            reset();
            return false;
        }
        if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_CANCEL
                || event.getDeviceId() != deviceId || event.getPointerCount() != 1
                || event.getPointerId(0) != pointerId || event.getToolType(0) != MotionEvent.TOOL_TYPE_FINGER) {
            boolean consumed = dragging && action != MotionEvent.ACTION_DOWN;
            cancel();
            return consumed;
        }
        if (dragging) {
            if (action == MotionEvent.ACTION_UP) {
                if ((event.getFlags() & MotionEvent.FLAG_CANCELED) != 0) cancel();
                else {
                    send(target, event.getX(), event.getY(), false);
                    reset();
                }
            } else if (action == MotionEvent.ACTION_MOVE) {
                send(target, event.getX(), event.getY(), true);
            }
            return true;
        }
        if (action != MotionEvent.ACTION_MOVE) {
            reset();
            return false;
        }
        // The first movement outside touch slop decides the entire gesture.
        // A batched scroll can cross the hold deadline before Android delivers it.
        for (int i = 0; i < event.getHistorySize() && event.getHistoricalEventTime(i) < heldAt; ++i) {
            if (outside(event.getHistoricalX(i), event.getHistoricalY(i))) {
                reset();
                return false;
            }
        }
        if (!outside(event.getX(), event.getY())) return false;
        if (event.getEventTime() < heldAt || session.getLastButtonFlags() != 0
                || !session.sendTouchCancelAllSync()) {
            reset();
            return false;
        }
        sender.clearSensitivityState();
        game.inputDrainCoordinator.recordNativeTouchEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, 0);
        if (virtualMouse != null) virtualMouse.useHardwarePointer();
        dragging = true;
        if (!send(target, downX, downY, true)) cancel();
        else send(target, event.getX(), event.getY(), true);
        return true;
    }
}
