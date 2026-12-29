package com.limelight.binding.input;

import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.os.CombinedVibration;
import android.os.Looper;
import android.os.VibrationAttributes;
import android.os.VibratorManager;
import android.view.InputDevice;
import android.view.MotionEvent;

import com.limelight.Game;
import com.limelight.binding.input.ControllerDeviceContext.InputDeviceContext;
import com.limelight.binding.input.ControllerDeviceContext.UsbDeviceContext;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;

import org.cgutman.shieldcontrollerextensions.SceManager;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.mockito.Mockito.*;
import static org.robolectric.util.ReflectionHelpers.ClassParameter.from;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class, VspGamepadsTest.Wire.class})
public class VspGamepadsTest {
    @Implements(value = VibeQuicNativeBridge.class, isInAndroidSdk = false)
    public static class Wire {
        static int[] offers, grants;
        static int reads, snapshots, lastSlot, motions;
        static float[] axes;
        static long event;

        @Implementation protected static int nativeSetGamepadCapabilities(long h, int id, int value) {
            offers[id] = value;
            grants[id] = 0;
            return 0;
        }
        @Implementation protected static int nativeAllowedGamepadCapabilities(long h, int id) {
            reads++;
            return grants[id];
        }
        @Implementation protected static int nativeSendControllerSnapshot(long h, int id, int seq,
                int flags, int lt, int rt, short lx, short ly, short rx, short ry) {
            lastSlot = id;
            snapshots++;
            return 0;
        }
        @Implementation protected static long nativePopGamepadRumble(long h) {
            long result = event;
            event = 0;
            return result;
        }
        @Implementation protected static int nativeSendGamepadMotion(long h, int id, int type,
                long timestampUs, float x, float y, float z) {
            lastSlot = id;
            axes = new float[]{x, y, z};
            motions++;
            return 0;
        }
    }

    private ControllerHandler owner;
    private VibeSessionCoordinator session;
    private VspGamepads pads;

    @Before public void setup() {
        Wire.offers = new int[16];
        Wire.grants = new int[16];
        Wire.reads = Wire.snapshots = Wire.motions = 0;
        Wire.event = 0;
        Game game = Robolectric.buildActivity(Game.class).get();
        game.connected = true;
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.enableRumble = true;
        prefs.gamepadMotionSensors = true;
        prefs.multiController = true;
        session = mock(VibeSessionCoordinator.class);
        when(session.getActiveVspClientHandle()).thenReturn(41L);
        // There is no NVIDIA Shield service binder on the Robolectric device.
        try (org.mockito.MockedConstruction<SceManager> ignored = mockConstruction(SceManager.class)) {
            owner = new ControllerHandler(game, null, game, prefs);
        }
        owner.attachGamepads(session);
        owner.onGamepadFocus(true);
        pads = owner.gamepads;
        pads.poll(41);
        idle();
    }

    @After public void destroy() {
        if (owner != null) owner.destroy();
    }

    private static void idle() {
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    private InputDeviceContext add(int androidId) {
        InputDeviceContext ctx = new InputDeviceContext(owner);
        ctx.id = androidId;
        ctx.inputDevice = mock(InputDevice.class);
        ctx.hasJoystickAxes = ctx.external = true;
        ctx.vibratorManager = mock(VibratorManager.class);
        when(ctx.vibratorManager.getVibratorIds()).thenReturn(new int[]{14, 19});
        owner.inputDeviceContexts.put(ctx.id, ctx);
        return ctx;
    }

    @Test public void rumbleFollowsSlotNotDeviceIdAndExpiresWithoutFurtherTraffic() {
        pads.poll(41);
        assertEquals(0, Wire.reads);
        InputDeviceContext first = add(95), second = add(51);
        owner.sendControllerInputPacket(first);
        owner.sendControllerInputPacket(second);
        assertEquals(1, Wire.lastSlot);
        assertEquals(1, Wire.offers[1]);
        Wire.grants[1] = 1;
        Wire.event = 0x0101_0064_8001_ffffL;
        pads.poll(41);
        idle();
        verifyNoInteractions(first.vibratorManager);
        verify(second.vibratorManager).vibrate(any(CombinedVibration.class), any(VibrationAttributes.class));
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(101, TimeUnit.MILLISECONDS);
        verify(second.vibratorManager).cancel();
        Wire.event = 0x0101_01f4_ffff_8000L;
        pads.poll(41);
        idle();
        Wire.grants[1] = 0;
        pads.poll(41);
        idle();
        verify(second.vibratorManager, times(2)).cancel();
    }

    @Test public void pendingRumbleCannotCrossFocusLossOrAReplacementSession() {
        InputDeviceContext pad = add(321);
        owner.sendControllerInputPacket(pad);
        Wire.grants[0] = 1;
        Wire.event = 0x0100_01f4_ffff_8000L;
        pads.poll(41);
        owner.onGamepadFocus(false);
        idle();
        assertEquals(0, Wire.offers[0]);
        verifyNoInteractions(pad.vibratorManager);
        owner.onGamepadFocus(true);
        assertEquals(1, Wire.offers[0]);
        pads.suspend(41);
        when(session.getActiveVspClientHandle()).thenReturn(42L);
        when(session.isReconnecting()).thenReturn(true);
        pads.poll(42);
        idle();
        assertEquals(0, Wire.offers[0]);
        when(session.isReconnecting()).thenReturn(false);
        pads.poll(42);
        idle();
        assertEquals(1, Wire.offers[0]);
        pads.suspend(41);
        assertEquals(1, Wire.offers[0]);
        owner.onGamepadFocus(false);
        owner.onInputDeviceRemoved(pad.id);
        assertEquals(VspGamepads.REMOVED, Wire.offers[0]);
    }

    @Test public void grantChoosesPhysicalSensorAndNeverImplicitlyActivatesTablet() {
        InputDeviceContext pad = add(101);
        SensorManager physical = mock(SensorManager.class);
        Sensor gyro = mock(Sensor.class);
        when(physical.getDefaultSensor(Sensor.TYPE_GYROSCOPE)).thenReturn(gyro);
        when(physical.registerListener(any(SensorEventListener.class), same(gyro), eq(8000),
                same(owner.backgroundThreadHandler))).thenReturn(true);
        pad.sensorManager = physical;
        owner.sendControllerInputPacket(pad);
        assertEquals(5, Wire.offers[0]);
        assertNull(pad.gyroListener);
        pads.motion(pad, (byte) 2, 10000, 1, 2, 3);
        assertEquals(0, Wire.motions);
        Wire.grants[0] = 4;
        pads.poll(41);
        idle();
        SensorEventListener listener = pad.gyroListener;
        assertNotNull(listener);
        verify(physical).registerListener(listener, gyro, 8000, owner.backgroundThreadHandler);
        SensorEvent sample = ReflectionHelpers.callConstructor(SensorEvent.class, from(int.class, 3));
        sample.timestamp = 20_000_000L;
        sample.values[0] = -1;
        sample.values[1] = 2;
        sample.values[2] = 3;
        listener.onSensorChanged(sample);
        assertArrayEquals(new float[]{-1, 2, 3}, Wire.axes, 0);
        sample.timestamp += 10_000_000L;
        listener.onSensorChanged(sample);
        assertEquals(1, Wire.motions);
        sample.timestamp += 100_000_000L;
        listener.onSensorChanged(sample);
        assertEquals(2, Wire.motions);
        Wire.grants[0] = 0;
        pads.poll(41);
        idle();
        verify(physical).unregisterListener(listener);
        assertNull(pad.gyroListener);
        sample.timestamp += 100_000_000L;
        listener.onSensorChanged(sample);
        assertEquals(2, Wire.motions);
        owner.onGamepadFocus(false);
        pad.sensorManager = owner.deviceSensorManager;
        owner.onGamepadFocus(true);
        assertEquals(1, Wire.offers[0]);
    }

    @Test public void usbSensorUnitsAndControllerPreferences() {
        AbstractController controller = mock(AbstractController.class);
        when(controller.getControllerId()).thenReturn(65);
        when(controller.getCapabilities()).thenReturn((short)
                (MoonBridge.LI_CCAP_RUMBLE | MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO));
        owner.deviceAdded(controller);
        UsbDeviceContext ctx = owner.usbDeviceContexts.get(65);
        owner.sendControllerInputPacket(ctx);
        assertEquals(7, Wire.offers[0]);
        Wire.grants[0] = 6;
        pads.poll(41);
        owner.reportControllerMotion(65, (byte) 2, 0, 180, -90);
        assertArrayEquals(new float[]{0, (float) Math.PI, (float) -Math.PI / 2}, Wire.axes, 0.0001f);
        owner.reportControllerMotion(65, (byte) 1, 0, 0, 1);
        assertArrayEquals(new float[]{0, SensorManager.GRAVITY_EARTH, 0}, Wire.axes, 0.0001f);
        assertEquals(0, Wire.lastSlot);
        owner.onGamepadFocus(false);
        owner.prefConfig.enableRumble = owner.prefConfig.gamepadMotionSensors = false;
        owner.onGamepadFocus(true);
        assertEquals(0, Wire.offers[0]);
        owner.reportControllerMotion(65, (byte) 2, 1, 2, 3);
        assertEquals(2, Wire.motions);
    }

    @Test public void standalonePadContactsRespectTouchpadAsMouse() {
        MotionEvent touch = MotionEvent.obtain(1, 1, MotionEvent.ACTION_DOWN, 1, 2, 0);
        try {
            touch.setSource(InputDevice.SOURCE_TOUCHPAD);
            InputDeviceContext ctx = add(touch.getDeviceId());
            ctx.touchpadXRange = touchpadRange(MotionEvent.AXIS_X);
            ctx.touchpadYRange = touchpadRange(MotionEvent.AXIS_Y);
            owner.prefConfig.gamepadTouchpadAsMouse = false;
            assertTrue(owner.tryHandleTouchpadEvent(touch));
            owner.prefConfig.gamepadTouchpadAsMouse = true;
            assertFalse(owner.tryHandleTouchpadEvent(touch));
        } finally {
            touch.recycle();
        }
    }

    private static InputDevice.MotionRange touchpadRange(int axis) {
        return ReflectionHelpers.callConstructor(InputDevice.MotionRange.class,
                from(int.class, axis), from(int.class, InputDevice.SOURCE_TOUCHPAD),
                from(float.class, 0f), from(float.class, 1024f),
                from(float.class, 0f), from(float.class, 0f), from(float.class, 0f));
    }

    @Test public void usbStopIsNotLostWhenTheReceiveLoopExitsBeforeHandlerTeardown() {
        AbstractController controller = mock(AbstractController.class);
        when(controller.getControllerId()).thenReturn(90);
        when(controller.getCapabilities()).thenReturn(MoonBridge.LI_CCAP_RUMBLE);
        owner.deviceAdded(controller);
        owner.sendControllerInputPacket(owner.usbDeviceContexts.get(90));
        Wire.grants[0] = 1;
        Wire.event = 0x0100_01f4_8000_ffffL;
        pads.poll(41);
        idle();
        Shadows.shadowOf(owner.backgroundThreadHandler.getLooper()).idle();
        verify(controller).rumble((short) 0xffff, (short) 0x8000);
        pads.suspend(41);
        owner.stop();
        Shadows.shadowOf(owner.backgroundThreadHandler.getLooper()).idle();
        verify(controller).rumble((short) 0, (short) 0);
    }

    @Test public void standaloneStickMouseUsesVspAndReleasesOnFocusLoss() {
        InputDeviceContext pad = add(301);
        pad.mouseEmulationActive = true;
        pad.inputMap = ControllerPacket.B_FLAG;
        owner.sendControllerInputPacket(pad);
        assertEquals(0, Wire.snapshots);
        verify(session).dispatchMouseButtonTransition(MouseButtonPacket.BUTTON_RIGHT, true);
        owner.axisProcessor.sendEmulatedMouseMove((short) 32766, (short) 0, true, 4);
        verify(session).dispatchPointerKeyAndWheel(4, 0, 0, 0, 0, false, 0, false);
        owner.axisProcessor.sendEmulatedMouseScroll((short) 0, (short) 32766);
        verify(session).dispatchPointerKeyAndWheel(0, 0, 64, 0, 0, false, 0, false);
        owner.onGamepadFocus(false);
        verify(session).dispatchMouseButtonTransition(MouseButtonPacket.BUTTON_RIGHT, false);
        owner.axisProcessor.sendEmulatedMouseMove((short) 32766, (short) 0, true, 4);
        verify(session, times(1)).dispatchPointerKeyAndWheel(4, 0, 0, 0, 0, false, 0, false);
    }
}
