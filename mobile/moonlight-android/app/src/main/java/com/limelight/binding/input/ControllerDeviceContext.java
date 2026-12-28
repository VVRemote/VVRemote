package com.limelight.binding.input;

import android.app.Activity;
import android.hardware.Sensor;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.hardware.lights.LightsManager;
import android.os.Build;
import android.os.Handler;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.widget.Toast;

import com.limelight.GameMenu;
import com.limelight.R;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.cgutman.shieldcontrollerextensions.SceManager;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/**
 * Controller state containers ({@link GenericControllerContext}, {@link InputDeviceContext},
 * {@link UsbDeviceContext}) extracted from {@link ControllerHandler}.
 */
final class ControllerDeviceContext {

    static final int BATTERY_RECHECK_INTERVAL_MS = 120 * 1000;

    static final Map<Integer, Integer> ANDROID_TO_LI_BUTTON_MAP = Map.ofEntries(
            Map.entry(KeyEvent.KEYCODE_BUTTON_A, ControllerPacket.A_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_B, ControllerPacket.B_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_X, ControllerPacket.X_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_Y, ControllerPacket.Y_FLAG),
            Map.entry(KeyEvent.KEYCODE_DPAD_UP, ControllerPacket.UP_FLAG),
            Map.entry(KeyEvent.KEYCODE_DPAD_DOWN, ControllerPacket.DOWN_FLAG),
            Map.entry(KeyEvent.KEYCODE_DPAD_LEFT, ControllerPacket.LEFT_FLAG),
            Map.entry(KeyEvent.KEYCODE_DPAD_RIGHT, ControllerPacket.RIGHT_FLAG),
            Map.entry(KeyEvent.KEYCODE_DPAD_UP_LEFT, ControllerPacket.UP_FLAG | ControllerPacket.LEFT_FLAG),
            Map.entry(KeyEvent.KEYCODE_DPAD_UP_RIGHT, ControllerPacket.UP_FLAG | ControllerPacket.RIGHT_FLAG),
            Map.entry(KeyEvent.KEYCODE_DPAD_DOWN_LEFT, ControllerPacket.DOWN_FLAG | ControllerPacket.LEFT_FLAG),
            Map.entry(KeyEvent.KEYCODE_DPAD_DOWN_RIGHT, ControllerPacket.DOWN_FLAG | ControllerPacket.RIGHT_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_L1, ControllerPacket.LB_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_R1, ControllerPacket.RB_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_THUMBL, ControllerPacket.LS_CLK_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_THUMBR, ControllerPacket.RS_CLK_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_START, ControllerPacket.PLAY_FLAG),
            Map.entry(KeyEvent.KEYCODE_MENU, ControllerPacket.PLAY_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_SELECT, ControllerPacket.BACK_FLAG),
            Map.entry(KeyEvent.KEYCODE_BACK, ControllerPacket.BACK_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_MODE, ControllerPacket.SPECIAL_BUTTON_FLAG),
            Map.entry(KeyEvent.KEYCODE_MEDIA_RECORD, ControllerPacket.MISC_FLAG),
            Map.entry(KeyEvent.KEYCODE_BUTTON_1, ControllerPacket.TOUCHPAD_FLAG)
    );

    private ControllerDeviceContext() {
    }

    static class GenericControllerContext implements GameInputDevice {
        final ControllerHandler owner;

        public int id;
        public boolean external;
        public int vendorId;
        public int productId;

        public float leftStickDeadzoneRadius;
        public float rightStickDeadzoneRadius;
        public float triggerDeadzone;

        public boolean assignedControllerNumber;
        public boolean reservedControllerNumber;
        public short controllerNumber;

        public int inputMap = 0;
        public byte leftTrigger = 0x00;
        public byte rightTrigger = 0x00;
        public short rightStickX = 0x0000;
        public short rightStickY = 0x0000;
        public short leftStickX = 0x0000;
        public short leftStickY = 0x0000;

        public boolean mouseEmulationActive;
        public boolean mouseEmulationXDown = false;
        public int mouseEmulationPixelMultiplier = 1;
        public int mouseEmulationLastInputMap;
        public final int mouseEmulationReportPeriod = 50;
        private boolean motionScheduled;

        synchronized void scheduleMouseMotion() {
            if (motionScheduled || !mouseEmulationActive) return;
            if (owner.conn == null && (!owner.gamepads.canPoint()
                    || (leftStickX | leftStickY | rightStickX | rightStickY) == 0)) return;
            motionScheduled = owner.mainThreadHandler.postDelayed(mouseEmulationRunnable, mouseEmulationReportPeriod);
        }

        synchronized void cancelMouseMotion() {
            if (owner.conn == null) owner.gamepads.mouseButtons(mouseEmulationLastInputMap, 0);
            mouseEmulationLastInputMap = 0;
            mouseEmulationXDown = false;
            motionScheduled = false;
            owner.mainThreadHandler.removeCallbacks(mouseEmulationRunnable);
        }

        public final Runnable mouseEmulationRunnable = new Runnable() {
            @Override
            public void run() {
                synchronized (GenericControllerContext.this) { motionScheduled = false; }
                if (!mouseEmulationActive) {
                    return;
                }
                PreferenceConfiguration prefConfig = owner.prefConfig;
                ControllerAxisTouchpadProcessor axisProcessor = owner.axisProcessor;
                if (prefConfig.analogStickForScrolling == PreferenceConfiguration.AnalogStickForScrolling.RIGHT) {
                    axisProcessor.sendEmulatedMouseMove(
                            leftStickX, leftStickY, mouseEmulationXDown, mouseEmulationPixelMultiplier);
                    axisProcessor.sendEmulatedMouseScroll(rightStickX, rightStickY);
                } else if (prefConfig.analogStickForScrolling == PreferenceConfiguration.AnalogStickForScrolling.LEFT) {
                    axisProcessor.sendEmulatedMouseMove(
                            rightStickX, rightStickY, mouseEmulationXDown, mouseEmulationPixelMultiplier);
                    axisProcessor.sendEmulatedMouseScroll(leftStickX, leftStickY);
                } else {
                    axisProcessor.sendEmulatedMouseMove(
                            leftStickX, leftStickY, mouseEmulationXDown, mouseEmulationPixelMultiplier);
                    axisProcessor.sendEmulatedMouseMove(
                            rightStickX, rightStickY, mouseEmulationXDown, mouseEmulationPixelMultiplier);
                }
                scheduleMouseMotion();
            }
        };

        GenericControllerContext(ControllerHandler owner) {
            this.owner = owner;
        }

        @Override
        public List<GameMenu.MenuOption> getGameMenuOptions() {
            List<GameMenu.MenuOption> options = new ArrayList<>();
            Activity activity = owner.activityContext;
            options.add(new GameMenu.MenuOption(
                    activity.getString(mouseEmulationActive
                            ? R.string.game_menu_toggle_mouse_off
                            : R.string.game_menu_toggle_mouse_on),
                    true, this::toggleMouseEmulation));
            return options;
        }

        public void toggleMouseEmulation() {
            cancelMouseMotion();
            mouseEmulationActive = !mouseEmulationActive;
            Toast.makeText(owner.activityContext,
                    "Mouse emulation is: " + (mouseEmulationActive ? "ON" : "OFF"),
                    Toast.LENGTH_SHORT).show();
            if (mouseEmulationActive) {
                if (owner.conn == null) owner.gamepads.remove((InputDeviceContext) this, false);
                scheduleMouseMotion();
            }
        }

        public void destroy() {
            mouseEmulationActive = false;
            cancelMouseMotion();
        }

        public void sendControllerArrival() {
        }
    }

    static class InputDeviceContext extends GenericControllerContext {
        public String name;
        public VibratorManager vibratorManager;
        public Vibrator vibrator;
        public boolean quadVibrators;
        public short lowFreqMotor, highFreqMotor;
        public short leftTriggerMotor, rightTriggerMotor;

        public SensorManager sensorManager;
        public volatile SensorEventListener gyroListener;
        public short gyroReportRateHz;
        public volatile SensorEventListener accelListener;
        public short accelReportRateHz;

        public InputDevice inputDevice;
        public boolean hasRgbLed;
        public LightsManager.LightsSession lightsSession;

        public int lastReportedBatteryStatus;
        public float lastReportedBatteryCapacity;

        public int leftStickXAxis = -1;
        public int leftStickYAxis = -1;
        public int rightStickXAxis = -1;
        public int rightStickYAxis = -1;

        public int leftTriggerAxis = -1;
        public int rightTriggerAxis = -1;
        public boolean triggersIdleNegative;
        public boolean leftTriggerAxisUsed, rightTriggerAxisUsed;

        public int hatXAxis = -1;
        public int hatYAxis = -1;
        public boolean hatXAxisUsed, hatYAxisUsed;

        InputDevice.MotionRange touchpadXRange;
        InputDevice.MotionRange touchpadYRange;
        InputDevice.MotionRange touchpadPressureRange;

        public boolean isNonStandardDualShock4;
        public boolean usesLinuxGamepadStandardFaceButtons;
        public boolean isNonStandardXboxBtController;
        public boolean isServal;
        public boolean backIsStart;
        public boolean modeIsSelect;
        public boolean searchIsMode;
        public boolean ignoreBack;
        public boolean hasJoystickAxes;
        public boolean pendingExit;
        public boolean isDualShockStandaloneTouchpad;

        public int emulatingButtonFlags = 0;
        public boolean hasSelect;
        public boolean hasMode;
        public boolean hasPaddles;
        public boolean hasShare;
        public boolean needsClickpadEmulation;

        public long lastLbUpTime = 0;
        public long lastRbUpTime = 0;
        public long startDownTime = 0;
        public long startUpTime = 0;
        public boolean backMenuPending = false;

        public final Runnable batteryStateUpdateRunnable = new Runnable() {
            @Override
            public void run() {
                owner.hapticsSensorsHelper.sendControllerBatteryPacket(InputDeviceContext.this);
                owner.backgroundThreadHandler.postDelayed(this, BATTERY_RECHECK_INTERVAL_MS);
            }
        };

        public final Runnable enableSensorRunnable = new Runnable() {
            @Override
            public void run() {
                if (accelReportRateHz != 0 && accelListener == null) {
                    owner.handleSetMotionEventState(
                            controllerNumber, MoonBridge.LI_MOTION_TYPE_ACCEL, accelReportRateHz);
                }
                if (gyroReportRateHz != 0 && gyroListener == null) {
                    owner.handleSetMotionEventState(
                            controllerNumber, MoonBridge.LI_MOTION_TYPE_GYRO, gyroReportRateHz);
                }
            }
        };

        InputDeviceContext(ControllerHandler owner) {
            super(owner);
        }

        @Override
        public void destroy() {
            super.destroy();
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && vibratorManager != null) {
                vibratorManager.cancel();
            } else if (vibrator != null) {
                vibrator.cancel();
            }
            Handler bg = owner.backgroundThreadHandler;
            bg.removeCallbacks(enableSensorRunnable);
            if (gyroListener != null && sensorManager != null) {
                sensorManager.unregisterListener(gyroListener);
            }
            if (accelListener != null && sensorManager != null) {
                sensorManager.unregisterListener(accelListener);
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && lightsSession != null) {
                lightsSession.close();
            }
            bg.removeCallbacks(batteryStateUpdateRunnable);
        }

        @Override
        public void sendControllerArrival() {
            byte type;
            switch (inputDevice.getVendorId()) {
                case 0x045e:
                    type = MoonBridge.LI_CTYPE_XBOX;
                    break;
                case 0x054c:
                    type = MoonBridge.LI_CTYPE_PS;
                    break;
                case 0x057e:
                    type = MoonBridge.LI_CTYPE_NINTENDO;
                    break;
                default:
                    type = MoonBridge.guessControllerType(
                            inputDevice.getVendorId(), inputDevice.getProductId());
                    break;
            }

            int supportedButtonFlags = 0;
            for (Map.Entry<Integer, Integer> entry : ANDROID_TO_LI_BUTTON_MAP.entrySet()) {
                if (inputDevice.hasKeys(entry.getKey())[0]) {
                    supportedButtonFlags |= entry.getValue();
                }
            }

            if (hasPaddles) {
                supportedButtonFlags |= ControllerPacket.PADDLE1_FLAG
                        | ControllerPacket.PADDLE2_FLAG
                        | ControllerPacket.PADDLE3_FLAG
                        | ControllerPacket.PADDLE4_FLAG;
            }
            if (hasShare) {
                supportedButtonFlags |= ControllerPacket.MISC_FLAG;
            }
            if (ControllerDeviceClassifier.getMotionRangeForJoystickAxis(inputDevice, MotionEvent.AXIS_HAT_X) != null) {
                supportedButtonFlags |= ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG;
            }
            if (ControllerDeviceClassifier.getMotionRangeForJoystickAxis(inputDevice, MotionEvent.AXIS_HAT_Y) != null) {
                supportedButtonFlags |= ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG;
            }

            short capabilities = 0;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                if (quadVibrators) {
                    capabilities |= MoonBridge.LI_CCAP_RUMBLE | MoonBridge.LI_CCAP_TRIGGER_RUMBLE;
                } else if (vibratorManager != null || vibrator != null) {
                    capabilities |= MoonBridge.LI_CCAP_RUMBLE;
                }
                if (external) {
                    capabilities |= MoonBridge.LI_CCAP_BATTERY_STATE;
                }
                if (hasRgbLed && (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
                        || type == MoonBridge.LI_CTYPE_PS)) {
                    capabilities |= MoonBridge.LI_CCAP_RGB_LED;
                }
            }

            if (leftTriggerAxis != -1 || rightTriggerAxis != -1) {
                capabilities |= MoonBridge.LI_CCAP_ANALOG_TRIGGERS;
            }
            if (sensorManager != null && sensorManager.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null) {
                capabilities |= MoonBridge.LI_CCAP_ACCEL;
            }
            if (sensorManager != null && sensorManager.getDefaultSensor(Sensor.TYPE_GYROSCOPE) != null) {
                capabilities |= MoonBridge.LI_CCAP_GYRO;
            }

            byte reportedType;
            if (type != MoonBridge.LI_CTYPE_PS && sensorManager != null) {
                Toast.makeText(owner.activityContext,
                        owner.activityContext.getResources().getText(R.string.toast_controller_type_changed),
                        Toast.LENGTH_LONG).show();
                reportedType = MoonBridge.LI_CTYPE_UNKNOWN;
                needsClickpadEmulation = true;
            } else {
                reportedType = type;
            }

            if (vibrator != null) {
                capabilities |= MoonBridge.LI_CCAP_RUMBLE;
            }
            SceManager sce = owner.sceManager;
            if (sce != null && sce.isRecognizedDevice(inputDevice)) {
                capabilities |= MoonBridge.LI_CCAP_RUMBLE | MoonBridge.LI_CCAP_BATTERY_STATE;
            }
            if ((inputDevice.getSources() & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD) {
                capabilities |= MoonBridge.LI_CCAP_TOUCHPAD;
                if (ControllerDeviceClassifier.hasButtonUnderTouchpad(inputDevice, type)) {
                    supportedButtonFlags |= ControllerPacket.TOUCHPAD_FLAG;
                }
            }

            owner.conn.sendControllerArrivalEvent(
                    (byte) controllerNumber, owner.getActiveControllerMask(),
                    reportedType, supportedButtonFlags, capabilities);

            if (owner.prefConfig.enableBatteryReport) {
                owner.backgroundThreadHandler.post(batteryStateUpdateRunnable);
            }
        }

        public void migrateContext(InputDeviceContext oldContext) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                this.lightsSession = oldContext.lightsSession;
                oldContext.lightsSession = null;
            }
            this.gyroReportRateHz = oldContext.gyroReportRateHz;
            this.accelReportRateHz = oldContext.accelReportRateHz;

            oldContext.destroy();

            this.assignedControllerNumber = oldContext.assignedControllerNumber;
            this.reservedControllerNumber = oldContext.reservedControllerNumber;
            this.controllerNumber = oldContext.controllerNumber;

            if (oldContext.sensorManager == owner.deviceSensorManager && (owner.conn != null
                    || (owner.prefConfig.gamepadMotionSensorsFallbackToDevice
                    && (sensorManager == null || owner.prefConfig.forceMotionSensorsFallbackToDevice)))) {
                this.sensorManager = owner.deviceSensorManager;
            }
            this.needsClickpadEmulation = oldContext.needsClickpadEmulation;

            if (owner.conn != null) {
                enableSensors();
                owner.backgroundThreadHandler.post(batteryStateUpdateRunnable);
            }
        }

        public void disableSensors() {
            owner.backgroundThreadHandler.removeCallbacks(enableSensorRunnable);
            NvConnection conn = owner.conn;
            if (gyroListener != null) {
                if (sensorManager != null) {
                    sensorManager.unregisterListener(gyroListener);
                }
                gyroListener = null;
                if (conn != null) conn.sendControllerMotionEvent(
                        (byte) controllerNumber, MoonBridge.LI_MOTION_TYPE_GYRO, 0.f, 0.f, 0.f);
            }
            if (accelListener != null) {
                if (sensorManager != null) {
                    sensorManager.unregisterListener(accelListener);
                }
                accelListener = null;
            }
        }

        public void enableSensors() {
            owner.backgroundThreadHandler.postDelayed(enableSensorRunnable, 1000);
        }
    }

    static class UsbDeviceContext extends InputDeviceContext {
        public AbstractController device;

        UsbDeviceContext(ControllerHandler owner) {
            super(owner);
        }

        @Override
        public void sendControllerArrival() {
            byte type = device.getType();
            short capabilities = device.getCapabilities();

            if (type != MoonBridge.LI_CTYPE_PS && type != MoonBridge.LI_CTYPE_NINTENDO && sensorManager != null) {
                if (sensorManager.getDefaultSensor(Sensor.TYPE_GYROSCOPE) != null) {
                    capabilities |= MoonBridge.LI_CCAP_GYRO;
                }
                if (sensorManager.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null) {
                    capabilities |= MoonBridge.LI_CCAP_ACCEL;
                }
                type = MoonBridge.LI_CTYPE_UNKNOWN;
            }

            if (type != MoonBridge.LI_CTYPE_PS
                    && (capabilities & (MoonBridge.LI_CCAP_GYRO | MoonBridge.LI_CCAP_ACCEL)) != 0) {
                owner.activityContext.runOnUiThread(() -> Toast.makeText(
                        owner.activityContext,
                        owner.activityContext.getResources().getText(R.string.toast_controller_type_changed),
                        Toast.LENGTH_LONG).show());
            }

            owner.conn.sendControllerArrivalEvent(
                    (byte) controllerNumber, owner.getActiveControllerMask(),
                    type, device.getSupportedButtonFlags(), capabilities);
        }
    }
}
