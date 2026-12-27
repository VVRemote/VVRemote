package com.limelight;

import android.app.Activity;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.ViewGroup;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.LinearLayout;

import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.ui.StreamContainer;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeMouseButtons;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeTouchPacketEncoder;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
public class GameTouchInputRoutingTest {
    private Game game;
    private final List<Integer> touchPhases = new ArrayList<>();
    private final List<Integer> buttons = new ArrayList<>();
    private final List<Integer> absolutePositions = new ArrayList<>();
    private final List<Integer> keys = new ArrayList<>();
    private int mouseX, mouseY, wheel, horizontalWheel, absoluteX;
    private FrameLayout root;

    @Before public void prepareStream() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(activity);
        game.prefConfig.ignoreSynthEvents = false;
        game.prefConfig.enableMultiTouchGestures = false;
        game.prefConfig.enableTouchSensitivity = false;
        game.prefConfig.trackpadSensitivityX = 100;
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);
        game.streamContainer = new StreamContainer(activity, null);
        game.streamContainer.init(game, game.prefConfig);
        game.streamContainer.layout(0, 0, 1280, 720);
        game.streamContainer.getSurfaceView().layout(0, 0, 1280, 720);
        game.vibeSessionCoordinator = new VibeSessionCoordinator(activity, game.prefConfig, 1280, 720);
        game.vibeSessionCoordinator.bindActiveTransportHandle(3020L, null);
        root = new FrameLayout(activity);
        root.addView(game.streamContainer);
        game.rootView = root;
        game.connected = game.grabbedInput = true;
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest((handle, track, seq, ts, count, data) -> {
            touchPhases.add(VibeTouchPacketEncoder.readIntLe(data, VibeTouchPacketEncoder.contactOffset(0) + 8));
            return 0;
        });
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(
                (handle, track, seq, x, y, flags, v, h, button, edge, down, gen, code) -> {
                    if (edge) keys.add(down ? code : -code);
                    mouseX = x;
                    mouseY = y;
                    horizontalWheel = h;
                    if (flags != 0) {
                        absoluteX = x;
                        absolutePositions.add(x);
                    }
                    wheel = v;
                    buttons.add(button);
                    return 0;
                });
    }

    @After public void releaseStream() {
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(null);
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(null);
        if (game != null && game.vibeSessionCoordinator != null) game.vibeSessionCoordinator.destroy();
    }

    private void dispatch(int source, int action, int x) {
        MotionEvent event = MotionEvent.obtain(100L, 120L, action, x, 250, 0);
        event.setSource(source);
        try {
            assertTrue(game.handleMotionEvent(game.streamContainer, event));
        } finally {
            event.recycle();
        }
    }

    private void tap(int source) {
        dispatch(source, MotionEvent.ACTION_DOWN, 400);
        dispatch(source, MotionEvent.ACTION_UP, 400);
    }

    private LinearLayout showMouse(boolean direct) {
        game.prefConfig.enableMultiTouchScreen = direct;
        game.prefConfig.showVirtualMouse = true;
        game.touchPointerController.initMouseMode();
        GameVirtualMouse overlay = (GameVirtualMouse) root.getChildAt(1);
        overlay.measure(View.MeasureSpec.makeMeasureSpec(1280, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(720, View.MeasureSpec.EXACTLY));
        overlay.layout(0, 0, 1280, 720);
        return (LinearLayout) overlay.getChildAt(1);
    }

    private static void key(View key, int action, int x, int y) {
        MotionEvent event = MotionEvent.obtain(100L, 120L, action, x, y, 0);
        try { assertTrue(key.dispatchTouchEvent(event)); }
        finally { event.recycle(); }
    }

    @Test public void directTouchAndExternalHardwareDoNotDependOnTheVirtualMouse() {
        game.touchPointerController.initMouseMode();
        assertEquals(1, root.getChildCount());
        tap(InputDevice.SOURCE_TOUCHSCREEN);
        assertEquals(Arrays.asList(VibeProtocolConstants.TOUCH_PHASE_DOWN, VibeProtocolConstants.TOUCH_PHASE_UP), touchPhases);
        assertTrue(buttons.isEmpty());
        tap(InputDevice.SOURCE_TOUCHPAD);
        assertEquals(Arrays.asList(1, 0), buttons);
        showMouse(true);
        tap(InputDevice.SOURCE_TOUCHSCREEN);
        assertEquals(4, touchPhases.size());
        assertEquals(Arrays.asList(1, 0), buttons);
        game.prefConfig.enableMultiTouchScreen = false;
        game.prefConfig.showVirtualMouse = false;
        game.touchPointerController.initMouseMode();
        tap(InputDevice.SOURCE_TOUCHSCREEN);
        assertEquals(4, touchPhases.size());
        tap(InputDevice.SOURCE_TOUCHPAD);
        assertEquals(Arrays.asList(1, 0, 1, 0), buttons);
    }

    @Test public void touchingCanvasWithOnlyMouseEnabledNeverSimulatesTrackpad() {
        showMouse(false);
        dispatch(InputDevice.SOURCE_TOUCHSCREEN, MotionEvent.ACTION_DOWN, 200);
        dispatch(InputDevice.SOURCE_TOUCHSCREEN, MotionEvent.ACTION_MOVE, 350);
        dispatch(InputDevice.SOURCE_TOUCHSCREEN, MotionEvent.ACTION_UP, 350);
        assertTrue(touchPhases.isEmpty());
        assertTrue(buttons.isEmpty());
        dispatch(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_DOWN, 200);
        dispatch(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_MOVE, 350);
        dispatch(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_UP, 350);
        assertEquals(150, mouseX);
        assertEquals(Arrays.asList(0), buttons);
    }

    @Test public void threeButtonsDragAndCancellationReleaseExactlyOnce() {
        LinearLayout row = showMouse(true);
        for (int i = 1; i <= 3; ++i) {
            key(row.getChildAt(i), MotionEvent.ACTION_DOWN, 12, 12);
            key(row.getChildAt(i), MotionEvent.ACTION_UP, 12, 12);
        }
        assertEquals(Arrays.asList(0, 1, 0, 0, 4, 0, 0, 2, 0), buttons);
        buttons.clear();
        key(row.getChildAt(1), MotionEvent.ACTION_DOWN, 12, 12);
        key(row.getChildAt(1), MotionEvent.ACTION_MOVE, 332, 12);
        assertEquals(49119, absoluteX, 48);
        game.touchPointerController.setMouseInDrawer(true);
        key(row.getChildAt(1), MotionEvent.ACTION_CANCEL, 332, 12);
        assertEquals(Arrays.asList(0, 1, 1, 0), buttons);
        assertEquals(View.GONE, root.getChildAt(1).getVisibility());
        game.touchPointerController.setMouseInDrawer(false);
        assertEquals(View.VISIBLE, root.getChildAt(1).getVisibility());
    }

    @Test public void scrollDoesNotEmitMiddleClickAndSwapDoesNotAffectExternalButtons() {
        LinearLayout row = showMouse(false);
        key(row.getChildAt(2), MotionEvent.ACTION_DOWN, 10, 180);
        key(row.getChildAt(2), MotionEvent.ACTION_MOVE, 10, 30);
        key(row.getChildAt(2), MotionEvent.ACTION_UP, 10, 30);
        assertTrue(wheel >= 120);
        assertFalse(buttons.contains(4));
        game.prefConfig.swapVirtualButtons = true;
        buttons.clear();
        row.getChildAt(1).performClick();
        tap(InputDevice.SOURCE_TOUCHPAD);
        assertEquals(Arrays.asList(0, 2, 0, 1, 0), buttons);
    }

    @Test public void wheelOnlyExpandsWhilePressedAndReleasesWithoutAnExtraTick() {
        LinearLayout row = showMouse(false);
        GameVirtualMouse layer = (GameVirtualMouse)root.getChildAt(1);
        View thumb = layer.getChildAt(2);
        assertEquals(View.INVISIBLE, thumb.getVisibility());
        key(row.getChildAt(2), MotionEvent.ACTION_DOWN, 12, 150);
        assertEquals(View.VISIBLE, thumb.getVisibility());
        key(row.getChildAt(2), MotionEvent.ACTION_MOVE, 12, 60);
        int scrolled = wheel;
        assertTrue(scrolled > 0);
        key(row.getChildAt(2), MotionEvent.ACTION_UP, 12, 60);
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
                .idleFor(220, java.util.concurrent.TimeUnit.MILLISECONDS);
        assertEquals(View.INVISIBLE, thumb.getVisibility());
        assertEquals(scrolled, wheel);
        assertFalse(buttons.contains(4));
        key(row.getChildAt(2), MotionEvent.ACTION_DOWN, 12, 70);
        key(row.getChildAt(2), MotionEvent.ACTION_CANCEL, 12, 70);
        assertEquals(View.INVISIBLE, thumb.getVisibility());
        assertEquals(scrolled, wheel);
    }

    @Test public void cancelledExternalTouchpadAndMiddleButtonNeverSynthesizeATap() {
        LinearLayout row = showMouse(false);
        dispatch(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_DOWN, 200);
        dispatch(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_CANCEL, 200);
        assertTrue(buttons.isEmpty());
        key(row.getChildAt(2), MotionEvent.ACTION_DOWN, 14, 12);
        key(row.getChildAt(2), MotionEvent.ACTION_CANCEL, 14, 12);
        assertEquals(Arrays.asList(0), buttons);
    }

    @Test public void hidOrderMatchesWindowsAndSdlAcrossMousePenAndVirtualInputs() {
        // Independent host contract: VspSessionBridge::kHidBitToHostMouseButton.
        int[] hostButtonAtBit = {1, 3, 2, 4, 5};
        int[] events = {MotionEvent.BUTTON_PRIMARY, MotionEvent.BUTTON_SECONDARY, MotionEvent.BUTTON_TERTIARY,
                MotionEvent.BUTTON_BACK, MotionEvent.BUTTON_FORWARD};
        for (int i = 0; i < hostButtonAtBit.length; ++i) {
            assertEquals(1 << i, VibeMouseButtons.fromPacketIndex(hostButtonAtBit[i]));
            assertEquals(1 << i, VibeMouseButtons.fromMotionEvent(events[i], true));
        }
        assertEquals(2, VibeMouseButtons.fromMotionEvent(MotionEvent.BUTTON_STYLUS_PRIMARY, false));
        assertEquals(4, VibeMouseButtons.fromMotionEvent(MotionEvent.BUTTON_STYLUS_SECONDARY, false));
        assertEquals(7, VibeMouseButtons.fromMotionEvent(31, false));
        assertEquals(0, VibeMouseButtons.fromPacketIndex(0));
        game.mouseButtonEvent(3, true);
        game.mouseButtonEvent(2, true);
        game.mouseButtonEvent(3, false);
        game.mouseButtonEvent(2, false);
        assertEquals(Arrays.asList(2, 6, 4, 0), buttons);
    }

    @Test public void virtualMouseAndHardwarePadShareTheHostCursorAndHotspot() {
        game.prefConfig.enableVspLocalHwCursor = true;
        game.vibeSessionCoordinator.attachOverlayToRoot(root);
        var pointer = game.vibeSessionCoordinator.getLocalCursorOverlay();
        assertNotNull(pointer);
        game.prefConfig.showVirtualMouse = true;
        game.prefConfig.enableMultiTouchScreen = false;
        game.touchPointerController.initMouseMode();
        GameVirtualMouse mouse = (GameVirtualMouse) root.getChildAt(2);
        mouse.measure(View.MeasureSpec.makeMeasureSpec(1280, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(720, View.MeasureSpec.EXACTLY));
        mouse.layout(0, 0, 1280, 720);
        assertEquals(2, mouse.getChildCount());
        int custom = com.limelight.vibe.VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA;
        final byte[] pixels = new byte[32*32*4];
        Arrays.fill(pixels,(byte)255);
        pointer.applyWireCursorShapeMessage(0,21,true,custom,32,32,3,4,pixels);
        assertEquals(View.VISIBLE,pointer.getVisibility());
        float anchor = pointer.getX() + 3;
        pointer.updatePointerPosition(212,180);
        pointer.applyWireCursorShapeMessage(0,22,true,custom,32,32,10,12,pixels);
        assertEquals(anchor,pointer.getX()+10,0.01);
        assertEquals(2, pointer.getCachedCursorCount());
        padMotion(InputDevice.SOURCE_TOUCHPAD,MotionEvent.ACTION_HOVER_MOVE,MotionEvent.TOOL_TYPE_MOUSE,3,4,0);
        assertEquals(202,pointer.getX(),0.01);
        assertEquals(3,mouseX);
        pointer.updatePointerPosition(260,280);
        pointer.applyWireCursorShapeMessage(0,0,true,2,0,0,0,0,null);
        assertEquals(2,pointer.getCurrentCursorKind());
        assertEquals(260,pointer.getX()+pointer.getHotspotX(),0.51);
        pointer.applyWireCursorShapeMessage(0,0,true,3,0,0,0,0,null);
        assertEquals(3,pointer.getCurrentCursorKind());
        View move = ((LinearLayout)mouse.getChildAt(0)).getChildAt(0);
        key(move,MotionEvent.ACTION_DOWN,10,10);
        key(move,MotionEvent.ACTION_MOVE,110,10);
        assertEquals(360,pointer.getX()+pointer.getHotspotX(),0.51);
        key(move,MotionEvent.ACTION_UP,110,10);
        pointer.applyWireCursorShapeMessage(0,0,false,10,0,0,0,0,null);
        assertEquals(View.GONE,pointer.getVisibility());
        pointer.applyWireCursorShapeMessage(0,21,true,custom,32,32,3,4,new byte[0]);
        assertEquals(View.VISIBLE,pointer.getVisibility());
        assertEquals(custom,pointer.getCurrentCursorKind());
        pointer.setUserEnabled(false);
        assertEquals(View.GONE,pointer.getVisibility());
        assertEquals(View.VISIBLE,mouse.getVisibility());
    }

    @Test public void mouseButtonsStayAboveTheKeyboardWithoutChangingPointerCoordinates() {
        LinearLayout row = showMouse(true);
        View cursor = ((ViewGroup) root.getChildAt(1)).getChildAt(0);
        float y = cursor.getY();
        game.touchPointerController.setKeyboardTop(330);
        assertTrue(row.getY() + row.getHeight() <= 330);
        assertEquals(y, cursor.getY(), 0.01);
        assertTrue(buttons.isEmpty());
        game.touchPointerController.setKeyboardTop(0);
        assertTrue(row.getY() >= 0);
    }

    @Test public void externalTrackpadRespectsAxisSettingsAndHighResolutionScroll() {
        game.prefConfig.enableMultiTouchScreen = game.prefConfig.showVirtualMouse = false;
        game.prefConfig.trackpadSwapAxis = true;
        game.prefConfig.trackpadSensitivityY = -50;
        dispatch(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_DOWN, 200);
        dispatch(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_MOVE, 350);
        dispatch(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_UP, 350);
        assertEquals(0, mouseX);
        assertEquals(-75, mouseY);
        MotionEvent.PointerProperties prop = new MotionEvent.PointerProperties();
        prop.id = 0;
        prop.toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords coords = new MotionEvent.PointerCoords();
        coords.setAxisValue(MotionEvent.AXIS_HSCROLL, -0.25f);
        coords.setAxisValue(MotionEvent.AXIS_VSCROLL, 0.5f);
        MotionEvent event = MotionEvent.obtain(100, 130, MotionEvent.ACTION_SCROLL, 1,
                new MotionEvent.PointerProperties[]{prop}, new MotionEvent.PointerCoords[]{coords},
                0, 0, 1, 1, 0, 0, InputDevice.SOURCE_TOUCHPAD, 0);
        try { assertTrue(game.handleMotionEvent(game.streamContainer, event)); }
        finally { event.recycle(); }
        assertEquals(60, wheel);
        assertEquals(-30, horizontalWheel);
        assertTrue(touchPhases.isEmpty());
    }

    private void padMotion(int source, int action, int tool, float dx, float dy, int flags) {
        padMotion(source,action,tool,dx,dy,flags,0);
    }

    private void padMotion(int source, int action, int tool, float dx, float dy, int flags, int changed) {
        MotionEvent.PointerProperties p = new MotionEvent.PointerProperties();
        p.id = 0;
        p.toolType = tool;
        MotionEvent.PointerCoords c = new MotionEvent.PointerCoords();
        if (source == InputDevice.SOURCE_MOUSE_RELATIVE) {
            c.x = dx;
            c.y = dy;
        } else {
            c.setAxisValue(MotionEvent.AXIS_RELATIVE_X, dx);
            c.setAxisValue(MotionEvent.AXIS_RELATIVE_Y, dy);
        }
        MotionEvent e = MotionEvent.obtain(100, 130, action, 1,
                new MotionEvent.PointerProperties[]{p}, new MotionEvent.PointerCoords[]{c},
                0, flags, 1, 1, 0, 0, source, 0);
        // The Android framework sets this separately from the held-button mask.
        if (changed != 0) org.robolectric.util.ReflectionHelpers.callInstanceMethod(e, "setActionButton",
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(int.class, changed));
        try { assertTrue(game.handleMotionEvent(game.streamContainer, e)); }
        finally { e.recycle(); }
    }

    @Test public void clickpadPressWithoutButtonMaskHoldsLeftAcrossCapturedMovement() {
        showMouse(false);
        int pad = InputDevice.SOURCE_TOUCHPAD, finger = MotionEvent.TOOL_TYPE_FINGER;
        padMotion(pad, MotionEvent.ACTION_DOWN, finger, 0, 0, 0);
        assertTrue(buttons.isEmpty());
        padMotion(pad, MotionEvent.ACTION_BUTTON_PRESS, finger, 0, 0, 0);
        assertEquals(Arrays.asList(1),buttons);
        padMotion(InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, finger, 12, 0, 0);
        assertEquals(Arrays.asList(1,1),buttons);
        assertEquals(12,mouseX);
        padMotion(pad, MotionEvent.ACTION_BUTTON_RELEASE, finger, 0, 0, 0);
        padMotion(pad, MotionEvent.ACTION_UP, finger, 0, 0, 0);
        assertEquals(Arrays.asList(1,1,0),buttons);
        assertTrue(touchPhases.isEmpty());
    }

    @Test public void pressBeforeDownAndMissingMoveMaskDoNotSplitOneDragIntoTwoClicks() {
        int pad = InputDevice.SOURCE_TOUCHPAD, finger = MotionEvent.TOOL_TYPE_FINGER;
        padMotion(pad, MotionEvent.ACTION_BUTTON_PRESS, finger, 0, 0, 0, MotionEvent.BUTTON_PRIMARY);
        padMotion(pad, MotionEvent.ACTION_DOWN, finger, 0, 0, MotionEvent.BUTTON_PRIMARY);
        padMotion(pad, MotionEvent.ACTION_MOVE, finger, 55, 0, 0);
        assertEquals(Arrays.asList(1,1),buttons);
        padMotion(pad, MotionEvent.ACTION_UP, finger, 0, 0, 0);
        padMotion(pad, MotionEvent.ACTION_BUTTON_RELEASE, finger, 0, 0, 0, MotionEvent.BUTTON_PRIMARY);
        assertEquals(Arrays.asList(1,1,0),buttons);
    }

    @Test public void clickpadKeepsLeftWhenHoverMovesHaveNoButtonMask() {
        int pad = InputDevice.SOURCE_TOUCHPAD, finger = MotionEvent.TOOL_TYPE_FINGER;
        padMotion(pad, MotionEvent.ACTION_BUTTON_PRESS, finger, 0, 0, 0, MotionEvent.BUTTON_PRIMARY);
        padMotion(pad, MotionEvent.ACTION_HOVER_EXIT, finger, 0, 0, 0);
        padMotion(pad, MotionEvent.ACTION_HOVER_ENTER, finger, 0, 0, 0);
        padMotion(pad, MotionEvent.ACTION_HOVER_MOVE, finger, 32, 0, 0);
        padMotion(pad, MotionEvent.ACTION_MOVE, finger, 24, 0, 0);
        padMotion(pad, MotionEvent.ACTION_BUTTON_RELEASE, finger, 0, 0, 0, MotionEvent.BUTTON_PRIMARY);
        assertEquals(56, mouseX);
        assertEquals(Arrays.asList(1, 1, 1, 0), buttons);
    }

    @Test public void mouseSourceClickpadDownIsAPressEvenWithFingerToolAndNoMask() {
        int mouse = InputDevice.SOURCE_MOUSE, finger = MotionEvent.TOOL_TYPE_FINGER;
        padMotion(mouse, MotionEvent.ACTION_DOWN, finger, 0, 0, 0);
        padMotion(InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, finger, 50, 0, 0);
        padMotion(mouse, MotionEvent.ACTION_UP, finger, 0, 0, 0);
        assertEquals(Arrays.asList(1, 1, 0), buttons);
        assertEquals(50, mouseX);
    }

    private void finger(int action, long elapsedMs, int x) {
        MotionEvent.PointerProperties p = new MotionEvent.PointerProperties();
        p.id = 3;
        p.toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords c = new MotionEvent.PointerCoords();
        c.x = x; c.y = 220; c.pressure = 1;
        MotionEvent e = MotionEvent.obtain(100, 100 + elapsedMs, action, 1,
                new MotionEvent.PointerProperties[]{p}, new MotionEvent.PointerCoords[]{c},
                0, 0, 1, 1, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        try { assertTrue(game.handleMotionEvent(game.streamContainer, e)); }
        finally { e.recycle(); }
    }

    @Test public void directHoldThenDragUsesLeftFromOriginalPointAndReleasesAtLift() {
        game.prefConfig.enableVspLocalHwCursor = true;
        showMouse(true);
        View fallback = ((ViewGroup) root.getChildAt(1)).getChildAt(0);
        game.prefConfig.trackpadDragDropThreshold = 250;
        finger(MotionEvent.ACTION_DOWN, 0, 320);
        finger(MotionEvent.ACTION_MOVE, 310, 640);
        assertEquals(View.GONE, fallback.getVisibility());
        finger(MotionEvent.ACTION_MOVE, 350, 800);
        finger(MotionEvent.ACTION_UP, 380, 960);
        assertEquals(Arrays.asList(VibeProtocolConstants.TOUCH_PHASE_DOWN,
                VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL), touchPhases);
        assertEquals(Arrays.asList(1, 1, 1, 0), buttons);
        assertEquals(Arrays.asList(16384, 32768, 40959, 49151), absolutePositions);
        assertEquals(0, game.vibeSessionCoordinator.getLastButtonFlags());
        assertFalse(game.inputDrainCoordinator.hasActiveNativeTouchOrPen());
    }

    @Test public void directScrollAndStationaryLongPressStayNative() {
        finger(MotionEvent.ACTION_DOWN, 0, 120);
        finger(MotionEvent.ACTION_MOVE, 30, 200);
        finger(MotionEvent.ACTION_MOVE, 700, 440);
        finger(MotionEvent.ACTION_UP, 740, 480);
        finger(MotionEvent.ACTION_DOWN, 0, 500);
        finger(MotionEvent.ACTION_MOVE, 800, 501);
        finger(MotionEvent.ACTION_UP, 900, 501);
        assertTrue(buttons.isEmpty());
        assertEquals(7, touchPhases.size());
        assertFalse(touchPhases.contains(VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL));
    }

    @Test public void directDragCancelAndFocusLossReleaseOnce() {
        for (boolean lostFocus : new boolean[]{false, true}) {
            buttons.clear();
            finger(MotionEvent.ACTION_DOWN, 0, 120);
            finger(MotionEvent.ACTION_MOVE, 450, 310);
            assertEquals(1, game.vibeSessionCoordinator.getLastButtonFlags());
            if (lostFocus) game.drainAllActiveInputs(true);
            finger(MotionEvent.ACTION_CANCEL, 460, 0);
            assertEquals(Arrays.asList(1, 1, 0), buttons);
            assertEquals(0, game.vibeSessionCoordinator.getLastButtonFlags());
        }
    }

    @Test public void reconnectedTransportDoesNotInheritHeldLeftButton() {
        finger(MotionEvent.ACTION_DOWN, 0, 110);
        finger(MotionEvent.ACTION_MOVE, 410, 380);
        assertEquals(1, game.vibeSessionCoordinator.getLastButtonFlags());
        game.vibeSessionCoordinator.bindActiveTransportHandle(4060L, null);
        game.mouseMove(1, 0);
        assertEquals(0, (int) buttons.get(buttons.size() - 1));
    }

    @Test public void failedTouchCancellationDoesNotAlsoStartMouseDrag() {
        finger(MotionEvent.ACTION_DOWN, 0, 110);
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest((handle, track, seq, ts, count, data) -> {
            int phase = VibeTouchPacketEncoder.readIntLe(data, VibeTouchPacketEncoder.contactOffset(0) + 8);
            if (phase == VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL) return -1;
            touchPhases.add(phase);
            return 0;
        });
        finger(MotionEvent.ACTION_MOVE, 410, 380);
        finger(MotionEvent.ACTION_UP, 530, 440);
        assertTrue(buttons.isEmpty());
        assertEquals(Arrays.asList(VibeProtocolConstants.TOUCH_PHASE_DOWN, VibeProtocolConstants.TOUCH_PHASE_MOVE,
                VibeProtocolConstants.TOUCH_PHASE_UP), touchPhases);
    }

    @Test public void mouseToolClickpadDownIsImmediateAndDeviceRemovalReleases() {
        int pad=InputDevice.SOURCE_TOUCHPAD, mouse=MotionEvent.TOOL_TYPE_MOUSE;
        padMotion(pad,MotionEvent.ACTION_DOWN,mouse,0,0,0);
        assertEquals(Arrays.asList(1),buttons);
        game.touchPointerController.onInputDeviceRemoved(0);
        assertEquals(Arrays.asList(1,0),buttons);
        padMotion(pad,MotionEvent.ACTION_UP,mouse,0,0,0);
        assertEquals(Arrays.asList(1,0),buttons);
    }

    @Test public void externalPadUsesActionButtonWhenAndroidReportsMouseSource() {
        var capture = new com.limelight.binding.input.capture.NullCaptureProvider();
        capture.enableCapture();
        game.inputCaptureProvider = capture;
        showMouse(false);
        for (int source : new int[]{InputDevice.SOURCE_MOUSE,InputDevice.SOURCE_MOUSE_RELATIVE}) {
            buttons.clear();
            for (int key : new int[]{MotionEvent.BUTTON_PRIMARY,MotionEvent.BUTTON_SECONDARY,MotionEvent.BUTTON_TERTIARY}) {
                padMotion(source,MotionEvent.ACTION_BUTTON_PRESS,MotionEvent.TOOL_TYPE_MOUSE,0,0,0,key);
                padMotion(source,MotionEvent.ACTION_BUTTON_RELEASE,MotionEvent.TOOL_TYPE_MOUSE,0,0,0,key);
            }
            assertEquals(Arrays.asList(1,0,2,0,4,0),buttons);
        }
    }

    @Test public void capturedTrackpadMovesWithoutTouchDownAndPreservesSubpixels() {
        game.prefConfig.enableMultiTouchScreen = game.prefConfig.showVirtualMouse = false;
        game.prefConfig.trackpadSensitivityY = 100;
        for (int i = 0; i < 4; i++)
            padMotion(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_HOVER_MOVE, MotionEvent.TOOL_TYPE_MOUSE, 0.25f, -0.5f, 0);
        assertEquals(1, mouseX);
        assertEquals(-2, mouseY);
        padMotion(InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, MotionEvent.TOOL_TYPE_FINGER, -7, 11, 0);
        assertEquals(-6, mouseX);
        assertEquals(9, mouseY);
        assertTrue(touchPhases.isEmpty());
    }

    @Test public void physicalPadClickIsNotDuplicatedAndCancelReleasesTheButton() {
        game.prefConfig.enableMultiTouchScreen = false;
        int pad = InputDevice.SOURCE_TOUCHPAD, finger = MotionEvent.TOOL_TYPE_FINGER;
        padMotion(pad, MotionEvent.ACTION_DOWN, finger, 0, 0, MotionEvent.BUTTON_PRIMARY);
        padMotion(pad, MotionEvent.ACTION_BUTTON_PRESS, finger, 0, 0, MotionEvent.BUTTON_PRIMARY);
        padMotion(pad, MotionEvent.ACTION_BUTTON_RELEASE, finger, 0, 0, 0);
        padMotion(pad, MotionEvent.ACTION_UP, finger, 0, 0, 0);
        padMotion(pad, MotionEvent.ACTION_BUTTON_PRESS, finger, 0, 0, MotionEvent.BUTTON_SECONDARY);
        padMotion(pad, MotionEvent.ACTION_CANCEL, finger, 0, 0, 0);
        assertEquals(Arrays.asList(1, 0, 2, 0), buttons);
        assertTrue(touchPhases.isEmpty());
    }

    private void twoFingerPad(int action, int state, float dx) {
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[2];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[2];
        for (int i=0;i<2;i++) {
            props[i] = new MotionEvent.PointerProperties();
            props[i].id = i;
            props[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].x = 200 + i*40;
            coords[i].y = 250;
        }
        coords[0].setAxisValue(MotionEvent.AXIS_RELATIVE_X,dx);
        MotionEvent e = MotionEvent.obtain(100L,120L,action,2,props,coords,0,state,
                1,1,0,0,InputDevice.SOURCE_TOUCHPAD,0);
        try { assertTrue(game.handleMotionEvent(game.streamContainer,e)); }
        finally { e.recycle(); }
    }

    @Test public void thumbPressAndSecondFingerCanDragWhileUnpressedTwoFingerTapIsRightClick() {
        int pad = InputDevice.SOURCE_TOUCHPAD;
        int second = 1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT;
        dispatch(pad,MotionEvent.ACTION_DOWN,200);
        twoFingerPad(MotionEvent.ACTION_POINTER_DOWN | second,0,0);
        twoFingerPad(MotionEvent.ACTION_BUTTON_PRESS,MotionEvent.BUTTON_PRIMARY,0);
        twoFingerPad(MotionEvent.ACTION_MOVE,MotionEvent.BUTTON_PRIMARY,25);
        twoFingerPad(MotionEvent.ACTION_BUTTON_RELEASE,0,0);
        twoFingerPad(MotionEvent.ACTION_POINTER_UP | second,0,0);
        dispatch(pad,MotionEvent.ACTION_UP,200);
        assertEquals(Arrays.asList(1,1,0),buttons);
        assertEquals(25,mouseX);
        assertEquals(0,wheel);
        buttons.clear();
        dispatch(pad,MotionEvent.ACTION_DOWN,200);
        twoFingerPad(MotionEvent.ACTION_POINTER_DOWN | second,0,0);
        twoFingerPad(MotionEvent.ACTION_POINTER_UP | second,0,0);
        dispatch(pad,MotionEvent.ACTION_UP,200);
        assertEquals(Arrays.asList(2,0),buttons);
    }

    @Test public void changingEventSourceDoesNotDropOrRepeatPhysicalClicks() {
        showMouse(false);
        int pad=InputDevice.SOURCE_TOUCHPAD, mouse=InputDevice.SOURCE_MOUSE;
        int primary=MotionEvent.BUTTON_PRIMARY;
        for (int i=0;i<500;i++) {
            padMotion(pad,MotionEvent.ACTION_DOWN,MotionEvent.TOOL_TYPE_FINGER,0,0,0);
            padMotion(mouse,MotionEvent.ACTION_BUTTON_PRESS,MotionEvent.TOOL_TYPE_MOUSE,0,0,0,primary);
            padMotion(pad,MotionEvent.ACTION_BUTTON_PRESS,MotionEvent.TOOL_TYPE_FINGER,0,0,primary);
            padMotion(InputDevice.SOURCE_MOUSE_RELATIVE,MotionEvent.ACTION_BUTTON_RELEASE,
                    MotionEvent.TOOL_TYPE_MOUSE,0,0,primary,primary);
            padMotion(pad,MotionEvent.ACTION_UP,MotionEvent.TOOL_TYPE_FINGER,0,0,0);
        }
        assertEquals(1000,buttons.size());
        for (int i=0;i<buttons.size();i++) assertEquals((i+1)%2,buttons.get(i).intValue());
        assertEquals(0,game.vibeSessionCoordinator.getLastButtonFlags());
        assertTrue(touchPhases.isEmpty());
    }

    @Test public void scrollDuringFingerContactDoesNotLeaveATapBehind() {
        dispatch(InputDevice.SOURCE_TOUCHPAD,MotionEvent.ACTION_DOWN,200);
        dispatch(InputDevice.SOURCE_TOUCHPAD,MotionEvent.ACTION_SCROLL,200);
        dispatch(InputDevice.SOURCE_TOUCHPAD,MotionEvent.ACTION_UP,200);
        assertTrue(buttons.isEmpty());
    }

    private KeyEvent physicalKey(int id, int action, int repeat, int flags) {
        return new KeyEvent(100, 110, action, KeyEvent.KEYCODE_A, repeat, 0, id, 30,
                flags, InputDevice.SOURCE_KEYBOARD);
    }

    @Test public void recordedKeyReleasesEvenWhenAndroidCancelsWithDifferentFlags() {
        game.prefConfig.ignoreSynthEvents = true;
        game.keyboardInputController.handleKeyDown(physicalKey(14, KeyEvent.ACTION_DOWN, 0, 0));
        game.keyboardInputController.handleKeyDown(physicalKey(14, KeyEvent.ACTION_DOWN, 1, 0));
        game.keyboardInputController.handleKeyUp(physicalKey(-1, KeyEvent.ACTION_UP, 0,
                KeyEvent.FLAG_CANCELED | KeyEvent.FLAG_VIRTUAL_HARD_KEY));
        game.keyboardInputController.handleKeyUp(physicalKey(14, KeyEvent.ACTION_UP, 0, 0));
        assertEquals(Arrays.asList(65, -65), keys);
    }

    @Test public void unplugReleasesOnlyKeysFromTheRemovedKeyboard() {
        game.keyboardInputController.handleKeyDown(physicalKey(14, KeyEvent.ACTION_DOWN, 0, 0));
        game.keyboardInputController.onInputDeviceRemoved(15);
        assertEquals(Arrays.asList(65), keys);
        game.keyboardInputController.onInputDeviceRemoved(14);
        game.keyboardInputController.onInputDeviceRemoved(14);
        assertEquals(Arrays.asList(65, -65), keys);
    }

    @Test public void vspSingleFingerScrollSendsLatestPositionWithoutReplayingOldMoves() {
        game.prefConfig.enableMultiTouchScreen = true;
        game.prefConfig.enableTouchSensitivity = false;
        game.touchPointerController.initMouseMode();
        List<Long> timestamps = new ArrayList<>();
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest((h, track, seq, time, count, payload) -> {
            touchPhases.add(VibeTouchPacketEncoder.readIntLe(payload, VibeTouchPacketEncoder.contactOffset(0)+8));
            timestamps.add(time);
            return 0;
        });
        dispatch(InputDevice.SOURCE_TOUCHSCREEN, MotionEvent.ACTION_DOWN, 50);
        MotionEvent.PointerProperties p = new MotionEvent.PointerProperties();
        p.id = 0; p.toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords point = new MotionEvent.PointerCoords();
        point.x = 50; point.y = 250; point.pressure = 1;
        MotionEvent event = MotionEvent.obtain(100, 124, MotionEvent.ACTION_MOVE, 1,
                new MotionEvent.PointerProperties[]{p}, new MotionEvent.PointerCoords[]{point},
                0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        try {
            for (int i = 1; i <= 12; ++i) {
                point.y = 250 + i*20;
                event.addBatch(124 + i*2, new MotionEvent.PointerCoords[]{point}, 0);
            }
            assertEquals(12, event.getHistorySize());
            assertTrue(game.handleMotionEvent(game.streamContainer, event));
            assertEquals(Long.valueOf(148000), timestamps.get(1));
        } finally { event.recycle(); }
        dispatch(InputDevice.SOURCE_TOUCHSCREEN, MotionEvent.ACTION_UP, 50);
        assertEquals(Arrays.asList(VibeProtocolConstants.TOUCH_PHASE_DOWN, VibeProtocolConstants.TOUCH_PHASE_MOVE,
                VibeProtocolConstants.TOUCH_PHASE_UP), touchPhases);
    }

    @Test public void qualityWarningsAreIndependentOfHudAndRespectCurrentSessionAndVisibility() {
        game.notificationOverlayView = new android.widget.TextView(root.getContext());
        root.addView(game.notificationOverlayView);
        game.prefConfig.disableWarnings = false;
        game.prefConfig.enablePerfOverlay = false;
        game.onStreamQuality(3020L, 2);
        assertEquals(View.VISIBLE, game.notificationOverlayView.getVisibility());
        assertEquals(root.getResources().getString(R.string.vibe_warn_delivery), game.notificationOverlayView.getText().toString());
        game.onStreamQuality(101L, 0);
        assertEquals(View.VISIBLE, game.notificationOverlayView.getVisibility());
        game.onStreamQuality(3020L, 0);
        assertEquals(View.GONE, game.notificationOverlayView.getVisibility());
        game.prefConfig.disableWarnings = true;
        game.onStreamQuality(3020L, 1);
        assertEquals(View.GONE, game.notificationOverlayView.getVisibility());
        game.prefConfig.disableWarnings = false;
        game.isHidingOverlays = true;
        game.onStreamQuality(3020L, 1);
        assertEquals(View.GONE, game.notificationOverlayView.getVisibility());
        game.isHidingOverlays = false;
        game.onStreamQuality(3020L, 3);
        assertEquals(root.getResources().getString(R.string.vibe_warn_decoder), game.notificationOverlayView.getText().toString());
        game.overlaySidebarHelper.hideQualityHint();
        assertEquals(View.GONE, game.requestedNotificationOverlayVisibility);
    }

    @Test public void lateHostCursorReplacesTheFallbackAndStaysLiveAcrossTouchpadTakeover() {
        game.prefConfig.enableVspLocalHwCursor = true;
        LinearLayout keys = showMouse(false);
        GameVirtualMouse mouse = (GameVirtualMouse) root.getChildAt(1);
        View fallback = mouse.getChildAt(0);
        assertEquals(View.VISIBLE, fallback.getVisibility());
        game.vibeSessionCoordinator.attachOverlayToRoot(root);
        var live = game.vibeSessionCoordinator.getLocalCursorOverlay();
        assertNotNull(live);
        game.touchPointerController.refreshVirtualMouse();
        assertNull("fallback must no longer render", fallback.getParent());
        assertSame(keys, mouse.getChildAt(0));
        float x = live.getX() + live.getHotspotX();
        live.updatePointerPosition(240,190);
        for (int kind : new int[] {2, 3, 5, 6, 7, 8, 9}) {
            game.vibeSessionCoordinator.applyWireCursorShape(0,kind,true,kind,72,72,36,36,null);
            assertEquals(kind, live.getCurrentCursorKind());
            assertEquals(x, live.getX() + live.getHotspotX(), .51f);
        }
        padMotion(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_HOVER_MOVE, MotionEvent.TOOL_TYPE_MOUSE, 3, 4, 0);
        assertEquals(240, live.getX() + live.getHotspotX(), .51f);
        game.vibeSessionCoordinator.applyWireCursorShape(0,7,true,7,72,72,36,36,null);
        assertEquals(7, live.getCurrentCursorKind());
        key(keys.getChildAt(0), MotionEvent.ACTION_DOWN, 10, 10);
        key(keys.getChildAt(0), MotionEvent.ACTION_MOVE, 110, 10);
        key(keys.getChildAt(0), MotionEvent.ACTION_UP, 110, 10);
        assertEquals(340, live.getX() + live.getHotspotX(), .51f);
        game.vibeSessionCoordinator.setLocalCursorOverlayEnabled(false);
        game.touchPointerController.refreshVirtualMouse();
        assertEquals(View.GONE, live.getVisibility());
        assertNull(fallback.getParent());
        game.vibeSessionCoordinator.setLocalCursorOverlayEnabled(true);
        assertEquals(View.VISIBLE, live.getVisibility());
        assertEquals(7, live.getCurrentCursorKind());
    }

    @Test public void hostCompositedVideoNeverGetsASecondPointerWhileWaitingForOverlay() {
        game.prefConfig.enableVspLocalHwCursor = false;
        var row = showMouse(false);
        View fallback = ((ViewGroup) row.getParent()).getChildAt(0);
        assertEquals(View.GONE, fallback.getVisibility());
        padMotion(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_HOVER_MOVE, MotionEvent.TOOL_TYPE_MOUSE, 3, 4, 0);
        key(row.getChildAt(0), MotionEvent.ACTION_DOWN, 10, 10);
        key(row.getChildAt(0), MotionEvent.ACTION_UP, 10, 10);
        assertEquals(View.GONE, fallback.getVisibility());
        assertEquals(View.VISIBLE, row.getVisibility());
    }

    @Test public void touchpadDoesNotLeaveAnIndependentArrowAboveTheSession() {
        var row = showMouse(false);
        View fallback = ((ViewGroup) row.getParent()).getChildAt(0);
        padMotion(InputDevice.SOURCE_TOUCHPAD, MotionEvent.ACTION_HOVER_MOVE, MotionEvent.TOOL_TYPE_MOUSE, 3, 4, 0);
        assertEquals(View.GONE, fallback.getVisibility());
        key(row.getChildAt(0), MotionEvent.ACTION_DOWN, 10, 10);
        key(row.getChildAt(0), MotionEvent.ACTION_UP, 10, 10);
        assertEquals(View.VISIBLE, fallback.getVisibility());
    }

    @Test public void retiredTransportNeverOverwritesTheReplacementCursor() throws Exception {
        var renderer = game.cursorRenderer;
        game.prefConfig.enableVspLocalHwCursor = true;
        game.vibeSessionCoordinator.attachOverlayToRoot(root);
        var live = game.vibeSessionCoordinator.getLocalCursorOverlay();
        live.applyWireCursorShapeMessage(0,6,true,6,72,72,36,36,null);
        org.robolectric.util.ReflectionHelpers.setField(renderer, "handle", 3020L);
        org.robolectric.util.ReflectionHelpers.setField(renderer, "overlay", live);
        org.robolectric.util.ReflectionHelpers.setField(renderer, "scheduled", true);
        java.util.ArrayDeque<Object> queue = org.robolectric.util.ReflectionHelpers.getField(renderer, "updates");
        var constructor = Class.forName("com.limelight.GameCursorRenderer$Update")
                .getDeclaredConstructor(int[].class, byte[].class);
        constructor.setAccessible(true);
        queue.add(constructor.newInstance(new int[]{0,1,1,0,0,32,32,1,0,1,1},new byte[0]));
        game.vibeSessionCoordinator.bindActiveTransportHandle(3021L, null);
        org.robolectric.util.ReflectionHelpers.callInstanceMethod(renderer, "drain");
        assertEquals(6, live.getCurrentCursorKind());
        assertTrue(queue.isEmpty());
        assertFalse((Boolean) org.robolectric.util.ReflectionHelpers.getField(renderer, "scheduled"));
        renderer.close();
    }
}
