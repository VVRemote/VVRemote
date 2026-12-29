package com.limelight.binding.input.virtual_controller;

import android.content.Context;
import android.graphics.Canvas;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardController;
import com.limelight.binding.input.virtual_controller.keyboard.keyBoardVirtualControllerElement;

import org.json.JSONObject;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.util.Arrays;
import java.util.Collections;

import static org.junit.Assert.*;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.when;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class VirtualControlEditingTest {
    private final VirtualController pad = mock(VirtualController.class);
    private final KeyBoardController keyboard = mock(KeyBoardController.class);
    private PadButton button;
    private Key key;

    private static final class PadButton extends VirtualControllerElement {
        int touches;
        PadButton(VirtualController pad, Context context) { super(pad, context, EID_A); }
        @Override protected void onElementDraw(Canvas canvas) {}
        @Override public boolean onElementTouchEvent(MotionEvent event) { touches++; return true; }
        int color() { return getDefaultColor(); }
        int pressed() { return pressedColor; }
    }

    private static final class Key extends keyBoardVirtualControllerElement {
        int touches;
        Key(KeyBoardController keyboard, Context context) { super(keyboard, context, "key_65"); }
        @Override protected void onElementDraw(Canvas canvas) {}
        @Override public boolean onElementTouchEvent(MotionEvent event) { touches++; return true; }
        int color() { return getDefaultColor(); }
        int pressed() { return pressedColor; }
    }

    @Before public void createControls() {
        Context context = ApplicationProvider.getApplicationContext();
        button = new PadButton(pad, context);
        key = new Key(keyboard, context);
        when(keyboard.getElements()).thenReturn(Collections.singletonList(key));
        when(pad.getControllerMode()).thenReturn(VirtualController.ControllerMode.Active);
        when(keyboard.getControllerMode()).thenReturn(KeyBoardController.ControllerMode.Active);
        place(button, 20, 30, 100, 80);
        place(key, 20, 30, 100, 80);
    }

    private static void place(View view, int left, int top, int width, int height) {
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(width, height);
        params.setMargins(left, top, 0, 0);
        view.setLayoutParams(params);
        view.layout(left, top, left + width, top + height);
    }

    private static FrameLayout.LayoutParams params(View view) {
        return (FrameLayout.LayoutParams) view.getLayoutParams();
    }

    private static void touch(View view, int action, float x, float y) {
        MotionEvent event = MotionEvent.obtain(0, 1, action, x, y, 0);
        try {
            assertTrue(view.onTouchEvent(event));
        } finally {
            event.recycle();
        }
    }

    @Test public void activeTouchesGoToTheirOwnControlAndIgnoreSecondaryPointers() {
        MotionEvent.PointerProperties first = new MotionEvent.PointerProperties();
        first.id = 0;
        MotionEvent.PointerProperties second = new MotionEvent.PointerProperties();
        second.id = 1;
        MotionEvent next = MotionEvent.obtain(0, 2,
                MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2,
                new MotionEvent.PointerProperties[]{first, second},
                new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords(), new MotionEvent.PointerCoords()},
                0, 0, 1, 1, 0, 0, 0, 0);
        try {
            for (View control : new View[]{button, key}) {
                touch(control, MotionEvent.ACTION_DOWN, 10, 10);
                assertTrue(control.onTouchEvent(next));
                touch(control, MotionEvent.ACTION_CANCEL, 10, 10);
            }
        } finally {
            next.recycle();
        }
        assertEquals(2, button.touches);
        assertEquals(2, key.touches);
    }

    @Test public void movingUsesLocalOffsetAndCannotCrossTopOrLeft() {
        when(pad.getControllerMode()).thenReturn(VirtualController.ControllerMode.MoveButtons);
        when(keyboard.getControllerMode()).thenReturn(KeyBoardController.ControllerMode.MoveButtons);
        for (View control : new View[]{button, key}) {
            touch(control, MotionEvent.ACTION_DOWN, 10, 10);
            touch(control, MotionEvent.ACTION_MOVE, 40, 25);
            assertEquals(50, params(control).leftMargin);
            assertEquals(45, params(control).topMargin);
            touch(control, MotionEvent.ACTION_MOVE, -40, -60);
            assertEquals(0, params(control).leftMargin);
            assertEquals(0, params(control).topMargin);
            touch(control, MotionEvent.ACTION_UP, 10, 10);
            touch(control, MotionEvent.ACTION_MOVE, 30, 30);
            assertEquals(0, params(control).leftMargin);
        }
        assertEquals(0, button.touches);
        assertEquals(0, key.touches);
    }

    @Test public void resizeStartsAtOriginalDimensionsAndCancelEndsTheDrag() {
        when(pad.getControllerMode()).thenReturn(VirtualController.ControllerMode.ResizeButtons);
        when(keyboard.getControllerMode()).thenReturn(KeyBoardController.ControllerMode.ResizeButtons);
        for (View control : new View[]{button, key}) {
            touch(control, MotionEvent.ACTION_DOWN, 10, 10);
            touch(control, MotionEvent.ACTION_MOVE, 30, 20);
            assertEquals(120, params(control).width);
            assertEquals(90, params(control).height);
            touch(control, MotionEvent.ACTION_MOVE, -100, -100);
            assertEquals(20, params(control).width);
            assertEquals(20, params(control).height);
            touch(control, MotionEvent.ACTION_CANCEL, 0, 0);
            touch(control, MotionEvent.ACTION_MOVE, 90, 90);
            assertEquals(20, params(control).height);
        }
    }

    @Test public void keyboardSnapsWhileMovingButMatchesSizeOnlyAtTheEnd() {
        Key other = new Key(keyboard, key.getContext());
        place(other, 200, 100, 80, 60);
        when(keyboard.getElements()).thenReturn(Arrays.asList(key, other));
        when(keyboard.getControllerMode()).thenReturn(KeyBoardController.ControllerMode.MoveButtons);
        touch(key, MotionEvent.ACTION_DOWN, 10, 10);
        touch(key, MotionEvent.ACTION_MOVE, 194, 83);
        assertEquals(200, params(key).leftMargin);
        assertEquals(100, params(key).topMargin);
        assertEquals(100, params(key).width);
        assertEquals(80, params(key).height);
        touch(key, MotionEvent.ACTION_UP, 194, 83);
        assertEquals(80, params(key).width);
        assertEquals(60, params(key).height);
    }

    @Test public void savedLayoutsKeepKeyboardHidingSeparateFromEnabling() throws Exception {
        when(pad.getControllerMode()).thenReturn(VirtualController.ControllerMode.DisableEnableButtons);
        when(keyboard.getControllerMode()).thenReturn(KeyBoardController.ControllerMode.DisableEnableButtons);
        touch(button, MotionEvent.ACTION_DOWN, 0, 0);
        touch(key, MotionEvent.ACTION_DOWN, 0, 0);
        assertFalse(button.enabled);
        assertFalse(key.enabled);
        JSONObject saved = button.getConfiguration();
        assertFalse(saved.has("HIDDEN"));
        assertFalse(saved.getBoolean("ENABLED"));
        assertEquals(20, saved.getInt("LEFT"));
        assertEquals(30, saved.getInt("TOP"));
        assertEquals(100, saved.getInt("WIDTH"));
        assertEquals(80, saved.getInt("HEIGHT"));
        button.loadConfiguration(saved);
        assertEquals(View.GONE, button.getVisibility());
        key.hidden = true;
        JSONObject hidden = key.getConfiguration();
        assertTrue(hidden.getBoolean("HIDDEN"));
        key.loadConfiguration(hidden);
        assertEquals(View.GONE, key.getVisibility());
        key.loadConfiguration(saved);
        assertFalse(key.hidden);
        assertEquals(View.VISIBLE, key.getVisibility());
        when(keyboard.getControllerMode()).thenReturn(KeyBoardController.ControllerMode.Active);
        key.loadConfiguration(saved);
        assertEquals(View.GONE, key.getVisibility());
    }

    @Test public void opacityPreservesEachControllersPressedColor() {
        assertEquals(0xf07272ed, button.pressed());
        assertEquals(0xa3dcdcde, key.pressed());
        button.setOpacity(40);
        key.setOpacity(40);
        assertEquals(0x667272ed, button.pressed());
        assertEquals(0x66dcdcde, key.pressed());
        assertEquals(0x66888888, button.color());
        assertEquals(button.color(), key.color());
    }
}
