package com.limelight.binding.input;

import android.annotation.TargetApi;
import android.hardware.BatteryState;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.hardware.lights.Light;
import android.hardware.lights.LightState;
import android.hardware.lights.LightsRequest;
import android.media.AudioAttributes;
import android.os.Build;
import android.os.CombinedVibration;
import android.os.VibrationAttributes;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.util.SparseArray;
import android.view.InputDevice;
import android.view.Surface;

import com.limelight.binding.input.ControllerDeviceContext.InputDeviceContext;
import com.limelight.binding.input.ControllerDeviceContext.UsbDeviceContext;
import com.limelight.nvstream.jni.MoonBridge;

import org.cgutman.shieldcontrollerextensions.SceChargingState;
import org.cgutman.shieldcontrollerextensions.SceConnectionType;
import org.cgutman.shieldcontrollerextensions.SceManager;

/**
 * Rumble haptics, gyroscope/accelerometer motion reporting, RGB LED control,
 * and background battery-state telemetry helper for {@link ControllerHandler}.
 */
final class ControllerHapticsSensorsHelper {

    private final ControllerHandler h;

    ControllerHapticsSensorsHelper(ControllerHandler handler) {
        this.h = handler;
    }

    void configureVibratorsAndSensors(InputDeviceContext context, InputDevice dev) {
        if (h.prefConfig.enableDeviceRumble) {
            context.vibrator = h.deviceVibrator;
        } else {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                    && hasQuadAmplitudeControlledRumbleVibrators(dev.getVibratorManager())) {
                context.vibratorManager = dev.getVibratorManager();
                context.quadVibrators = true;
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                    && hasDualAmplitudeControlledRumbleVibrators(dev.getVibratorManager())) {
                context.vibratorManager = dev.getVibratorManager();
                context.quadVibrators = false;
            } else if (dev.getVibrator().hasVibrator()) {
                context.vibrator = dev.getVibrator();
            } else if (!context.external) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                        && h.deviceVibratorManager != null
                        && hasQuadAmplitudeControlledRumbleVibrators(h.deviceVibratorManager)) {
                    context.vibratorManager = h.deviceVibratorManager;
                    context.quadVibrators = true;
                } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                        && h.deviceVibratorManager != null
                        && hasDualAmplitudeControlledRumbleVibrators(h.deviceVibratorManager)) {
                    context.vibratorManager = h.deviceVibratorManager;
                    context.quadVibrators = false;
                } else if (h.deviceVibrator != null && h.deviceVibrator.hasVibrator()) {
                    context.vibrator = h.deviceVibrator;
                }
            }
        }

        if ((Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                || (Build.VERSION.SDK_INT == Build.VERSION_CODES.S
                && (context.vendorId == 0x054c || context.vendorId == 0x057e)))
                && h.prefConfig.gamepadMotionSensors) {
            if (dev.getSensorManager().getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null
                    || dev.getSensorManager().getDefaultSensor(Sensor.TYPE_GYROSCOPE) != null) {
                context.sensorManager = dev.getSensorManager();
            }
        }
    }

    @TargetApi(31)
    boolean hasDualAmplitudeControlledRumbleVibrators(VibratorManager vm) {
        if (vm == null) {
            return false;
        }
        int[] vibratorIds = vm.getVibratorIds();
        if (vibratorIds.length != 2) {
            return false;
        }
        for (int vid : vibratorIds) {
            if (!vm.getVibrator(vid).hasAmplitudeControl()) {
                return false;
            }
        }
        return true;
    }

    @TargetApi(31)
    boolean hasQuadAmplitudeControlledRumbleVibrators(VibratorManager vm) {
        if (vm == null) {
            return false;
        }
        int[] vibratorIds = vm.getVibratorIds();
        if (vibratorIds.length != 4) {
            return false;
        }
        for (int vid : vibratorIds) {
            if (!vm.getVibrator(vid).hasAmplitudeControl()) {
                return false;
            }
        }
        return true;
    }

    @TargetApi(31)
    private void rumbleMultiVibrators(VibratorManager vm, int[] vibratorAmplitudes) {
        boolean anyActive = false;
        for (int amp : vibratorAmplitudes) {
            if (amp != 0) {
                anyActive = true;
                break;
            }
        }
        if (!anyActive) {
            vm.cancel();
            return;
        }
        int[] vibratorIds = vm.getVibratorIds();
        CombinedVibration.ParallelCombination combo = CombinedVibration.startParallel();
        int count = Math.min(vibratorIds.length, vibratorAmplitudes.length);
        for (int i = 0; i < count; i++) {
            if (vibratorAmplitudes[i] != 0) {
                combo.addVibrator(vibratorIds[i], VibrationEffect.createOneShot(60000, vibratorAmplitudes[i]));
            }
        }
        VibrationAttributes.Builder attrs = new VibrationAttributes.Builder();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            attrs.setUsage(VibrationAttributes.USAGE_MEDIA);
        }
        vm.vibrate(combo.combine(), attrs.build());
    }

    @TargetApi(31)
    private void rumbleDualVibrators(VibratorManager vm, short lowFreqMotor, short highFreqMotor) {
        int hi = (highFreqMotor >> 8) & 0xFF;
        int lo = (lowFreqMotor >> 8) & 0xFF;
        rumbleMultiVibrators(vm, new int[]{hi, lo});
    }

    @TargetApi(31)
    private void rumbleQuadVibrators(
            VibratorManager vm,
            short lowFreqMotor,
            short highFreqMotor,
            short leftTrigger,
            short rightTrigger
    ) {
        int hi = (highFreqMotor >> 8) & 0xFF;
        int lo = (lowFreqMotor >> 8) & 0xFF;
        int lt = (leftTrigger >> 8) & 0xFF;
        int rt = (rightTrigger >> 8) & 0xFF;
        rumbleMultiVibrators(vm, new int[]{hi, lo, lt, rt});
    }

    @SuppressWarnings("deprecation")
    private void rumbleSingleVibrator(Vibrator vibrator, short lowFreqMotor, short highFreqMotor) {
        if (vibrator == null) {
            return;
        }
        int lowMSB = (lowFreqMotor >> 8) & 0xFF;
        int highMSB = (highFreqMotor >> 8) & 0xFF;
        int simulatedAmplitude = Math.min(255, (int) ((lowMSB * 0.80) + (highMSB * 0.33)));
        if (simulatedAmplitude == 0) {
            vibrator.cancel();
            return;
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && vibrator.hasAmplitudeControl()) {
            VibrationEffect effect = VibrationEffect.createOneShot(60000, simulatedAmplitude);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                VibrationAttributes attrs = new VibrationAttributes.Builder()
                        .setUsage(VibrationAttributes.USAGE_MEDIA)
                        .build();
                vibrator.vibrate(effect, attrs);
            } else {
                AudioAttributes audioAttributes = new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_GAME)
                        .build();
                vibrator.vibrate(effect, audioAttributes);
            }
            return;
        }

        long pwmPeriod = 20;
        long onTime = (long) ((simulatedAmplitude / 255.0) * pwmPeriod);
        long offTime = pwmPeriod - onTime;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            VibrationAttributes attrs = new VibrationAttributes.Builder()
                    .setUsage(VibrationAttributes.USAGE_MEDIA)
                    .build();
            vibrator.vibrate(VibrationEffect.createWaveform(new long[]{0, onTime, offTime}, 0), attrs);
        } else {
            AudioAttributes audioAttributes = new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_GAME)
                    .build();
            vibrator.vibrate(new long[]{0, onTime, offTime}, 0, audioAttributes);
        }
    }

    void handleRumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        if (h.isStopped()) {
            return;
        }
        boolean foundMatchingDevice = false;
        boolean vibrated = false;

        SparseArray<InputDeviceContext> inputDevices = h.inputDeviceContexts;
        for (int i = 0; i < inputDevices.size(); i++) {
            InputDeviceContext deviceContext = inputDevices.valueAt(i);
            if (deviceContext.controllerNumber == controllerNumber) {
                foundMatchingDevice = true;
                deviceContext.lowFreqMotor = lowFreqMotor;
                deviceContext.highFreqMotor = highFreqMotor;

                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && deviceContext.vibratorManager != null) {
                    vibrated = true;
                    if (deviceContext.quadVibrators) {
                        rumbleQuadVibrators(deviceContext.vibratorManager,
                                deviceContext.lowFreqMotor, deviceContext.highFreqMotor,
                                deviceContext.leftTriggerMotor, deviceContext.rightTriggerMotor);
                    } else {
                        rumbleDualVibrators(deviceContext.vibratorManager,
                                deviceContext.lowFreqMotor, deviceContext.highFreqMotor);
                    }
                } else if (h.sceManager != null
                        && h.sceManager.rumble(deviceContext.inputDevice, deviceContext.lowFreqMotor, deviceContext.highFreqMotor)) {
                    vibrated = true;
                } else if (deviceContext.vibrator != null) {
                    vibrated = true;
                    rumbleSingleVibrator(deviceContext.vibrator, deviceContext.lowFreqMotor, deviceContext.highFreqMotor);
                }
            }
        }

        SparseArray<UsbDeviceContext> usbDevices = h.usbDeviceContexts;
        for (int i = 0; i < usbDevices.size(); i++) {
            UsbDeviceContext deviceContext = usbDevices.valueAt(i);
            if (deviceContext.controllerNumber == controllerNumber) {
                foundMatchingDevice = true;
                vibrated = true;
                deviceContext.device.rumble(lowFreqMotor, highFreqMotor);
            }
        }

        if (controllerNumber == 0) {
            if (!foundMatchingDevice && h.prefConfig.onscreenController
                    && !h.prefConfig.onlyL3R3 && h.prefConfig.vibrateOsc) {
                rumbleSingleVibrator(h.deviceVibrator, lowFreqMotor, highFreqMotor);
            } else if (foundMatchingDevice && !vibrated && h.prefConfig.vibrateFallbackToDevice) {
                short lowAdjusted = (short) Math.min(
                        (((lowFreqMotor & 0xffff) * h.prefConfig.vibrateFallbackToDeviceStrength) / 100),
                        Short.MAX_VALUE * 2);
                short highAdjusted = (short) Math.min(
                        (((highFreqMotor & 0xffff) * h.prefConfig.vibrateFallbackToDeviceStrength) / 100),
                        Short.MAX_VALUE * 2);
                rumbleSingleVibrator(h.deviceVibrator, lowAdjusted, highAdjusted);
            }
        }
    }

    void handleRumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        if (h.isStopped()) {
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            for (int i = 0; i < h.inputDeviceContexts.size(); i++) {
                InputDeviceContext ctx = h.inputDeviceContexts.valueAt(i);
                if (ctx.controllerNumber == controllerNumber) {
                    ctx.leftTriggerMotor = leftTrigger;
                    ctx.rightTriggerMotor = rightTrigger;
                    if (ctx.quadVibrators) {
                        rumbleQuadVibrators(ctx.vibratorManager,
                                ctx.lowFreqMotor, ctx.highFreqMotor,
                                ctx.leftTriggerMotor, ctx.rightTriggerMotor);
                    }
                }
            }
        }
        for (int i = 0; i < h.usbDeviceContexts.size(); i++) {
            UsbDeviceContext ctx = h.usbDeviceContexts.valueAt(i);
            if (ctx.controllerNumber == controllerNumber) {
                ctx.device.rumbleTriggers(leftTrigger, rightTrigger);
            }
        }
    }

    @SuppressWarnings("deprecation")
    private SensorEventListener createSensorListener(
            final short controllerNumber,
            final byte motionType,
            final boolean needsDeviceOrientationCorrection
    ) {
        return new SensorEventListener() {
            private final float[] lastValues = new float[3];

            @Override
            public void onSensorChanged(SensorEvent sensorEvent) {
                if (sensorEvent.values[0] == lastValues[0]
                        && sensorEvent.values[1] == lastValues[1]
                        && sensorEvent.values[2] == lastValues[2]) {
                    return;
                }
                lastValues[0] = sensorEvent.values[0];
                lastValues[1] = sensorEvent.values[1];
                lastValues[2] = sensorEvent.values[2];

                int x = 0, y = 1, z = 2;
                int xFactor = 1, yFactor = 1, zFactor = 1;

                if (needsDeviceOrientationCorrection) {
                    int deviceRotation = h.activityContext.getWindowManager().getDefaultDisplay().getRotation();
                    switch (deviceRotation) {
                        case Surface.ROTATION_0:
                        case Surface.ROTATION_180:
                            x = 0;
                            y = 2;
                            z = 1;
                            break;
                        case Surface.ROTATION_90:
                        case Surface.ROTATION_270:
                            x = 1;
                            y = 2;
                            z = 0;
                            break;
                        default:
                            break;
                    }
                    switch (deviceRotation) {
                        case Surface.ROTATION_0:
                            zFactor = -1;
                            break;
                        case Surface.ROTATION_90:
                            xFactor = -1;
                            zFactor = -1;
                            break;
                        case Surface.ROTATION_180:
                            xFactor = -1;
                            break;
                        default:
                            break;
                    }
                }

                float scale = (motionType == MoonBridge.LI_MOTION_TYPE_GYRO) ? 57.2957795f : 1.0f;
                h.conn.sendControllerMotionEvent(
                        (byte) controllerNumber,
                        motionType,
                        sensorEvent.values[x] * xFactor * scale,
                        sensorEvent.values[y] * yFactor * scale,
                        sensorEvent.values[z] * zFactor * scale);
            }

            @Override
            public void onAccuracyChanged(Sensor sensor, int accuracy) {
            }
        };
    }

    void handleSetMotionEventState(short controllerNumber, byte motionType, short reportRateHz) {
        if (h.isStopped()) {
            return;
        }
        reportRateHz = (short) Math.min(200, reportRateHz);

        int inputCount = h.inputDeviceContexts.size();
        int totalCount = inputCount + h.usbDeviceContexts.size();
        for (int i = 0; i < totalCount; i++) {
            InputDeviceContext ctx = (i < inputCount)
                    ? h.inputDeviceContexts.valueAt(i)
                    : h.usbDeviceContexts.valueAt(i - inputCount);
            if (ctx.controllerNumber != controllerNumber) {
                continue;
            }
            if (motionType == MoonBridge.LI_MOTION_TYPE_ACCEL) {
                ctx.accelReportRateHz = reportRateHz;
            } else if (motionType == MoonBridge.LI_MOTION_TYPE_GYRO) {
                ctx.gyroReportRateHz = reportRateHz;
            }

            h.backgroundThreadHandler.removeCallbacks(ctx.enableSensorRunnable);
            SensorManager sm = ctx.sensorManager;
            if (sm == null) {
                continue;
            }
            if (motionType == MoonBridge.LI_MOTION_TYPE_ACCEL) {
                if (ctx.accelListener != null) {
                    sm.unregisterListener(ctx.accelListener);
                    ctx.accelListener = null;
                }
                Sensor accel = sm.getDefaultSensor(Sensor.TYPE_ACCELEROMETER);
                if (reportRateHz != 0 && accel != null) {
                    ctx.accelListener = createSensorListener(controllerNumber, motionType, sm == h.deviceSensorManager);
                    sm.registerListener(ctx.accelListener, accel, 1000000 / reportRateHz);
                }
            } else if (motionType == MoonBridge.LI_MOTION_TYPE_GYRO) {
                if (ctx.gyroListener != null) {
                    sm.unregisterListener(ctx.gyroListener);
                    ctx.gyroListener = null;
                }
                Sensor gyro = sm.getDefaultSensor(Sensor.TYPE_GYROSCOPE);
                if (reportRateHz != 0 && gyro != null) {
                    ctx.gyroListener = createSensorListener(controllerNumber, motionType, sm == h.deviceSensorManager);
                    sm.registerListener(ctx.gyroListener, gyro, 1000000 / reportRateHz);
                }
            }
            break;
        }
    }

    void handleSetControllerLED(short controllerNumber, byte r, byte g, byte b) {
        if (h.isStopped() || Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            return;
        }
        for (int i = 0; i < h.inputDeviceContexts.size(); i++) {
            InputDeviceContext ctx = h.inputDeviceContexts.valueAt(i);
            if (ctx.controllerNumber == controllerNumber && ctx.hasRgbLed) {
                if (ctx.lightsSession == null) {
                    ctx.lightsSession = ctx.inputDevice.getLightsManager().openSession();
                }
                int argbValue = 0xFF000000 | ((r << 16) & 0xFF0000) | ((g << 8) & 0xFF00) | (b & 0xFF);
                LightState lightState = new LightState.Builder().setColor(argbValue).build();
                LightsRequest.Builder builder = new LightsRequest.Builder();
                for (Light light : ctx.inputDevice.getLightsManager().getLights()) {
                    if (light.hasRgbControl()) {
                        builder.addLight(light, lightState);
                    }
                }
                ctx.lightsSession.requestLights(builder.build());
            }
        }
    }

    private static boolean areBatteryCapacitiesEqual(float first, float second) {
        if (!Float.isNaN(first) && !Float.isNaN(second)) {
            return first == second;
        }
        return Float.isNaN(first) == Float.isNaN(second);
    }

    void sendControllerBatteryPacket(InputDeviceContext context) {
        int currentBatteryStatus = BatteryState.STATUS_FULL;
        float currentBatteryCapacity = 0f;
        boolean batteryPresent = false;

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && context.inputDevice != null) {
            BatteryState batteryState = context.inputDevice.getBatteryState();
            batteryPresent = batteryState.isPresent();
            if (batteryPresent) {
                currentBatteryStatus = batteryState.getStatus();
                currentBatteryCapacity = batteryState.getCapacity();
            }
        }

        SceManager sceManager = h.sceManager;
        if (!batteryPresent) {
            if (sceManager != null && sceManager.isRecognizedDevice(context.inputDevice)) {
                int batteryPercentage = sceManager.getBatteryPercentage(context.inputDevice);
                currentBatteryCapacity = batteryPercentage < 0 ? Float.NaN : (batteryPercentage / 100.f);

                SceConnectionType connectionType = sceManager.getConnectionType(context.inputDevice);
                SceChargingState chargingState = sceManager.getChargingState(context.inputDevice);
                if (connectionType == SceConnectionType.WIRED || connectionType == SceConnectionType.BOTH) {
                    if (batteryPercentage == 100) {
                        currentBatteryStatus = BatteryState.STATUS_FULL;
                    } else if (chargingState == SceChargingState.NOT_CHARGING) {
                        currentBatteryStatus = BatteryState.STATUS_NOT_CHARGING;
                    } else {
                        currentBatteryStatus = BatteryState.STATUS_CHARGING;
                    }
                } else if (connectionType == SceConnectionType.WIRELESS) {
                    currentBatteryStatus = (chargingState == SceChargingState.CHARGING)
                            ? BatteryState.STATUS_CHARGING : BatteryState.STATUS_DISCHARGING;
                } else if (batteryPercentage == 100) {
                    currentBatteryStatus = BatteryState.STATUS_FULL;
                } else if (chargingState == SceChargingState.NOT_CHARGING) {
                    currentBatteryStatus = BatteryState.STATUS_DISCHARGING;
                } else if (chargingState == SceChargingState.CHARGING) {
                    currentBatteryStatus = BatteryState.STATUS_CHARGING;
                } else {
                    currentBatteryStatus = BatteryState.STATUS_UNKNOWN;
                }
            } else {
                return;
            }
        }

        if (currentBatteryStatus != context.lastReportedBatteryStatus
                || !areBatteryCapacitiesEqual(currentBatteryCapacity, context.lastReportedBatteryCapacity)) {
            byte state;
            switch (currentBatteryStatus) {
                case BatteryState.STATUS_UNKNOWN:
                    state = MoonBridge.LI_BATTERY_STATE_UNKNOWN;
                    break;
                case BatteryState.STATUS_CHARGING:
                    state = MoonBridge.LI_BATTERY_STATE_CHARGING;
                    break;
                case BatteryState.STATUS_DISCHARGING:
                    state = MoonBridge.LI_BATTERY_STATE_DISCHARGING;
                    break;
                case BatteryState.STATUS_NOT_CHARGING:
                    state = MoonBridge.LI_BATTERY_STATE_NOT_CHARGING;
                    break;
                case BatteryState.STATUS_FULL:
                    state = MoonBridge.LI_BATTERY_STATE_FULL;
                    break;
                default:
                    return;
            }
            byte percentage = Float.isNaN(currentBatteryCapacity)
                    ? MoonBridge.LI_BATTERY_PERCENTAGE_UNKNOWN
                    : (byte) (currentBatteryCapacity * 100);
            h.conn.sendControllerBatteryEvent((byte) context.controllerNumber, state, percentage);
            context.lastReportedBatteryStatus = currentBatteryStatus;
            context.lastReportedBatteryCapacity = currentBatteryCapacity;
        }
    }
}
