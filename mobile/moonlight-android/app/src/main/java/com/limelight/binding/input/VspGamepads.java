package com.limelight.binding.input;

import android.hardware.Sensor;
import android.hardware.SensorManager;
import android.os.Build;
import android.os.Looper;
import android.os.SystemClock;

import com.limelight.Game;
import com.limelight.LimeLog;
import com.limelight.binding.input.ControllerDeviceContext.InputDeviceContext;
import com.limelight.binding.input.ControllerDeviceContext.UsbDeviceContext;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeVideoReceiveLoop;

import java.util.concurrent.atomic.AtomicReferenceArray;

/** Slot lifetime follows input assignment, not Android's transient InputDevice ID. */
final class VspGamepads implements VibeVideoReceiveLoop.GamepadFeedback {
    static final int RUMBLE = 1, ACCEL = 2, GYRO = 4, REMOVED = 8;
    private final ControllerHandler owner;
    private final Game game;
    private final AtomicReferenceArray<Slot> slots = new AtomicReferenceArray<>(16);
    private final Slot[] paused = new Slot[16];
    private volatile VibeSessionCoordinator session;
    private volatile long receiving;
    private volatile boolean focused;
    private volatile int active;
    private int sequence;

    private final class Slot {
        final InputDeviceContext source;
        final long handle;
        final int offered;
        final Runnable stopMotor = () -> vibrate(this, (short) 0, (short) 0, 0);
        volatile int granted;
        volatile int revision;
        boolean vibrating;

        Slot(InputDeviceContext source, long handle, int offered) {
            this.source = source;
            this.handle = handle;
            this.offered = offered;
        }
    }

    VspGamepads(ControllerHandler owner) {
        this.owner = owner;
        game = owner.activityContext instanceof Game ? (Game) owner.activityContext : null;
    }

    void attach(VibeSessionCoordinator session) {
        this.session = session;
        focused = game != null && game.hasWindowFocus();
        session.setGamepadFeedback(this);
    }

    private boolean live(long handle) {
        return focused && game != null && game.connected && !game.streamBackgrounded
                && handle > 0 && receiving == handle && session.getActiveVspClientHandle() == handle
                && !session.isClosed() && !session.isReconnecting();
    }

    boolean canPoint() { return live(receiving); }

    void pointer(int dx, int dy, int v, int h) {
        if (canPoint()) session.dispatchPointerKeyAndWheel(dx, dy, v, h,
                session.getLastButtonFlags(), false, 0, false);
    }

    void mouseButtons(int changed, int held) {
        if (changed == 0 || !canPoint()) return;
        if ((changed & ControllerPacket.A_FLAG) != 0)
            session.dispatchMouseButtonTransition(MouseButtonPacket.BUTTON_LEFT, (held & ControllerPacket.A_FLAG) != 0);
        if ((changed & ControllerPacket.B_FLAG) != 0)
            session.dispatchMouseButtonTransition(MouseButtonPacket.BUTTON_RIGHT, (held & ControllerPacket.B_FLAG) != 0);
        int pressed = changed & held;
        int v = ((pressed & ControllerPacket.UP_FLAG) != 0 ? 120 : 0) - ((pressed & ControllerPacket.DOWN_FLAG) != 0 ? 120 : 0);
        int h = ((pressed & ControllerPacket.RIGHT_FLAG) != 0 ? 120 : 0) - ((pressed & ControllerPacket.LEFT_FLAG) != 0 ? 120 : 0);
        if ((v | h) != 0) pointer(0, 0, v, h);
    }

    void focus(boolean enabled) {
        boolean now = enabled && game != null && !game.streamBackgrounded
                && !(Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.isInPictureInPictureMode());
        if (focused == now) return;
        focused = now;
        if (now) restoreAssigned();
        else suspendSlots(receiving);
    }

    private synchronized void restoreAssigned() {
        if (!live(receiving)) return;
        for (Slot slot : paused) {
            if (slot != null) restore(slot.source);
        }
    }

    synchronized void restore(InputDeviceContext source) {
        if (source.assignedControllerNumber && slots.get(source.controllerNumber) == null) {
            send(source, 0, 0, 0, (short) 0, (short) 0, (short) 0, (short) 0);
        }
    }

    boolean hasUsbMotion(InputDeviceContext source) {
        return source instanceof UsbDeviceContext && owner.prefConfig.gamepadMotionSensors
                && (((UsbDeviceContext) source).device.getCapabilities()
                    & (MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO)) != 0;
    }

    private int capabilities(InputDeviceContext source) {
        PreferenceConfiguration prefs = owner.prefConfig;
        boolean usb = source instanceof UsbDeviceContext;
        int caps = usb ? ((UsbDeviceContext) source).device.getCapabilities() : 0;
        boolean rumble = usb ? (caps & MoonBridge.LI_CCAP_RUMBLE) != 0
                : source.inputDevice != null
                    ? source.vibrator != null || source.vibratorManager != null
                        || owner.sceManager.isRecognizedDevice(source.inputDevice)
                        || (source.controllerNumber == 0 && prefs.vibrateFallbackToDevice)
                    : prefs.onscreenController && prefs.vibrateOsc && !prefs.onlyL3R3;
        int flags = prefs.enableRumble && rumble ? RUMBLE : 0;
        SensorManager sm = source.sensorManager;
        if (sm != null && (sm == owner.deviceSensorManager
                ? prefs.gamepadMotionSensorsFallbackToDevice : prefs.gamepadMotionSensors)) {
            if (sm.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null) flags |= ACCEL;
            if (sm.getDefaultSensor(Sensor.TYPE_GYROSCOPE) != null) flags |= GYRO;
        } else if (hasUsbMotion(source)) {
            if ((caps & MoonBridge.LI_CCAP_ACCEL) != 0) flags |= ACCEL;
            if ((caps & MoonBridge.LI_CCAP_GYRO) != 0) flags |= GYRO;
        }
        return flags;
    }

    // InputDevice and USB reports arrive on separate threads. Capability changes
    // and their snapshot must stay ordered, including a final neutral snapshot.
    synchronized void send(InputDeviceContext source, int buttons, int lt, int rt,
                           short lx, short ly, short rx, short ry) {
        long handle = receiving;
        int id = source.controllerNumber;
        if (!live(handle) || !source.assignedControllerNumber || id < 0 || id >= slots.length()) return;
        Slot slot = slots.get(id);
        if (slot == null || slot.handle != handle || (slot.source != source
                && !slot.source.hasJoystickAxes && !(slot.source instanceof UsbDeviceContext)
                && (source.hasJoystickAxes || source instanceof UsbDeviceContext))) {
            if (slot != null) remove(slot.source, false);
            paused[id] = null;
            slot = new Slot(source, handle, capabilities(source));
            VibeQuicNativeBridge.nativeSetGamepadCapabilities(handle, id, slot.offered);
            slots.set(id, slot);
            if (slot.offered != 0) active |= 1 << id;
        }
        VibeQuicNativeBridge.nativeSendControllerSnapshot(handle, id, ++sequence, buttons, lt, rt, lx, ly, rx, ry);
    }

    synchronized void remove(InputDeviceContext source, boolean unplugged) {
        int id = source.controllerNumber;
        Slot slot = slots.get(id);
        if (slot == null && paused[id] != null && paused[id].source == source) {
            slot = paused[id];
            paused[id] = null;
            if (unplugged && session.getActiveVspClientHandle() == slot.handle) clear(slot, REMOVED);
            return;
        }
        if (slot == null || slot.source != source) return;
        slots.set(id, null);
        active &= ~(1 << id);
        slot.granted = 0;
        clear(slot, unplugged ? REMOVED : 0);
        if (source instanceof UsbDeviceContext) stopUsb(slot);
        dispatchRetirement(slot);
    }

    private void clear(Slot slot, int state) {
        int id = slot.source.controllerNumber;
        VibeQuicNativeBridge.nativeSetGamepadCapabilities(slot.handle, id, state);
        VibeQuicNativeBridge.nativeSendControllerSnapshot(slot.handle, id, ++sequence, 0, 0, 0,
                (short) 0, (short) 0, (short) 0, (short) 0);
    }

    private void dispatchRetirement(Slot slot) {
        if (Looper.myLooper() == Looper.getMainLooper()) retire(slot);
        else owner.mainThreadHandler.post(() -> retire(slot));
    }

    private void retire(Slot slot) {
        slot.source.disableSensors();
        if (!(slot.source instanceof UsbDeviceContext)) slot.stopMotor.run();
    }

    private synchronized void suspendSlots(long handle) {
        for (int id = 0; id < slots.length(); id++) {
            Slot slot = slots.get(id);
            if (slot != null && slot.handle == handle) {
                remove(slot.source, false);
                paused[id] = slot;
            }
        }
    }

    @Override public void suspend(long handle) {
        if (receiving == handle) receiving = 0;
        suspendSlots(handle);
    }

    @Override public void poll(long handle) {
        if (session.getActiveVspClientHandle() != handle) return;
        if (receiving != handle) {
            if (receiving > 0) suspend(receiving);
            if (session.isClosed() || session.isReconnecting() || game == null || !game.connected) return;
            receiving = handle;
            owner.mainThreadHandler.post(this::restoreAssigned);
        }
        if (active == 0 || !live(handle)) return;
        boolean canRumble = false;
        for (int bits = active; bits != 0; bits &= bits - 1) {
            int id = Integer.numberOfTrailingZeros(bits);
            Slot slot = slots.get(id);
            if (slot == null || slot.handle != handle) continue;
            int allowed = VibeQuicNativeBridge.nativeAllowedGamepadCapabilities(handle, id);
            int next = allowed < 0 ? 0 : slot.offered & allowed;
            canRumble |= (next & RUMBLE) != 0;
            if (next != slot.granted) {
                slot.revision++;
                slot.granted = next;
                if ((next & RUMBLE) == 0 && slot.source instanceof UsbDeviceContext) stopUsb(slot);
                owner.mainThreadHandler.post(() -> applyGrant(slot, next));
            }
        }
        if (!canRumble) return;
        for (int n = 0; n < slots.length(); n++) {
            long event = VibeQuicNativeBridge.nativePopGamepadRumble(handle);
            if (event <= 0) break;
            int id = (int) (event >>> 48) & 255;
            Slot slot = id < slots.length() ? slots.get(id) : null;
            if (slot == null || slot.handle != handle || (slot.granted & RUMBLE) == 0) continue;
            long deadline = SystemClock.uptimeMillis() + ((event >>> 32) & 65535);
            int revision = slot.revision;
            owner.mainThreadHandler.post(() -> {
                if (slots.get(id) != slot || !live(handle) || slot.revision != revision
                        || (slot.granted & RUMBLE) == 0) return;
                vibrate(slot, (short) event, (short) (event >>> 16), (int) (deadline - SystemClock.uptimeMillis()));
            });
        }
    }

    private void applyGrant(Slot slot, int next) {
        if (slots.get(slot.source.controllerNumber) != slot) return;
        int granted = live(slot.handle) ? next & slot.granted : 0;
        if ((granted & RUMBLE) == 0 && !(slot.source instanceof UsbDeviceContext)) slot.stopMotor.run();
        if (slot.source.sensorManager != null) {
            try {
                owner.hapticsSensorsHelper.setStandaloneSensors(slot.source, granted);
            } catch (RuntimeException unavailable) {
                slot.source.disableSensors();
                LimeLog.warning("Gamepad sensors unavailable");
            }
        }
    }

    private void vibrate(Slot slot, short low, short high, int durationMs) {
        boolean on = owner.prefConfig.enableRumble && durationMs > 0 && durationMs <= 500 && (low | high) != 0;
        if (slot.source instanceof UsbDeviceContext) {
            if (on) usbRumble(slot, low, high, durationMs);
            else stopUsb(slot);
            return;
        }
        owner.mainThreadHandler.removeCallbacks(slot.stopMotor);
        if (!on && !slot.vibrating) return;
        slot.vibrating = on;
        if (on) owner.mainThreadHandler.postDelayed(slot.stopMotor, durationMs);
        try {
            owner.hapticsSensorsHelper.handleRumble(slot.source.controllerNumber, slot.source,
                    on ? low : 0, on ? high : 0, on ? durationMs : 0);
        } catch (RuntimeException unavailable) {
            LimeLog.warning("Gamepad vibration unavailable");
        }
    }

    // USB drivers may block on bulkTransfer and have no hardware duration limit.
    private synchronized void usbRumble(Slot slot, short low, short high, int durationMs) {
        if (slots.get(slot.source.controllerNumber) != slot || (slot.granted & RUMBLE) == 0) return;
        long now = SystemClock.uptimeMillis();
        long deadline = now + durationMs;
        owner.backgroundThreadHandler.removeCallbacksAndMessages(slot);
        slot.vibrating = true;
        owner.backgroundThreadHandler.postAtTime(() -> {
            if (slots.get(slot.source.controllerNumber) == slot && (slot.granted & RUMBLE) != 0
                    && live(slot.handle) && SystemClock.uptimeMillis() < deadline) {
                writeUsb(slot, low, high);
            }
        }, slot, now);
        owner.backgroundThreadHandler.postAtTime(() -> writeUsb(slot, (short) 0, (short) 0), slot, deadline);
    }

    private synchronized void stopUsb(Slot slot) {
        if (!slot.vibrating) return;
        slot.vibrating = false;
        owner.backgroundThreadHandler.removeCallbacksAndMessages(slot);
        owner.backgroundThreadHandler.post(() -> writeUsb(slot, (short) 0, (short) 0));
    }

    private void writeUsb(Slot slot, short low, short high) {
        try {
            ((UsbDeviceContext) slot.source).device.rumble(low, high);
        } catch (RuntimeException unavailable) {
            LimeLog.warning("USB gamepad vibration unavailable");
        }
    }

    void usbMotion(UsbDeviceContext source, byte kind, float x, float y, float z) {
        if (source.sensorManager != null) return;
        // The Pro Controller USB driver reports g and degrees/s. Align the
        // accelerometer axes with its already rotated gyroscope axes.
        long us = SystemClock.elapsedRealtimeNanos() / 1000;
        if (kind == MoonBridge.LI_MOTION_TYPE_ACCEL) {
            float g = SensorManager.GRAVITY_EARTH;
            motion(source, kind, us, -y * g, z * g, -x * g);
        } else {
            float radians = (float) (Math.PI / 180);
            motion(source, kind, us, x * radians, y * radians, z * radians);
        }
    }

    void motion(InputDeviceContext source, byte kind, long us, float x, float y, float z) {
        Slot slot = slots.get(source.controllerNumber);
        if (slot == null || slot.source != source || !live(slot.handle)
                || (slot.granted & (kind == MoonBridge.LI_MOTION_TYPE_ACCEL ? ACCEL : GYRO)) == 0) return;
        VibeQuicNativeBridge.nativeSendGamepadMotion(slot.handle, source.controllerNumber, kind, us, x, y, z);
    }
}
