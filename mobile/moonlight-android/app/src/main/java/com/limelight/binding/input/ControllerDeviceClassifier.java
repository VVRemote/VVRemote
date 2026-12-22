package com.limelight.binding.input;

import android.content.Context;
import android.hardware.Sensor;
import android.hardware.input.InputManager;
import android.hardware.lights.Light;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Build;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.LimeLog;
import com.limelight.binding.input.ControllerDeviceContext.InputDeviceContext;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import java.lang.reflect.InvocationTargetException;

/**
 * Input device capability classifier & {@link InputDeviceContext} builder.
 *
 * <p>Explicitly protects dual-mode Bluetooth / 2.4GHz mechanical keyboards
 * ({@link InputDevice#KEYBOARD_TYPE_ALPHABETIC} with composite HID gamepad descriptors) so their
 * arrow keys and navigation keys are never hijacked as gamepad D-Pad buttons.</p>
 */
public final class ControllerDeviceClassifier {

    /**
     * Linux evdev button codes ({@code BTN_MISC = 0x100}, {@code BTN_JOYSTICK = 0x120},
     * {@code BTN_GAMEPAD = 0x130}, {@code BTN_DPAD_UP = 0x220}). Standard AT/HID keyboard keys
     * (including arrow keys {@code 103/105/106/108}, Enter {@code 28/96}, Esc {@code 1}) are all {@code < 0x100}.
     */
    private static final int LINUX_EVDEV_GAMEPAD_BTN_MIN = 0x120;

    private ControllerDeviceClassifier() {
    }

    static InputDevice.MotionRange getMotionRangeForJoystickAxis(InputDevice dev, int axis) {
        InputDevice.MotionRange range = dev.getMotionRange(axis, InputDevice.SOURCE_JOYSTICK);
        if (range == null) {
            range = dev.getMotionRange(axis, InputDevice.SOURCE_GAMEPAD);
        }
        return range;
    }

    static boolean hasJoystickAxes(InputDevice device) {
        return (device.getSources() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
                && getMotionRangeForJoystickAxis(device, MotionEvent.AXIS_X) != null
                && getMotionRangeForJoystickAxis(device, MotionEvent.AXIS_Y) != null;
    }

    static boolean hasGamepadButtons(InputDevice device) {
        return (device.getSources() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD;
    }

    private static boolean hasRealGamepadFaceButtons(InputDevice device) {
        try {
            boolean[] present = device.hasKeys(
                    KeyEvent.KEYCODE_BUTTON_A,
                    KeyEvent.KEYCODE_BUTTON_B,
                    KeyEvent.KEYCODE_BUTTON_X,
                    KeyEvent.KEYCODE_BUTTON_Y);
            if (present != null) {
                for (boolean b : present) {
                    if (b) {
                        return true;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    /**
     * Determines whether {@code device} is a game controller.
     *
     * <p>Dual-mode Bluetooth mechanical keyboards ({@code KEYBOARD_TYPE_ALPHABETIC}) often advertise
     * a composite {@code SOURCE_GAMEPAD} HID interface without analog X/Y sticks or real gamepad
     * face buttons; those composite alphabetic keyboards are excluded here.</p>
     */
    public static boolean isGameControllerDevice(InputDevice device) {
        if (device == null) {
            return true;
        }

        if (device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
            // Composite dual-mode BT mechanical keyboard without real analog axes or face buttons
            return hasJoystickAxes(device) && hasRealGamepadFaceButtons(device);
        }

        if (hasJoystickAxes(device) || hasGamepadButtons(device)) {
            return true;
        }

        if (Build.VERSION.SDK_INT == Build.VERSION_CODES.R && device.getId() == -1) {
            for (int id : InputDevice.getDeviceIds()) {
                InputDevice dev = InputDevice.getDevice(id);
                if (dev != null
                        && dev.getKeyboardType() != InputDevice.KEYBOARD_TYPE_ALPHABETIC
                        && (hasJoystickAxes(dev) || hasGamepadButtons(dev))) {
                    return true;
                }
            }
        }

        return device.getKeyboardType() != InputDevice.KEYBOARD_TYPE_ALPHABETIC;
    }

    /**
     * Event-level check guarding against dual-mode Bluetooth mechanical keyboards
     * ({@code KEYBOARD_TYPE_ALPHABETIC}) whose composite HID descriptors expose joystick/gamepad
     * capabilities: arrow keys ({@code KEYCODE_DPAD_*}) and standard keyboard keys from an
     * alphabetic keyboard with keyboard scancodes ({@code < 0x120}) must ALWAYS route to
     * {@link KeyboardTranslator} as extended {@code VK_*} keys rather than gamepad D-Pad buttons.
     */
    public static boolean shouldHandleKeyEventAsController(KeyEvent event) {
        if (event == null) {
            return false;
        }
        InputDevice device = event.getDevice();
        int keyCode = event.getKeyCode();
        int scanCode = event.getScanCode();

        if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
            if (KeyEvent.isGamepadButton(keyCode)) {
                return true;
            }
            return scanCode >= LINUX_EVDEV_GAMEPAD_BTN_MIN;
        }

        // Even if getDevice() is null (e.g. synthetic or unit-test KeyEvent) or virtual (-1),
        // pure SOURCE_KEYBOARD arrow keys with standard AT/HID keyboard arrow scancodes (103..108)
        // without SOURCE_GAMEPAD/SOURCE_JOYSTICK/SOURCE_DPAD are keyboard arrow keys, not gamepads.
        int source = event.getSource();
        if (device == null
                && (source & InputDevice.SOURCE_KEYBOARD) == InputDevice.SOURCE_KEYBOARD
                && (source & (InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_DPAD)) == 0
                && !KeyEvent.isGamepadButton(keyCode)
                && (scanCode == 103 || scanCode == 105 || scanCode == 106 || scanCode == 108)) {
            return false;
        }

        return isGameControllerDevice(device);
    }

    public static short getAttachedControllerMask(Context context) {
        int count = 0;
        short mask = 0;

        InputManager im = (InputManager) context.getSystemService(Context.INPUT_SERVICE);
        if (im != null) {
            for (int id : im.getInputDeviceIds()) {
                InputDevice dev = im.getInputDevice(id);
                if (dev != null && isGameControllerDevice(dev) && hasJoystickAxes(dev)) {
                    LimeLog.info("Counting InputDevice: " + dev.getName());
                    mask |= (short) (1 << count++);
                }
            }
        }

        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(context);
        if (prefs.usbDriver) {
            UsbManager usbManager = (UsbManager) context.getSystemService(Context.USB_SERVICE);
            if (usbManager != null) {
                for (UsbDevice dev : usbManager.getDeviceList().values()) {
                    if (UsbDriverService.shouldClaimDevice(dev, false)
                            && !UsbDriverService.isRecognizedInputDevice(dev)) {
                        LimeLog.info("Counting UsbDevice: " + dev.getDeviceName());
                        mask |= (short) (1 << count++);
                    }
                }
            }
        }

        if (prefs.onscreenController) {
            LimeLog.info("Counting OSC gamepad");
            mask |= 1;
        }

        LimeLog.info("Enumerated " + count + " gamepads");
        return mask;
    }

    static boolean isAssociatedJoystick(InputDevice originalDevice, InputDevice candidate) {
        if (candidate == null || originalDevice == null) {
            return false;
        }
        if ((candidate.getSources() & InputDevice.SOURCE_JOYSTICK) != InputDevice.SOURCE_JOYSTICK) {
            return false;
        }
        if (candidate.getName().equals(originalDevice.getName())) {
            return false;
        }
        return candidate.getDescriptor().equals(originalDevice.getDescriptor());
    }

    static boolean hasButtonUnderTouchpad(InputDevice dev, byte type) {
        if ((dev.getSources() & InputDevice.SOURCE_TOUCHPAD) != InputDevice.SOURCE_TOUCHPAD) {
            return false;
        }
        if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.O) {
            try {
                return (Boolean) dev.getClass().getMethod("hasButtonUnderPad").invoke(dev);
            } catch (NoSuchMethodException | IllegalAccessException
                     | InvocationTargetException | ClassCastException ignored) {
            }
        }
        return type == MoonBridge.LI_CTYPE_PS;
    }

    static boolean isExternal(InputDevice dev) {
        if ("Tinker Board".equals(Build.MODEL)) {
            return true;
        }
        String deviceName = dev.getName();
        if (deviceName != null && (deviceName.contains("gpio")
                || deviceName.contains("joy_key")
                || deviceName.contains("keypad")
                || deviceName.equalsIgnoreCase("NVIDIA Corporation NVIDIA Controller v01.01")
                || deviceName.equalsIgnoreCase("NVIDIA Corporation NVIDIA Controller v01.02")
                || deviceName.equalsIgnoreCase("GR0006"))) {
            LimeLog.info(dev.getName() + " is internal by hardcoded mapping");
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            return dev.isExternal();
        }
        try {
            return (Boolean) dev.getClass().getMethod("isExternal").invoke(dev);
        } catch (NoSuchMethodException | IllegalAccessException
                 | InvocationTargetException | ClassCastException ignored) {
        }
        return true;
    }

    static boolean shouldIgnoreBack(Context activityContext, InputDevice dev) {
        String devName = dev.getName() != null ? dev.getName() : "";
        if (devName.contains("Razer Serval")) {
            return true;
        }
        if (!hasJoystickAxes(dev) && devName.toLowerCase().contains("remote")) {
            return true;
        }
        if (!isExternal(dev)) {
            InputManager im = (InputManager) activityContext.getSystemService(Context.INPUT_SERVICE);
            boolean foundInternalGamepad = false;
            boolean foundInternalSelect = false;
            if (im != null) {
                for (int id : im.getInputDeviceIds()) {
                    InputDevice currentDev = im.getInputDevice(id);
                    if (currentDev == null || isExternal(currentDev)) {
                        continue;
                    }
                    if (currentDev.hasKeys(KeyEvent.KEYCODE_BUTTON_SELECT)[0]) {
                        foundInternalSelect = true;
                    }
                    if (hasGamepadButtons(currentDev)) {
                        foundInternalGamepad = true;
                    }
                }
            }
            return !foundInternalGamepad || foundInternalSelect;
        }
        return !hasJoystickAxes(dev) && !hasGamepadButtons(dev);
    }

    static InputDeviceContext createInputDeviceContext(ControllerHandler handler, InputDevice dev) {
        InputDeviceContext context = new InputDeviceContext(handler);
        String devName = dev.getName();

        LimeLog.info("Creating controller context for device: " + devName);
        context.inputDevice = dev;
        context.name = devName;
        context.id = dev.getId();
        context.external = isExternal(dev);
        context.vendorId = dev.getVendorId();
        context.productId = dev.getProductId();

        context.hasPaddles = MoonBridge.guessControllerHasPaddles(context.vendorId, context.productId);
        context.hasShare = MoonBridge.guessControllerHasShareButton(context.vendorId, context.productId);

        handler.hapticsSensorsHelper.configureVibratorsAndSensors(context, dev);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            for (Light light : dev.getLightsManager().getLights()) {
                if (light.hasRgbControl()) {
                    context.hasRgbLed = true;
                    break;
                }
            }
        }

        boolean[] buttons = dev.hasKeys(
                KeyEvent.KEYCODE_BUTTON_MODE, KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_BACK, 0);
        context.hasMode = buttons[0];
        context.hasSelect = buttons[1] || buttons[2];

        context.touchpadXRange = dev.getMotionRange(MotionEvent.AXIS_X, InputDevice.SOURCE_TOUCHPAD);
        context.touchpadYRange = dev.getMotionRange(MotionEvent.AXIS_Y, InputDevice.SOURCE_TOUCHPAD);
        context.touchpadPressureRange = dev.getMotionRange(MotionEvent.AXIS_PRESSURE, InputDevice.SOURCE_TOUCHPAD);

        context.leftStickXAxis = MotionEvent.AXIS_X;
        context.leftStickYAxis = MotionEvent.AXIS_Y;
        if (getMotionRangeForJoystickAxis(dev, context.leftStickXAxis) != null
                && getMotionRangeForJoystickAxis(dev, context.leftStickYAxis) != null) {
            handler.markHasGameController();
            context.hasJoystickAxes = true;
        }

        context.isDualShockStandaloneTouchpad =
                context.vendorId == 0x054c
                        && devName != null && devName.endsWith(" Touchpad")
                        && dev.getSources() == (InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE);

        InputDevice.MotionRange leftTriggerRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_LTRIGGER);
        InputDevice.MotionRange rightTriggerRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RTRIGGER);
        InputDevice.MotionRange brakeRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_BRAKE);
        InputDevice.MotionRange gasRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_GAS);
        InputDevice.MotionRange throttleRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_THROTTLE);

        if (leftTriggerRange != null && rightTriggerRange != null) {
            context.leftTriggerAxis = MotionEvent.AXIS_LTRIGGER;
            context.rightTriggerAxis = MotionEvent.AXIS_RTRIGGER;
        } else if (brakeRange != null && gasRange != null) {
            context.leftTriggerAxis = MotionEvent.AXIS_BRAKE;
            context.rightTriggerAxis = MotionEvent.AXIS_GAS;
        } else if (brakeRange != null && throttleRange != null) {
            context.leftTriggerAxis = MotionEvent.AXIS_BRAKE;
            context.rightTriggerAxis = MotionEvent.AXIS_THROTTLE;
        } else {
            InputDevice.MotionRange rxRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RX);
            InputDevice.MotionRange ryRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RY);
            if (rxRange != null && ryRange != null && devName != null) {
                if (dev.getVendorId() == 0x054c) {
                    if (dev.hasKeys(KeyEvent.KEYCODE_BUTTON_C)[0]) {
                        context.isNonStandardDualShock4 = true;
                    } else {
                        context.usesLinuxGamepadStandardFaceButtons = true;
                    }
                }
                if (context.isNonStandardDualShock4) {
                    context.leftTriggerAxis = MotionEvent.AXIS_RX;
                    context.rightTriggerAxis = MotionEvent.AXIS_RY;
                    context.hasSelect = true;
                    context.hasMode = true;
                } else {
                    context.rightStickXAxis = MotionEvent.AXIS_RX;
                    context.rightStickYAxis = MotionEvent.AXIS_RY;
                    if (getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_Z) != null
                            && getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RZ) != null) {
                        context.leftTriggerAxis = MotionEvent.AXIS_Z;
                        context.rightTriggerAxis = MotionEvent.AXIS_RZ;
                    }
                }
                context.triggersIdleNegative = true;
            }
        }

        if (context.rightStickXAxis == -1 && context.rightStickYAxis == -1) {
            if (getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_Z) != null
                    && getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RZ) != null) {
                context.rightStickXAxis = MotionEvent.AXIS_Z;
                context.rightStickYAxis = MotionEvent.AXIS_RZ;
            } else if (getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RX) != null
                    && getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RY) != null) {
                context.rightStickXAxis = MotionEvent.AXIS_RX;
                context.rightStickYAxis = MotionEvent.AXIS_RY;
            }
        }

        if (getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_HAT_X) != null
                && getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_HAT_Y) != null) {
            context.hatXAxis = MotionEvent.AXIS_HAT_X;
            context.hatYAxis = MotionEvent.AXIS_HAT_Y;
        }

        if (context.leftStickXAxis != -1 && context.leftStickYAxis != -1) {
            context.leftStickDeadzoneRadius = (float) handler.stickDeadzone;
        }
        if (context.rightStickXAxis != -1 && context.rightStickYAxis != -1) {
            context.rightStickDeadzoneRadius = (float) handler.stickDeadzone;
        }

        if (context.leftTriggerAxis != -1 && context.rightTriggerAxis != -1) {
            InputDevice.MotionRange ltRange = getMotionRangeForJoystickAxis(dev, context.leftTriggerAxis);
            InputDevice.MotionRange rtRange = getMotionRangeForJoystickAxis(dev, context.rightTriggerAxis);
            context.triggerDeadzone = Math.max(Math.abs(ltRange.getFlat()), Math.abs(rtRange.getFlat()));
            if (context.triggerDeadzone < 0.13f || context.triggerDeadzone > 0.30f) {
                context.triggerDeadzone = 0.13f;
            }
        }

        if (dev.getVendorId() == 0x18d1 && dev.getProductId() == 0x2c40) {
            context.backIsStart = true;
            context.modeIsSelect = true;
            context.triggerDeadzone = 0.30f;
            context.hasSelect = true;
            context.hasMode = false;
        }

        context.ignoreBack = shouldIgnoreBack(handler.activityContext, dev);

        if (devName != null) {
            if (devName.contains("ASUS Gamepad")) {
                boolean[] hasStartKey = dev.hasKeys(KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_MENU, 0);
                if (!hasStartKey[0] && !hasStartKey[1]) {
                    context.backIsStart = true;
                    context.modeIsSelect = true;
                    context.hasSelect = true;
                    context.hasMode = false;
                }
                context.triggerDeadzone = 0.30f;
            } else if (devName.contains("SHIELD") || devName.contains("NVIDIA Controller")) {
                if (devName.contains("NVIDIA Controller v01.03") || devName.contains("NVIDIA Controller v01.04")) {
                    context.searchIsMode = true;
                    context.hasMode = true;
                }
            } else if (devName.contains("Razer Serval")) {
                context.isServal = true;
                context.hasMode = true;
                context.hasSelect = true;
            } else if (devName.equals("Xbox Wireless Controller") && gasRange == null) {
                context.isNonStandardXboxBtController = true;
                context.hasMode = true;
                context.hasSelect = true;
            }
        }

        if (dev.getVendorId() == 0x044f && dev.getProductId() == 0xb328) {
            context.hasMode = false;
        }
        return context;
    }
}
