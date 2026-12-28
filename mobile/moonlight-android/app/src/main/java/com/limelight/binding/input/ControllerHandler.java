package com.limelight.binding.input;

import android.app.Activity;
import android.content.Context;
import android.hardware.SensorManager;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.util.SparseArray;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.LimeLog;
import com.limelight.binding.input.ControllerDeviceContext.GenericControllerContext;
import com.limelight.binding.input.ControllerDeviceContext.InputDeviceContext;
import com.limelight.binding.input.ControllerDeviceContext.UsbDeviceContext;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.driver.UsbDriverListener;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.GameGestures;
import com.limelight.utils.VibratorCompat;

import org.cgutman.shieldcontrollerextensions.SceManager;

public class ControllerHandler implements InputManager.InputDeviceListener, UsbDriverListener {

    private static final short MAX_GAMEPADS = 16;

    final SparseArray<InputDeviceContext> inputDeviceContexts = new SparseArray<>();
    final SparseArray<UsbDeviceContext> usbDeviceContexts = new SparseArray<>();

    final NvConnection conn;
    final Activity activityContext;
    final double stickDeadzone;
    private final InputDeviceContext defaultContext;
    final GameGestures gestures;
    private final InputManager inputManager;
    final Vibrator deviceVibrator;
    final VibratorManager deviceVibratorManager;
    final SensorManager deviceSensorManager;
    final SceManager sceManager;
    final Handler mainThreadHandler;
    private final HandlerThread backgroundHandlerThread;
    final Handler backgroundThreadHandler;
    final PreferenceConfiguration prefConfig;

    final ControllerHapticsSensorsHelper hapticsSensorsHelper;
    final ControllerAxisTouchpadProcessor axisProcessor;
    final VspGamepads gamepads;

    private boolean hasGameController;
    private boolean stopped = false;
    private short currentControllers;
    private short initialControllers;

    public ControllerHandler(
            Activity activityContext,
            NvConnection conn,
            GameGestures gestures,
            PreferenceConfiguration prefConfig
    ) {
        this.activityContext = activityContext;
        this.conn = conn;
        this.gestures = gestures;
        this.prefConfig = prefConfig;
        this.deviceVibrator = VibratorCompat.systemVibrator(activityContext);
        this.deviceSensorManager = (SensorManager) activityContext.getSystemService(Context.SENSOR_SERVICE);
        this.inputManager = (InputManager) activityContext.getSystemService(Context.INPUT_SERVICE);
        this.mainThreadHandler = new Handler(Looper.getMainLooper());

        this.backgroundHandlerThread = new HandlerThread("ControllerHandler");
        this.backgroundHandlerThread.start();
        this.backgroundThreadHandler = new Handler(backgroundHandlerThread.getLooper());

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            this.deviceVibratorManager =
                    (VibratorManager) activityContext.getSystemService(Context.VIBRATOR_MANAGER_SERVICE);
        } else {
            this.deviceVibratorManager = null;
        }

        this.sceManager = new SceManager(activityContext);
        this.sceManager.start();

        this.hapticsSensorsHelper = new ControllerHapticsSensorsHelper(this);
        this.gamepads = new VspGamepads(this);
        this.axisProcessor = new ControllerAxisTouchpadProcessor(this);
        this.defaultContext = new InputDeviceContext(this);

        for (int id : InputDevice.getDeviceIds()) {
            InputDevice dev = InputDevice.getDevice(id);
            if (dev != null
                    && ControllerDeviceClassifier.isGameControllerDevice(dev)
                    && ControllerDeviceClassifier.hasJoystickAxes(dev)) {
                hasGameController = true;
            }
        }

        this.stickDeadzone = (double) prefConfig.deadzonePercentage / 100.0;

        defaultContext.leftStickXAxis = MotionEvent.AXIS_X;
        defaultContext.leftStickYAxis = MotionEvent.AXIS_Y;
        defaultContext.leftStickDeadzoneRadius = (float) stickDeadzone;
        defaultContext.rightStickXAxis = MotionEvent.AXIS_Z;
        defaultContext.rightStickYAxis = MotionEvent.AXIS_RZ;
        defaultContext.rightStickDeadzoneRadius = (float) stickDeadzone;
        defaultContext.leftTriggerAxis = MotionEvent.AXIS_BRAKE;
        defaultContext.rightTriggerAxis = MotionEvent.AXIS_GAS;
        defaultContext.hatXAxis = MotionEvent.AXIS_HAT_X;
        defaultContext.hatYAxis = MotionEvent.AXIS_HAT_Y;
        defaultContext.controllerNumber = (short) 0;
        defaultContext.assignedControllerNumber = true;
        defaultContext.external = false;
        defaultContext.ignoreBack = true;

        initialControllers = getAttachedControllerMask(activityContext);
        if (inputManager != null) {
            inputManager.registerInputDeviceListener(this, null);
        }
    }

    void markHasGameController() {
        this.hasGameController = true;
    }

    boolean isStopped() {
        return stopped;
    }

    public boolean hasController() {
        return hasGameController;
    }

    public static boolean isGameControllerDevice(InputDevice device) {
        return ControllerDeviceClassifier.isGameControllerDevice(device);
    }

    public static boolean shouldHandleKeyEventAsController(KeyEvent event) {
        return ControllerDeviceClassifier.shouldHandleKeyEventAsController(event);
    }

    public static short getAttachedControllerMask(Context context) {
        return ControllerDeviceClassifier.getAttachedControllerMask(context);
    }

    @Override
    public void onInputDeviceAdded(int deviceId) {
    }

    @Override
    public void onInputDeviceRemoved(int deviceId) {
        InputDeviceContext context = inputDeviceContexts.get(deviceId);
        if (context != null) {
            LimeLog.info("Removed controller: " + context.name + " (" + deviceId + ")");
            releaseControllerNumber(context);
            context.destroy();
            inputDeviceContexts.remove(deviceId);
        }
    }

    @Override
    public void onInputDeviceChanged(int deviceId) {
        InputDevice device = InputDevice.getDevice(deviceId);
        if (device == null) {
            return;
        }
        InputDeviceContext existingContext = inputDeviceContexts.get(deviceId);
        if (existingContext == null) {
            return;
        }
        LimeLog.info("Device changed: " + existingContext.name + " (" + deviceId + ")");
        InputDeviceContext newContext = ControllerDeviceClassifier.createInputDeviceContext(this, device);
        if (conn == null) gamepads.remove(existingContext, false);
        newContext.migrateContext(existingContext);
        inputDeviceContexts.put(deviceId, newContext);
        if (conn == null && newContext.assignedControllerNumber) gamepads.restore(newContext);
    }

    public void stop() {
        if (stopped) {
            return;
        }
        onGamepadFocus(false);
        stopped = true;
        if (inputManager != null) {
            inputManager.unregisterInputDeviceListener(this);
        }
        for (int i = 0; i < inputDeviceContexts.size(); i++) {
            inputDeviceContexts.valueAt(i).destroy();
        }
        for (int i = 0; i < usbDeviceContexts.size(); i++) {
            usbDeviceContexts.valueAt(i).destroy();
        }
        if (deviceVibrator != null) {
            deviceVibrator.cancel();
        }
    }

    private boolean clearContextStateOnly(GenericControllerContext ctx) {
        if (ctx == null) {
            return false;
        }
        boolean hasNonZeroState = ctx.inputMap != 0
                || ctx.leftTrigger != 0 || ctx.rightTrigger != 0
                || ctx.leftStickX != 0 || ctx.leftStickY != 0
                || ctx.rightStickX != 0 || ctx.rightStickY != 0;
        ctx.inputMap = 0;
        ctx.leftTrigger = 0;
        ctx.rightTrigger = 0;
        ctx.leftStickX = 0;
        ctx.leftStickY = 0;
        ctx.rightStickX = 0;
        ctx.rightStickY = 0;
        if (ctx instanceof InputDeviceContext) {
            InputDeviceContext idc = (InputDeviceContext) ctx;
            idc.emulatingButtonFlags = 0;
            idc.backMenuPending = false;
            idc.pendingExit = false;
        }
        return hasNonZeroState && ctx.assignedControllerNumber;
    }

    public void neutralizeActiveControllers() {
        if (stopped) {
            return;
        }
        GenericControllerContext[] dirtyReps = new GenericControllerContext[MAX_GAMEPADS];
        if (clearContextStateOnly(defaultContext)) {
            int slot = defaultContext.controllerNumber;
            if (slot >= 0 && slot < dirtyReps.length) {
                dirtyReps[slot] = defaultContext;
            }
        }
        for (int i = 0; i < inputDeviceContexts.size(); i++) {
            GenericControllerContext ctx = inputDeviceContexts.valueAt(i);
            if (clearContextStateOnly(ctx)) {
                int slot = ctx.controllerNumber;
                if (slot >= 0 && slot < dirtyReps.length && dirtyReps[slot] == null) {
                    dirtyReps[slot] = ctx;
                }
            }
        }
        for (int i = 0; i < usbDeviceContexts.size(); i++) {
            GenericControllerContext ctx = usbDeviceContexts.valueAt(i);
            if (clearContextStateOnly(ctx)) {
                int slot = ctx.controllerNumber;
                if (slot >= 0 && slot < dirtyReps.length && dirtyReps[slot] == null) {
                    dirtyReps[slot] = ctx;
                }
            }
        }
        for (GenericControllerContext rep : dirtyReps) {
            if (rep != null && !stopped) {
                sendControllerInputPacket(rep);
            }
        }
    }

    public GameInputDevice getPrimaryInputDevice() {
        for (int i = 0; i < inputDeviceContexts.size(); i++) {
            GenericControllerContext ctx = inputDeviceContexts.valueAt(i);
            if (ctx != null && !ctx.getGameMenuOptions().isEmpty()) {
                return ctx;
            }
        }
        for (int i = 0; i < usbDeviceContexts.size(); i++) {
            GenericControllerContext ctx = usbDeviceContexts.valueAt(i);
            if (ctx != null && !ctx.getGameMenuOptions().isEmpty()) {
                return ctx;
            }
        }
        return null;
    }

    public void destroy() {
        if (!stopped) {
            stop();
        }
        sceManager.stop();
        backgroundHandlerThread.quitSafely();
    }

    public void attachGamepads(com.limelight.vibe.VibeSessionCoordinator session) {
        if (conn == null) gamepads.attach(session);
    }

    public void onGamepadFocus(boolean focused) {
        if (conn != null || stopped) return;
        if (!focused) {
            for (int i = 0; i < inputDeviceContexts.size(); i++) inputDeviceContexts.valueAt(i).cancelMouseMotion();
            for (int i = 0; i < usbDeviceContexts.size(); i++) usbDeviceContexts.valueAt(i).cancelMouseMotion();
        }
        gamepads.focus(focused);
    }

    public void disableSensors() {
        if (conn == null) {
            onGamepadFocus(false);
            return;
        }
        for (int i = 0; i < inputDeviceContexts.size(); i++) {
            inputDeviceContexts.valueAt(i).disableSensors();
        }
    }

    public void enableSensors() {
        if (stopped) {
            return;
        }
        if (conn == null) {
            gamepads.focus(activityContext.hasWindowFocus());
            return;
        }
        for (int i = 0; i < inputDeviceContexts.size(); i++) {
            inputDeviceContexts.valueAt(i).enableSensors();
        }
    }

    private synchronized void releaseControllerNumber(GenericControllerContext context) {
        if (context.reservedControllerNumber) {
            LimeLog.info("Controller number " + context.controllerNumber + " is now available");
            currentControllers &= (short) ~(1 << context.controllerNumber);
        }
        if (context.assignedControllerNumber && conn == null) {
            gamepads.remove((InputDeviceContext) context, true);
        } else if (context.assignedControllerNumber) {
            conn.sendControllerInput(context.controllerNumber, getActiveControllerMask(),
                    (short) 0, (byte) 0, (byte) 0, (short) 0, (short) 0, (short) 0, (short) 0);
        }
    }

    private synchronized short reserveNextAvailableControllerSlot() {
        for (short i = 0; i < MAX_GAMEPADS; i++) {
            if ((currentControllers & (1 << i)) == 0) {
                currentControllers |= (short) (1 << i);
                initialControllers &= (short) ~(1 << i);
                return i;
            }
        }
        return -1;
    }

    private void assignControllerNumberIfNeeded(GenericControllerContext context) {
        if (context.assignedControllerNumber) {
            return;
        }
        if (context instanceof InputDeviceContext) {
            InputDeviceContext devContext = (InputDeviceContext) context;
            if (context instanceof UsbDeviceContext) {
                if (prefConfig.multiController) {
                    short slot = reserveNextAvailableControllerSlot();
                    if (slot >= 0) {
                        context.controllerNumber = slot;
                        context.reservedControllerNumber = true;
                    } else return;
                } else {
                    context.controllerNumber = 0;
                }
            } else {
                if (!devContext.external) {
                    context.controllerNumber = 0;
                } else if (prefConfig.multiController && devContext.hasJoystickAxes) {
                    short slot = reserveNextAvailableControllerSlot();
                    if (slot >= 0) {
                        context.controllerNumber = slot;
                        context.reservedControllerNumber = true;
                    } else return;
                } else if (!devContext.hasJoystickAxes) {
                    context.controllerNumber = 0;
                    InputDevice associatedDevice = InputDevice.getDevice(devContext.id + 1);
                    if (!ControllerDeviceClassifier.isAssociatedJoystick(devContext.inputDevice, associatedDevice)) {
                        associatedDevice = InputDevice.getDevice(devContext.id - 1);
                        if (!ControllerDeviceClassifier.isAssociatedJoystick(devContext.inputDevice, associatedDevice)) {
                            associatedDevice = null;
                        }
                    }
                    if (associatedDevice != null) {
                        InputDeviceContext associatedCtx = inputDeviceContexts.get(associatedDevice.getId());
                        if (associatedCtx == null) {
                            associatedCtx = ControllerDeviceClassifier.createInputDeviceContext(this, associatedDevice);
                            inputDeviceContexts.put(associatedDevice.getId(), associatedCtx);
                        }
                        if (!associatedCtx.assignedControllerNumber) {
                            assignControllerNumberIfNeeded(associatedCtx);
                            if (!associatedCtx.assignedControllerNumber) return;
                        }
                        context.controllerNumber = associatedCtx.controllerNumber;
                    }
                } else {
                    context.controllerNumber = 0;
                }
            }

            if (prefConfig.gamepadMotionSensorsFallbackToDevice
                    && context.controllerNumber == 0
                    && (prefConfig.forceMotionSensorsFallbackToDevice || (devContext.sensorManager == null
                    && (conn != null || !gamepads.hasUsbMotion(devContext))))) {
                devContext.sensorManager = deviceSensorManager;
            }
        }

        context.assignedControllerNumber = true;
        if (conn != null) context.sendControllerArrival();
    }

    private UsbDeviceContext createUsbDeviceContextForDevice(AbstractController device) {
        UsbDeviceContext context = new UsbDeviceContext(this);
        context.id = device.getControllerId();
        context.device = device;
        context.external = true;
        context.vendorId = device.getVendorId();
        context.productId = device.getProductId();
        context.leftStickDeadzoneRadius = (float) stickDeadzone;
        context.rightStickDeadzoneRadius = (float) stickDeadzone;
        context.triggerDeadzone = 0.13f;
        return context;
    }

    private InputDeviceContext getContextForEvent(InputEvent event) {
        if (stopped) {
            return null;
        } else if (event.getDeviceId() == 0) {
            return defaultContext;
        } else if (event.getDevice() == null) {
            return null;
        }
        if (Build.VERSION.SDK_INT == Build.VERSION_CODES.R && event.getDeviceId() == -1) {
            return defaultContext;
        }
        InputDeviceContext context = inputDeviceContexts.get(event.getDeviceId());
        if (context != null) {
            return context;
        }
        context = ControllerDeviceClassifier.createInputDeviceContext(this, event.getDevice());
        inputDeviceContexts.put(event.getDeviceId(), context);
        return context;
    }

    private static byte maxByMagnitude(byte a, byte b) {
        return Math.abs(a) > Math.abs(b) ? a : b;
    }

    private static short maxByMagnitude(short a, short b) {
        return Math.abs(a) > Math.abs(b) ? a : b;
    }

    short getActiveControllerMask() {
        if (prefConfig.multiController) {
            return (short) (currentControllers | initialControllers | (prefConfig.onscreenController ? 1 : 0));
        }
        return 1;
    }

    void sendControllerInputPacket(GenericControllerContext originalContext) {
        assignControllerNumberIfNeeded(originalContext);
        if (!originalContext.assignedControllerNumber) return;

        short controllerNumber = originalContext.controllerNumber;
        int inputMap = 0;
        byte leftTrigger = 0;
        byte rightTrigger = 0;
        short leftStickX = 0;
        short leftStickY = 0;
        short rightStickX = 0;
        short rightStickY = 0;

        for (int i = 0; i < inputDeviceContexts.size(); i++) {
            GenericControllerContext ctx = inputDeviceContexts.valueAt(i);
            if (ctx.assignedControllerNumber
                    && ctx.controllerNumber == controllerNumber
                    && ctx.mouseEmulationActive == originalContext.mouseEmulationActive) {
                inputMap |= ctx.inputMap;
                leftTrigger |= maxByMagnitude(leftTrigger, ctx.leftTrigger);
                rightTrigger |= maxByMagnitude(rightTrigger, ctx.rightTrigger);
                leftStickX |= maxByMagnitude(leftStickX, ctx.leftStickX);
                leftStickY |= maxByMagnitude(leftStickY, ctx.leftStickY);
                rightStickX |= maxByMagnitude(rightStickX, ctx.rightStickX);
                rightStickY |= maxByMagnitude(rightStickY, ctx.rightStickY);
            }
        }
        for (int i = 0; i < usbDeviceContexts.size(); i++) {
            GenericControllerContext ctx = usbDeviceContexts.valueAt(i);
            if (ctx.assignedControllerNumber
                    && ctx.controllerNumber == controllerNumber
                    && ctx.mouseEmulationActive == originalContext.mouseEmulationActive) {
                inputMap |= ctx.inputMap;
                leftTrigger |= maxByMagnitude(leftTrigger, ctx.leftTrigger);
                rightTrigger |= maxByMagnitude(rightTrigger, ctx.rightTrigger);
                leftStickX |= maxByMagnitude(leftStickX, ctx.leftStickX);
                leftStickY |= maxByMagnitude(leftStickY, ctx.leftStickY);
                rightStickX |= maxByMagnitude(rightStickX, ctx.rightStickX);
                rightStickY |= maxByMagnitude(rightStickY, ctx.rightStickY);
            }
        }
        if (defaultContext.controllerNumber == controllerNumber) {
            inputMap |= defaultContext.inputMap;
            leftTrigger |= maxByMagnitude(leftTrigger, defaultContext.leftTrigger);
            rightTrigger |= maxByMagnitude(rightTrigger, defaultContext.rightTrigger);
            leftStickX |= maxByMagnitude(leftStickX, defaultContext.leftStickX);
            leftStickY |= maxByMagnitude(leftStickY, defaultContext.leftStickY);
            rightStickX |= maxByMagnitude(rightStickX, defaultContext.rightStickX);
            rightStickY |= maxByMagnitude(rightStickY, defaultContext.rightStickY);
        }

        if (originalContext.mouseEmulationActive) {
            dispatchEmulatedMouseButtons(originalContext, controllerNumber, inputMap);
        } else if (conn == null) {
            gamepads.send((InputDeviceContext) originalContext, inputMap, leftTrigger & 255, rightTrigger & 255,
                    leftStickX, leftStickY, rightStickX, rightStickY);
        } else {
            conn.sendControllerInput(
                    controllerNumber, getActiveControllerMask(), inputMap,
                    leftTrigger, rightTrigger, leftStickX, leftStickY, rightStickX, rightStickY);
        }
    }

    private void dispatchEmulatedMouseButtons(
            GenericControllerContext originalContext,
            short controllerNumber,
            int inputMap
    ) {
        int changedMask = inputMap ^ originalContext.mouseEmulationLastInputMap;
        boolean aDown = (inputMap & ControllerPacket.A_FLAG) != 0;
        boolean bDown = (inputMap & ControllerPacket.B_FLAG) != 0;
        boolean xDown = (inputMap & ControllerPacket.X_FLAG) != 0;
        boolean yDown = (inputMap & ControllerPacket.Y_FLAG) != 0;
        originalContext.mouseEmulationLastInputMap = inputMap;

        if ((changedMask & ControllerPacket.X_FLAG) != 0) {
            originalContext.mouseEmulationXDown = xDown;
        }
        if ((changedMask & ControllerPacket.Y_FLAG) != 0 && yDown) {
            originalContext.mouseEmulationPixelMultiplier *= 2;
            if (originalContext.mouseEmulationPixelMultiplier > 255) {
                originalContext.mouseEmulationPixelMultiplier = 1;
            }
        }
        if (conn == null) {
            gamepads.mouseButtons(changedMask, inputMap);
            originalContext.scheduleMouseMotion();
            return;
        }
        if ((changedMask & ControllerPacket.A_FLAG) != 0) {
            if (aDown) conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_LEFT);
            else conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_LEFT);
        }
        if ((changedMask & ControllerPacket.B_FLAG) != 0) {
            if (bDown) conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_RIGHT);
            else conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_RIGHT);
        }
        if ((changedMask & ControllerPacket.UP_FLAG) != 0 && (inputMap & ControllerPacket.UP_FLAG) != 0) {
            conn.sendMouseScroll((byte) 1);
        }
        if ((changedMask & ControllerPacket.DOWN_FLAG) != 0 && (inputMap & ControllerPacket.DOWN_FLAG) != 0) {
            conn.sendMouseScroll((byte) -1);
        }
        if ((changedMask & ControllerPacket.RIGHT_FLAG) != 0 && (inputMap & ControllerPacket.RIGHT_FLAG) != 0) {
            conn.sendMouseHScroll((byte) 1);
        }
        if ((changedMask & ControllerPacket.LEFT_FLAG) != 0 && (inputMap & ControllerPacket.LEFT_FLAG) != 0) {
            conn.sendMouseHScroll((byte) -1);
        }

        conn.sendControllerInput(controllerNumber, getActiveControllerMask(),
                (short) 0, (byte) 0, (byte) 0, (short) 0, (short) 0, (short) 0, (short) 0);
    }

    public boolean tryHandleTouchpadEvent(MotionEvent event) {
        return axisProcessor.tryHandleTouchpadEvent(event);
    }

    public boolean handleMotionEvent(MotionEvent event) {
        return axisProcessor.handleMotionEvent(getContextForEvent(event), event);
    }

    public void handleRumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        hapticsSensorsHelper.handleRumble(controllerNumber, lowFreqMotor, highFreqMotor);
    }

    public void handleRumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        hapticsSensorsHelper.handleRumbleTriggers(controllerNumber, leftTrigger, rightTrigger);
    }

    public void handleSetMotionEventState(short controllerNumber, byte motionType, short reportRateHz) {
        hapticsSensorsHelper.handleSetMotionEventState(controllerNumber, motionType, reportRateHz);
    }

    public void handleSetControllerLED(short controllerNumber, byte r, byte g, byte b) {
        hapticsSensorsHelper.handleSetControllerLED(controllerNumber, r, g, b);
    }

    public boolean handleButtonUp(KeyEvent event) {
        if (!ControllerDeviceClassifier.shouldHandleKeyEventAsController(event)) {
            return false;
        }
        InputDeviceContext context = getContextForEvent(event);
        if (context == null) {
            return true;
        }
        return ControllerKeyRemapper.applyButtonUp(this, context, event);
    }

    public boolean handleButtonDown(KeyEvent event) {
        if (!ControllerDeviceClassifier.shouldHandleKeyEventAsController(event)) {
            return false;
        }
        InputDeviceContext context = getContextForEvent(event);
        if (context == null) {
            return true;
        }
        return ControllerKeyRemapper.applyButtonDown(this, context, event);
    }

    public void reportOscState(
            int buttonFlags,
            short leftStickX,
            short leftStickY,
            short rightStickX,
            short rightStickY,
            byte leftTrigger,
            byte rightTrigger
    ) {
        defaultContext.leftStickX = leftStickX;
        defaultContext.leftStickY = leftStickY;
        defaultContext.rightStickX = rightStickX;
        defaultContext.rightStickY = rightStickY;
        defaultContext.leftTrigger = leftTrigger;
        defaultContext.rightTrigger = rightTrigger;
        defaultContext.inputMap = buttonFlags;
        sendControllerInputPacket(defaultContext);
    }

    @Override
    public void reportControllerState(
            int controllerId,
            int buttonFlags,
            float leftStickX,
            float leftStickY,
            float rightStickX,
            float rightStickY,
            float leftTrigger,
            float rightTrigger
    ) {
        GenericControllerContext context = usbDeviceContexts.get(controllerId);
        if (context == null) {
            return;
        }
        axisProcessor.applyUsbControllerAxes(
                context, buttonFlags, leftStickX, leftStickY, rightStickX, rightStickY, leftTrigger, rightTrigger);
    }

    @Override
    public void reportControllerMotion(
            int controllerId,
            byte motionType,
            float motionX,
            float motionY,
            float motionZ
    ) {
        UsbDeviceContext context = usbDeviceContexts.get(controllerId);
        if (context != null && conn != null) {
            conn.sendControllerMotionEvent((byte) context.controllerNumber, motionType, motionX, motionY, motionZ);
        } else if (context != null) {
            gamepads.usbMotion(context, motionType, motionX, motionY, motionZ);
        }
    }

    @Override
    public void deviceRemoved(AbstractController controller) {
        UsbDeviceContext context = usbDeviceContexts.get(controller.getControllerId());
        if (context != null) {
            LimeLog.info("Removed controller: " + controller.getControllerId());
            releaseControllerNumber(context);
            context.destroy();
            usbDeviceContexts.remove(controller.getControllerId());
        }
    }

    @Override
    public void deviceAdded(AbstractController controller) {
        if (!stopped) {
            usbDeviceContexts.put(controller.getControllerId(), createUsbDeviceContextForDevice(controller));
        }
    }
}
