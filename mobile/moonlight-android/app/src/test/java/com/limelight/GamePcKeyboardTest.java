package com.limelight;

import android.app.Activity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.CheckBox;
import android.widget.FrameLayout;
import android.widget.TextView;

import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardLayoutController;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
public class GamePcKeyboardTest {
    private final List<Integer> edges = new ArrayList<>();
    private Game game;
    private FrameLayout root;
    private KeyBoardLayoutController keyboard;
    private CheckBox combo;

    @Before public void openKeyboard() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        root = new FrameLayout(activity);
        activity.setContentView(root);
        game = Robolectric.buildActivity(Game.class).get();
        game.rootView = root;
        game.prefConfig = PreferenceConfiguration.readPreferences(activity);
        game.prefConfig.ignoreSynthEvents = true;
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);
        game.vibeSessionCoordinator = new VibeSessionCoordinator(activity, game.prefConfig, 1280, 720);
        game.vibeSessionCoordinator.bindActiveTransportHandle(3020L, null);
        game.connected = true;
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(
                (handle, track, seq, x, y, flags, v, h, btn, edge, down, gen, code) -> {
                    if (edge) edges.add(down ? code : -code);
                    return 0;
                });
        keyboard = new KeyBoardLayoutController(root, activity, game.prefConfig, game);
        game.keyBoardLayoutController = keyboard;
        keyboard.show();
        combo = (CheckBox) findLabel(root, R.string.keyboard_combo);
    }

    @After public void releaseStream() {
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(null);
        if (game != null && game.vibeSessionCoordinator != null) game.vibeSessionCoordinator.destroy();
    }

    private static TextView findLabel(View v, int string) {
        if (v instanceof TextView && ((TextView) v).getText().toString().equals(v.getResources().getString(string)))
            return (TextView) v;
        if (v instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) v;
            for (int i = 0; i < group.getChildCount(); ++i) {
                TextView label = findLabel(group.getChildAt(i), string);
                if (label != null) return label;
            }
        }
        return null;
    }

    private View key(int code) { return root.findViewWithTag(String.valueOf(code)); }
    private void touch(int code, int action) {
        MotionEvent event = MotionEvent.obtain(20L, 100L, action, 10, 10, 0);
        try { assertTrue(key(code).dispatchTouchEvent(event)); }
        finally { event.recycle(); }
    }

    @Test public void all104KeysRoundTripDistinctWireEventsIncludingExtendedKeys() {
        HashSet<Integer> codes = new HashSet<>();
        for (int k = 1; k <= KeyEvent.getMaxKeyCode(); ++k) {
            View view = key(k);
            if (view == null) continue;
            edges.clear();
            view.performClick();
            assertEquals("missing key " + KeyEvent.keyCodeToString(k), 2, edges.size());
            assertEquals(-edges.get(0), (int) edges.get(1));
            assertTrue("duplicate wire key " + KeyEvent.keyCodeToString(k), codes.add(edges.get(0)));
        }
        assertEquals(104, codes.size());
        assertTrue(codes.containsAll(Arrays.asList(0x0d, 0x10d, 0x213, 0x12c, 0x70, 0x7b, 0x6f | 0x100)));
    }

    @Test public void sequentialChordIsOneShotAndReleasesInReverseOrder() {
        combo.performClick();
        key(KeyEvent.KEYCODE_CTRL_LEFT).performClick();
        key(KeyEvent.KEYCODE_SHIFT_LEFT).performClick();
        assertTrue(edges.isEmpty());
        assertTrue(key(KeyEvent.KEYCODE_CTRL_LEFT).isSelected());
        touch(KeyEvent.KEYCODE_ESCAPE, MotionEvent.ACTION_DOWN);
        touch(KeyEvent.KEYCODE_ESCAPE, MotionEvent.ACTION_UP);
        assertEquals(Arrays.asList(0xa2, 0xa0, 0x1b, -0x1b, -0xa0, -0xa2), edges);
        assertFalse(key(KeyEvent.KEYCODE_CTRL_LEFT).isSelected());
        assertTrue(combo.isChecked());
        edges.clear();
        key(KeyEvent.KEYCODE_C).performClick();
        assertEquals(Arrays.asList(0x43, -0x43), edges);
    }

    @Test public void cancelAndSwapToSystemNeverLeaveWindowsOrAltDown() {
        combo.performClick();
        key(KeyEvent.KEYCODE_META_LEFT).performClick();
        key(KeyEvent.KEYCODE_META_LEFT).performClick();
        assertTrue(edges.isEmpty());
        key(KeyEvent.KEYCODE_ALT_LEFT).performClick();
        touch(KeyEvent.KEYCODE_TAB, MotionEvent.ACTION_DOWN);
        findLabel(root, R.string.keyboard_system).performClick();
        assertEquals(Arrays.asList(0xa4, 9, -9, -0xa4), edges);
        assertFalse(keyboard.shown);
        assertTrue(keyboard.isSystemKeyboardOpen());
        findLabel(root, R.string.keyboard_full).performClick();
        assertTrue(keyboard.shown);
        assertFalse(keyboard.isSystemKeyboardOpen());
        edges.clear();
        key(KeyEvent.KEYCODE_META_LEFT).performClick();
        keyboard.hide();
        keyboard.showPreferred();
        assertTrue(keyboard.shown);
        assertTrue(edges.isEmpty());
        assertFalse(keyboard.isModifierKeyPressed(KeyEvent.KEYCODE_META_LEFT));
    }

    @Test public void specialLayoutIsAnExclusiveTabAndClearsHeldKeys() {
        touch(KeyEvent.KEYCODE_ALT_LEFT, MotionEvent.ACTION_DOWN);
        findLabel(root, R.string.keyboard_special).performClick();
        assertEquals(Arrays.asList(0xa4, -0xa4), edges);
        assertTrue(keyboard.isSpecialOpen());
        assertNotNull(game.virtualController);
        assertTrue(game.prefConfig.onscreenController);
        assertFalse(keyboard.isSystemKeyboardOpen());
        assertFalse(keyboard.isFullOpen());
        assertTrue(findLabel(root,R.string.keyboard_layout_import).isShown());
        keyboard.hide();
        keyboard.showPreferred();
        assertTrue(keyboard.isSpecialOpen());
        findLabel(root,R.string.keyboard_full).performClick();
        assertFalse(keyboard.isSpecialOpen());
        assertFalse(game.prefConfig.onscreenController);
        assertTrue(keyboard.isFullOpen());
    }

    @Test public void keypadAndNormalMultitouchSupportIndependentPressAndRelease() {
        assertFalse(combo.isChecked());
        touch(KeyEvent.KEYCODE_CTRL_LEFT, MotionEvent.ACTION_DOWN);
        touch(KeyEvent.KEYCODE_C, MotionEvent.ACTION_DOWN);
        touch(KeyEvent.KEYCODE_C, MotionEvent.ACTION_CANCEL);
        touch(KeyEvent.KEYCODE_CTRL_LEFT, MotionEvent.ACTION_UP);
        assertEquals(Arrays.asList(0xa2, 0x43, -0x43, -0xa2), edges);
        edges.clear();
        combo.performClick();
        key(KeyEvent.KEYCODE_CTRL_LEFT).performClick();
        findLabel(root, R.string.keyboard_numpad).performClick();
        key(KeyEvent.KEYCODE_NUMPAD_ENTER).performClick();
        assertEquals(Arrays.asList(0xa2, 0x10d, -0x10d, -0xa2), edges);
        findLabel(root, R.string.keyboard_main).performClick();
        assertFalse(keyboard.isModifierKeyPressed(KeyEvent.KEYCODE_CTRL_LEFT));
    }

    @Test public void physicalEscapeAndScancode1RemappedBackForwardVkEscapeWithoutExitingStream() {
        edges.clear();
        game.grabbedInput = true;
        KeyEvent stdEscDown = new KeyEvent(10L, 10L, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ESCAPE, 0, 0, 7, 1);
        KeyEvent stdEscUp = new KeyEvent(10L, 20L, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ESCAPE, 0, 0, 7, 1);
        assertTrue(game.dispatchKeyEvent(stdEscDown));
        assertTrue(game.dispatchKeyEvent(stdEscUp));
        assertFalse(game.explicitExitRequested);
        assertEquals(Arrays.asList(0x1b, -0x1b), edges);

        edges.clear();
        // Tablet ROMs (HyperOS / OneUI / HarmonyOS) often map physical Esc (scanCode=1) to KEYCODE_BACK:
        KeyEvent romEscDown = new KeyEvent(30L, 30L, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, 0, 7, 1);
        KeyEvent romEscUp = new KeyEvent(30L, 40L, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK, 0, 0, 7, 1);
        assertTrue(game.dispatchKeyEvent(romEscDown));
        assertTrue(game.dispatchKeyEvent(romEscUp));
        assertFalse(game.explicitExitRequested);
        assertEquals(Arrays.asList(0x1b, -0x1b), edges);
    }
}
