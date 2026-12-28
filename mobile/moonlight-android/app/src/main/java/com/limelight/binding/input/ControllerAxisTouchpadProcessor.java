package com.limelight.binding.input;

import android.os.Build;
import android.view.InputDevice;
import android.view.MotionEvent;

import com.limelight.binding.input.ControllerDeviceContext.GenericControllerContext;
import com.limelight.binding.input.ControllerDeviceContext.InputDeviceContext;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.Vector2d;

/**
 * Analog stick deadzone/axis processor, emulated stick-to-mouse mapper,
 * and DS4/DS5 controller touchpad motion event handler for {@link ControllerHandler}.
 */
final class ControllerAxisTouchpadProcessor {

    private final ControllerHandler h;
    private final Vector2d inputVector = new Vector2d();

    ControllerAxisTouchpadProcessor(ControllerHandler handler) {
        this.h = handler;
    }

    Vector2d populateCachedVector(float x, float y) {
        inputVector.initialize(x, y);
        return inputVector;
    }

    void handleDeadZone(Vector2d stickVector, float deadzoneRadius) {
        if (deadzoneRadius > 0) {
            if (stickVector.getMagnitude() <= deadzoneRadius) {
                stickVector.initialize(0, 0);
            }
        } else {
            double currentMagnitude = stickVector.getMagnitude();
            if (currentMagnitude < 0.01) {
                stickVector.initialize(0, 0);
                return;
            }
            double remainingMagnitude = 1 + deadzoneRadius;
            double normalizedMagnitude = -deadzoneRadius + currentMagnitude * remainingMagnitude;
            if (normalizedMagnitude >= 1) {
                return;
            }
            double scaleFactor = normalizedMagnitude / currentMagnitude;
            stickVector.setX((float) (stickVector.getX() * scaleFactor));
            stickVector.setY((float) (stickVector.getY() * scaleFactor));
        }
    }

    void applyUsbControllerAxes(
            GenericControllerContext context,
            int buttonFlags,
            float leftStickX,
            float leftStickY,
            float rightStickX,
            float rightStickY,
            float leftTrigger,
            float rightTrigger
    ) {
        Vector2d leftStickVector = populateCachedVector(leftStickX, leftStickY);
        handleDeadZone(leftStickVector, context.leftStickDeadzoneRadius);
        context.leftStickX = (short) (leftStickVector.getX() * 0x7FFE);
        context.leftStickY = (short) (-leftStickVector.getY() * 0x7FFE);

        Vector2d rightStickVector = populateCachedVector(rightStickX, rightStickY);
        handleDeadZone(rightStickVector, context.rightStickDeadzoneRadius);
        context.rightStickX = (short) (rightStickVector.getX() * 0x7FFE);
        context.rightStickY = (short) (-rightStickVector.getY() * 0x7FFE);

        if (leftTrigger <= context.triggerDeadzone) {
            leftTrigger = 0;
        }
        if (rightTrigger <= context.triggerDeadzone) {
            rightTrigger = 0;
        }
        context.leftTrigger = (byte) (leftTrigger * 0xFF);
        context.rightTrigger = (byte) (rightTrigger * 0xFF);
        context.inputMap = buttonFlags;

        h.sendControllerInputPacket(context);
    }

    void handleAxisSet(
            InputDeviceContext context,
            float lsX,
            float lsY,
            float rsX,
            float rsY,
            float lt,
            float rt,
            float hatX,
            float hatY
    ) {
        if (context.leftStickXAxis != -1 && context.leftStickYAxis != -1) {
            Vector2d leftStickVector = populateCachedVector(lsX, lsY);
            handleDeadZone(leftStickVector, context.leftStickDeadzoneRadius);
            context.leftStickX = (short) (leftStickVector.getX() * 0x7FFE);
            context.leftStickY = (short) (-leftStickVector.getY() * 0x7FFE);
        }

        if (context.rightStickXAxis != -1 && context.rightStickYAxis != -1) {
            Vector2d rightStickVector = populateCachedVector(rsX, rsY);
            handleDeadZone(rightStickVector, context.rightStickDeadzoneRadius);
            context.rightStickX = (short) (rightStickVector.getX() * 0x7FFE);
            context.rightStickY = (short) (-rightStickVector.getY() * 0x7FFE);
        }

        if (context.leftTriggerAxis != -1 && context.rightTriggerAxis != -1) {
            if (lt != 0) {
                context.leftTriggerAxisUsed = true;
            }
            if (rt != 0) {
                context.rightTriggerAxisUsed = true;
            }
            if (context.triggersIdleNegative) {
                if (context.leftTriggerAxisUsed) {
                    lt = (lt + 1) / 2;
                }
                if (context.rightTriggerAxisUsed) {
                    rt = (rt + 1) / 2;
                }
            }
            if (lt <= context.triggerDeadzone) {
                lt = 0;
            }
            if (rt <= context.triggerDeadzone) {
                rt = 0;
            }
            context.leftTrigger = (byte) (lt * 0xFF);
            context.rightTrigger = (byte) (rt * 0xFF);
        }

        if (context.hatXAxis != -1 && context.hatYAxis != -1) {
            context.inputMap &= ~(ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG);
            if (hatX < -0.5f) {
                context.inputMap |= ControllerPacket.LEFT_FLAG;
                context.hatXAxisUsed = true;
            } else if (hatX > 0.5f) {
                context.inputMap |= ControllerPacket.RIGHT_FLAG;
                context.hatXAxisUsed = true;
            }

            context.inputMap &= ~(ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG);
            if (hatY < -0.5f) {
                context.inputMap |= ControllerPacket.UP_FLAG;
                context.hatYAxisUsed = true;
            } else if (hatY > 0.5f) {
                context.inputMap |= ControllerPacket.DOWN_FLAG;
                context.hatYAxisUsed = true;
            }
        }

        h.sendControllerInputPacket(context);
    }

    boolean handleMotionEvent(InputDeviceContext context, MotionEvent event) {
        if (context == null) {
            return true;
        }
        float lsX = 0, lsY = 0, rsX = 0, rsY = 0, rt = 0, lt = 0, hatX = 0, hatY = 0;
        if (context.leftStickXAxis != -1 && context.leftStickYAxis != -1) {
            lsX = event.getAxisValue(context.leftStickXAxis);
            lsY = event.getAxisValue(context.leftStickYAxis);
        }
        if (context.rightStickXAxis != -1 && context.rightStickYAxis != -1) {
            rsX = event.getAxisValue(context.rightStickXAxis);
            rsY = event.getAxisValue(context.rightStickYAxis);
        }
        if (context.leftTriggerAxis != -1 && context.rightTriggerAxis != -1) {
            lt = event.getAxisValue(context.leftTriggerAxis);
            rt = event.getAxisValue(context.rightTriggerAxis);
        }
        if (context.hatXAxis != -1 && context.hatYAxis != -1) {
            hatX = event.getAxisValue(MotionEvent.AXIS_HAT_X);
            hatY = event.getAxisValue(MotionEvent.AXIS_HAT_Y);
        }
        handleAxisSet(context, lsX, lsY, rsX, rsY, lt, rt, hatX, hatY);
        return true;
    }

    private static float normalizeRawValueWithRange(float value, InputDevice.MotionRange range) {
        value = Math.max(value, range.getMin());
        value = Math.min(value, range.getMax());
        value -= range.getMin();
        return value / range.getRange();
    }

    private boolean sendTouchpadEventForPointer(
            InputDeviceContext context,
            MotionEvent event,
            byte touchType,
            int pointerIndex
    ) {
        float normalizedX = normalizeRawValueWithRange(event.getX(pointerIndex), context.touchpadXRange);
        float normalizedY = normalizeRawValueWithRange(event.getY(pointerIndex), context.touchpadYRange);
        float normalizedPressure = context.touchpadPressureRange != null
                ? normalizeRawValueWithRange(event.getPressure(pointerIndex), context.touchpadPressureRange)
                : 0f;

        return h.conn.sendControllerTouchEvent(
                (byte) context.controllerNumber,
                touchType,
                event.getPointerId(pointerIndex),
                normalizedX,
                normalizedY,
                normalizedPressure) != MoonBridge.LI_ERR_UNSUPPORTED;
    }

    boolean tryHandleTouchpadEvent(MotionEvent event) {
        if (event.getSource() != InputDevice.SOURCE_TOUCHPAD
                && event.getSource() != InputDevice.SOURCE_MOUSE) {
            return false;
        }
        InputDeviceContext context = h.inputDeviceContexts.get(event.getDeviceId());
        if (context == null) {
            return false;
        }

        if (event.getSource() == InputDevice.SOURCE_MOUSE) {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    context.inputMap |= ControllerPacket.TOUCHPAD_FLAG;
                    h.sendControllerInputPacket(context);
                    break;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_CANCEL:
                    context.inputMap &= ~ControllerPacket.TOUCHPAD_FLAG;
                    h.sendControllerInputPacket(context);
                    break;
                default:
                    break;
            }
            return !h.prefConfig.gamepadTouchpadAsMouse;
        }

        byte touchType;
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN:
                touchType = MoonBridge.LI_TOUCH_EVENT_DOWN;
                break;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP:
                touchType = ((event.getFlags() & MotionEvent.FLAG_CANCELED) != 0)
                        ? MoonBridge.LI_TOUCH_EVENT_CANCEL
                        : MoonBridge.LI_TOUCH_EVENT_UP;
                break;
            case MotionEvent.ACTION_MOVE:
                touchType = MoonBridge.LI_TOUCH_EVENT_MOVE;
                break;
            case MotionEvent.ACTION_CANCEL:
                touchType = MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL;
                break;
            case MotionEvent.ACTION_BUTTON_PRESS:
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                        && event.getActionButton() == MotionEvent.BUTTON_PRIMARY) {
                    context.inputMap |= ControllerPacket.TOUCHPAD_FLAG;
                    h.sendControllerInputPacket(context);
                    return !h.prefConfig.gamepadTouchpadAsMouse;
                }
                return false;
            case MotionEvent.ACTION_BUTTON_RELEASE:
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                        && event.getActionButton() == MotionEvent.BUTTON_PRIMARY) {
                    context.inputMap &= ~ControllerPacket.TOUCHPAD_FLAG;
                    h.sendControllerInputPacket(context);
                    return !h.prefConfig.gamepadTouchpadAsMouse;
                }
                return false;
            default:
                return false;
        }

        if (h.prefConfig.gamepadTouchpadAsMouse
                || context.touchpadXRange == null
                || context.touchpadYRange == null) {
            return false;
        }
        // VSP carries the pad click but has no controller contact channel.
        // Do not turn contacts into desktop pointer input without that choice.
        if (h.conn == null) return true;

        if (event.getActionMasked() == MotionEvent.ACTION_MOVE) {
            for (int i = 0; i < event.getPointerCount(); i++) {
                if (!sendTouchpadEventForPointer(context, event, touchType, i)) {
                    return false;
                }
            }
            return true;
        } else if (event.getActionMasked() == MotionEvent.ACTION_CANCEL) {
            return h.conn.sendControllerTouchEvent(
                    (byte) context.controllerNumber,
                    MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL,
                    0, 0, 0, 0) != MoonBridge.LI_ERR_UNSUPPORTED;
        } else {
            return sendTouchpadEventForPointer(context, event, touchType, event.getActionIndex());
        }
    }

    private Vector2d convertRawStickAxisToPixelMovement(short stickX, short stickY) {
        Vector2d vector = new Vector2d();
        vector.initialize(stickX, stickY);
        vector.scalarMultiply(1 / 32766.0f);
        vector.scalarMultiply(4);
        if (vector.getMagnitude() > 0) {
            vector.scalarMultiply(Math.pow(vector.getMagnitude(), 2));
        }
        return vector;
    }

    void sendEmulatedMouseMove(
            short x,
            short y,
            boolean mouseEmulationXDown,
            int mouseEmulationPixelMultiplier
    ) {
        Vector2d vector = convertRawStickAxisToPixelMovement(x, y);
        if (vector.getMagnitude() >= 1) {
            short dx = (short) vector.getX(), dy = (short) -vector.getY();
            if (mouseEmulationXDown) {
                dx = (short) (Integer.signum(dx) * mouseEmulationPixelMultiplier);
                dy = (short) (Integer.signum(dy) * mouseEmulationPixelMultiplier);
            }
            if (h.conn == null) h.gamepads.pointer(dx, dy, 0, 0);
            else h.conn.sendMouseMove(dx, dy);
        }
    }

    void sendEmulatedMouseScroll(short x, short y) {
        Vector2d vector = convertRawStickAxisToPixelMovement(x, y);
        if (vector.getMagnitude() >= 1) {
            if (h.conn == null) {
                h.gamepads.pointer(0, 0, (int) vector.getY(), (int) vector.getX());
                return;
            }
            h.conn.sendMouseHighResScroll((short) vector.getY());
            h.conn.sendMouseHighResHScroll((short) vector.getX());
        }
    }
}
