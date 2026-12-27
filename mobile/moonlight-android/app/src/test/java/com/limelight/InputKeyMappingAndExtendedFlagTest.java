package com.limelight;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.KeyboardModifierStateTracker;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.binding.input.touch.TouchContext;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardControllerConfigurationLoader;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardLayoutController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.KeyConfigHelper;
import com.limelight.utils.KeyMapper;
import com.limelight.utils.LinuxScancodeToVkTable;
import com.limelight.utils.WindowsVkConstants;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;

import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.mockito.Mockito;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.lang.reflect.Method;
import java.util.HashSet;
import java.util.Set;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

@Config(sdk = {33}, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class InputKeyMappingAndExtendedFlagTest {

    @BeforeClass
    public static void installLogSuppressor() {
        TestLogSuppressor.install();
    }

    @Before
    public void resetBridgeCapture() {
        ShadowMoonBridge.resetCapturedEvents();
    }

    @Test
    public void testNumpadEnterPrintScreenSlashPauseBreakAndNumLockOffDotMappings() {
        assertEquals((byte) 0x02, MoonBridge.SS_KBE_FLAG_EXTENDED);
        assertEquals(0x0100, VibeProtocolConstants.KEY_EDGE_EXTENDED_E0);
        assertEquals(0x010D, VibeQuicNativeBridge.packEdgeVkCode(WindowsVkConstants.VK_RETURN, true));
        assertEquals(0x000D, VibeQuicNativeBridge.packEdgeVkCode(WindowsVkConstants.VK_RETURN, false));
        assertEquals((short) 0x010D, KeyConfigHelper.parseVkKeyCode("VK_NUMPAD_ENTER"));
        assertEquals((short) 0x800D, KeyBoardControllerConfigurationLoader.normalizeWireVk((short) 0x010D));
        assertEquals(MoonBridge.SS_KBE_FLAG_EXTENDED,
                KeyBoardControllerConfigurationLoader.extendedFlagForRawOrWireVk((short) 0x010D));
        assertEquals((byte) 0,
                KeyBoardControllerConfigurationLoader.extendedFlagForRawOrWireVk((short) WindowsVkConstants.VK_RETURN));
        assertTrue(KeyBoardLayoutController.containsSpecialKeyCode(KeyEvent.KEYCODE_NUMPAD_ENTER));
        assertTrue(KeyBoardLayoutController.containsSpecialKeyCode(KeyEvent.KEYCODE_SYSRQ));

        KeyboardTranslator translator = new KeyboardTranslator(new PreferenceConfiguration());

        // 1. KEYCODE_NUMPAD_ENTER (160) & Linux KEY_KPENTER (96) -> VK_RETURN (0x0D) + EXTENDED
        KeyboardTranslator.TranslatedKey kpEnter = translator.translateDetailed(
                KeyEvent.KEYCODE_NUMPAD_ENTER, 96, 1, 0, true, false);
        assertTrue(kpEnter.isValid());
        assertEquals((short) 0x800D, kpEnter.keyMap);
        assertTrue("Numpad Enter must carry SS_KBE_FLAG_EXTENDED", kpEnter.isExtended());

        KeyboardTranslator.TranslatedKey kpEnterScancodeOnly = translator.translateDetailed(
                KeyEvent.KEYCODE_UNKNOWN, 96, 1, 0, true, false);
        assertEquals((short) 0x800D, kpEnterScancodeOnly.keyMap);
        assertTrue(kpEnterScancodeOnly.isExtended());

        // Main Enter (KEYCODE_ENTER = 66, scancode 28) -> VK_RETURN (0x0D) WITHOUT EXTENDED
        KeyboardTranslator.TranslatedKey mainEnter = translator.translateDetailed(
                KeyEvent.KEYCODE_ENTER, 28, 1, 0, true, false);
        assertEquals((short) 0x800D, mainEnter.keyMap);
        assertFalse("Main Enter must NOT carry SS_KBE_FLAG_EXTENDED", mainEnter.isExtended());

        // 2. KEYCODE_SYSRQ (120) & KEY_SYSRQ (99) -> VK_SNAPSHOT (0x2C) + EXTENDED (never 154 / 0x9A)
        KeyboardTranslator.TranslatedKey sysRq = translator.translateDetailed(
                KeyEvent.KEYCODE_SYSRQ, 99, 1, 0, true, false);
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_SNAPSHOT), sysRq.keyMap);
        assertEquals(0x2C, sysRq.keyMap & 0xFF);
        assertTrue("PrintScreen/SysRq must carry SS_KBE_FLAG_EXTENDED", sysRq.isExtended());
        assertEquals(WindowsVkConstants.VK_SNAPSHOT, LinuxScancodeToVkTable.lookupWindowsVk(99));
        assertEquals(WindowsVkConstants.VK_SNAPSHOT, KeyMapper.VK_SNAPSHOT);

        // 3. KEY_KPSLASH (98) -> VK_DIVIDE (0x6F) + EXTENDED
        KeyboardTranslator.TranslatedKey kpSlash = translator.translateDetailed(
                KeyEvent.KEYCODE_NUMPAD_DIVIDE, 98, 1, 0, true, false);
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_DIVIDE), kpSlash.keyMap);
        assertTrue(kpSlash.isExtended());

        // 4. KEY_BREAK (0x19b) -> VK_PAUSE (0x13) normally; VK_CANCEL (0x03) + EXTENDED when Ctrl held
        KeyboardTranslator.TranslatedKey pauseNormal = translator.translateDetailed(
                KeyEvent.KEYCODE_BREAK, 0x19b, 1, 0, true, false);
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_PAUSE), pauseNormal.keyMap);
        assertFalse(pauseNormal.isExtended());

        KeyboardTranslator.TranslatedKey ctrlBreak = translator.translateDetailed(
                KeyEvent.KEYCODE_BREAK, 0x19b, 1, 0, true, true);
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_CANCEL), ctrlBreak.keyMap);
        assertTrue("Ctrl+Break must map to VK_CANCEL (0x03) + SS_KBE_FLAG_EXTENDED", ctrlBreak.isExtended());

        // 5. Physical numpad KEYCODE_NUMPAD_DOT (scancode 83) with NumLock OFF -> VK_DELETE (0x2E) non-extended
        KeyboardTranslator.TranslatedKey numpadDelOff = translator.translateDetailed(
                KeyEvent.KEYCODE_NUMPAD_DOT, 83, 1, 0, false, false);
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_DELETE), numpadDelOff.keyMap);
        assertFalse("Numpad dot/Del with NumLock off (scancode 83) must NOT set E0 EXTENDED",
                numpadDelOff.isExtended());

        // Navigation Delete (scancode 111) -> VK_DELETE (0x2E) + EXTENDED
        KeyboardTranslator.TranslatedKey navDelete = translator.translateDetailed(
                KeyEvent.KEYCODE_FORWARD_DEL, 111, 1, 0, false, false);
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_DELETE), navDelete.keyMap);
        assertTrue(navDelete.isExtended());
    }

    @Test
    public void testExtendedKeyClusterDualModeBluetoothKeyboardAndNonNormalizedGuard() {
        KeyboardTranslator translator = new KeyboardTranslator(new PreferenceConfiguration());
        int[] extendedKeyCodes = new int[]{
                KeyEvent.KEYCODE_DPAD_UP,
                KeyEvent.KEYCODE_DPAD_DOWN,
                KeyEvent.KEYCODE_DPAD_LEFT,
                KeyEvent.KEYCODE_DPAD_RIGHT,
                KeyEvent.KEYCODE_INSERT,
                KeyEvent.KEYCODE_FORWARD_DEL,
                KeyEvent.KEYCODE_MOVE_HOME,
                KeyEvent.KEYCODE_MOVE_END,
                KeyEvent.KEYCODE_PAGE_UP,
                KeyEvent.KEYCODE_PAGE_DOWN,
                KeyEvent.KEYCODE_CTRL_RIGHT,
                KeyEvent.KEYCODE_ALT_RIGHT,
                KeyEvent.KEYCODE_META_LEFT,
                KeyEvent.KEYCODE_META_RIGHT,
                KeyEvent.KEYCODE_MENU,
                KeyEvent.KEYCODE_MEDIA_NEXT,
                KeyEvent.KEYCODE_VOLUME_UP
        };
        for (int kc : extendedKeyCodes) {
            KeyboardTranslator.TranslatedKey tk = translator.translateDetailed(kc, 0, 1, 0, true, false);
            assertTrue("KeyCode " + kc + " must translate", tk.isValid());
            assertTrue("KeyCode " + kc + " must set SS_KBE_FLAG_EXTENDED", tk.isExtended());
        }

        // Virtual/soft keyboards must never set SS_KBE_FLAG_NON_NORMALIZED
        assertFalse(translator.shouldSetNonNormalizedFlag(
                KeyEvent.KEYCODE_A, KeyCharacterMap.VIRTUAL_KEYBOARD, 0));
        assertFalse(translator.shouldSetNonNormalizedFlag(
                KeyEvent.KEYCODE_A, 1, KeyEvent.FLAG_SOFT_KEYBOARD));

        // Dual-mode BT mechanical keyboard (KEYBOARD_TYPE_ALPHABETIC + composite JOYSTICK/DPAD descriptor):
        // arrow keys with keyboard scancode 103..108 must NOT be hijacked as gamepad D-Pad!
        InputDevice btMechKeyboard = Mockito.mock(InputDevice.class);
        Mockito.when(btMechKeyboard.getKeyboardType()).thenReturn(InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        Mockito.when(btMechKeyboard.getSources()).thenReturn(
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_DPAD);

        KeyEvent arrowEvent = Mockito.mock(KeyEvent.class);
        Mockito.when(arrowEvent.getDevice()).thenReturn(btMechKeyboard);
        Mockito.when(arrowEvent.getKeyCode()).thenReturn(KeyEvent.KEYCODE_DPAD_UP);
        Mockito.when(arrowEvent.getScanCode()).thenReturn(103); // Linux KEY_UP
        Mockito.when(arrowEvent.getSource()).thenReturn(InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_DPAD);

        assertFalse("Dual-mode BT alphabetic keyboard arrow keys must route to KeyboardTranslator, not ControllerHandler",
                ControllerHandler.shouldHandleKeyEventAsController(arrowEvent));
    }

    @Test
    public void testGetModifierMaskingAnd8BitLeftRightModifierTracker() {
        assertEquals(KeyboardPacket.MODIFIER_SHIFT, KeyboardTranslator.getModifier((short) 0x80A0));
        assertEquals(KeyboardPacket.MODIFIER_SHIFT, KeyboardTranslator.getModifier((short) 0x80A1));
        assertEquals(KeyboardPacket.MODIFIER_SHIFT, KeyboardTranslator.getModifier((short) 0x0010));

        assertEquals(KeyboardPacket.MODIFIER_CTRL, KeyboardTranslator.getModifier((short) 0x80A2));
        assertEquals(KeyboardPacket.MODIFIER_CTRL, KeyboardTranslator.getModifier((short) 0x80A3));
        assertEquals(KeyboardPacket.MODIFIER_CTRL, KeyboardTranslator.getModifier((short) 0x8011));

        assertEquals(KeyboardPacket.MODIFIER_ALT, KeyboardTranslator.getModifier((short) 0x80A4));
        assertEquals(KeyboardPacket.MODIFIER_ALT, KeyboardTranslator.getModifier((short) 0x80A5));
        assertEquals(KeyboardPacket.MODIFIER_ALT, KeyboardTranslator.getModifier((short) 0x0012));

        assertEquals(KeyboardPacket.MODIFIER_META, KeyboardTranslator.getModifier((short) 0x805B));
        assertEquals(KeyboardPacket.MODIFIER_META, KeyboardTranslator.getModifier((short) 0x805C));

        KeyboardModifierStateTracker tracker = new KeyboardModifierStateTracker();
        tracker.updateForVk((short) 0x80A0, true); // LSHIFT down
        tracker.updateForVk((short) 0x80A1, true); // RSHIFT down
        assertEquals(KeyboardModifierStateTracker.BIT_LSHIFT | KeyboardModifierStateTracker.BIT_RSHIFT,
                tracker.get8BitMask());

        tracker.updateForVk((short) 0x80A0, false); // LSHIFT up while RSHIFT remains down
        assertTrue(tracker.isShiftHeld());
        assertEquals(KeyboardPacket.MODIFIER_SHIFT, tracker.getWireModifierFlags());
        tracker.updateForVk((short) 0x80A1, false);
        assertEquals(0, tracker.getWireModifierFlags());

        tracker.updateRightAltAsMeta(true);
        assertEquals(KeyboardPacket.MODIFIER_META, tracker.getWireModifierFlags());
        tracker.updateRightAltAsMeta(false);
        assertEquals(0, tracker.getWireModifierFlags());

        tracker.updateBackAsMeta(true);
        assertEquals(KeyboardPacket.MODIFIER_META, tracker.getWireModifierFlags());
        tracker.updateBackAsMeta(false);
        assertEquals(0, tracker.getWireModifierFlags());
    }

    @Test
    public void testVspNativeSymbolsClosedLoopInputDrain() {
        Set<String> methodNames = new HashSet<>();
        for (Method m : VibeQuicNativeBridge.class.getDeclaredMethods()) {
            methodNames.add(m.getName());
            if ("nativeSendPointerKeyAndWheel".equals(m.getName())) {
                assertEquals("nativeSendPointerKeyAndWheel must have locked 13-arg JNI signature",
                        13, m.getParameterTypes().length);
            } else if ("nativeConfirmHardwareLtrDecoded".equals(m.getName())) {
                assertEquals("nativeConfirmHardwareLtrDecoded must have locked 4-arg JNI signature",
                        4, m.getParameterTypes().length);
            }
        }
        assertFalse(methodNames.contains("nativeSendCumulativePointerAndKey"));
        assertTrue(methodNames.contains("nativeSendPointerKeyAndWheel"));
        assertTrue(methodNames.contains("nativeNotifyPathHandover"));
        assertTrue(methodNames.contains("nativeConfirmHardwareLtrDecoded"));
        assertTrue("Host x86_64 libeasytier_android_jni.so must load cleanly",
                VibeQuicNativeBridge.isNativeLoaded());
        // Exercise both 0L fast-reject AND non-zero positive clientHandle > 0L (which traverses the full 13-arg x86_64 stack frame into Rust registry lookup!)
        for (long probeHandle : new long[]{0L, 0x7FFF_0042L}) {
            assertTrue(VibeQuicNativeBridge.nativeSendPointerKeyAndWheel(
                    probeHandle,
                    0,
                    1,
                    16,
                    -8,
                    VibeProtocolConstants.POINTER_MODE_CUMULATIVE_REL,
                    120,
                    -120,
                    1,
                    true,
                    true,
                    1,
                    VibeQuicNativeBridge.packEdgeVkCode(WindowsVkConstants.VK_RETURN, true)) < 0);
            assertTrue(VibeQuicNativeBridge.sendPointerKeyAndWheel(
                    probeHandle,
                    0,
                    2,
                    32,
                    -16,
                    VibeProtocolConstants.POINTER_MODE_CUMULATIVE_REL,
                    120,
                    0,
                    0,
                    true,
                    false,
                    2,
                    VibeQuicNativeBridge.packEdgeVkCode(WindowsVkConstants.VK_RETURN, true)) < 0);
            assertTrue(VibeQuicNativeBridge.notifyPathHandover(
                    probeHandle, 4004L, 1, "10.144.144.1:47999") < 0);
            assertTrue(VibeQuicNativeBridge.confirmHardwareLtrDecoded(probeHandle, 0, 1, 42) < 0);
        }

        for (Method m : StreamInputDrainCoordinator.class.getDeclaredMethods()) {
            if ("drainAllActiveInputs".equals(m.getName())) {
                assertEquals("Hardcoded 9-arg overload must stay deleted", 10, m.getParameterTypes().length);
            }
        }

        Context ctx = ApplicationProvider.getApplicationContext();
        StreamConfiguration streamCfg = new StreamConfiguration.Builder()
                .setApp(new NvApp("Desktop", "desktop-uuid", 1, false))
                .setResolution(1280, 720)
                .setRefreshRate(60)
                .setBitrate(10000)
                .build();
        NvConnection conn = new NvConnection(
                ctx, new ComputerDetails.AddressTuple("10.144.144.1", 47989),
                47984, "0123456789ABCDEF", streamCfg, null, null);

        StreamInputDrainCoordinator drain = new StreamInputDrainCoordinator();
        drain.recordSentVkDown(KeyEvent.KEYCODE_NUMPAD_ENTER, (short) WindowsVkConstants.VK_NUMPAD_ENTER, (byte) 0);
        int packed = drain.consumeRecordedVkForUp(KeyEvent.KEYCODE_NUMPAD_ENTER);
        assertEquals((short) 0x800D, StreamInputDrainCoordinator.unpackWireVk(packed));
        assertEquals(MoonBridge.SS_KBE_FLAG_EXTENDED, StreamInputDrainCoordinator.unpackFlags(packed));

        drain.recordNativeTouchEvent(MoonBridge.LI_TOUCH_EVENT_DOWN, 0);
        drain.recordNativePenEvent(MoonBridge.LI_TOUCH_EVENT_DOWN);
        drain.recordVirtualMouseButton(MouseButtonPacket.BUTTON_LEFT, true);
        assertTrue(drain.hasActiveNativeTouchOrPen());

        drain.drainAllActiveInputs(
                conn, new Handler(Looper.getMainLooper()),
                new TouchContext[2], new TouchContext[2],
                0, false, drain.hasActiveNativeTouchOrPen(),
                null, null, true);

        assertFalse(drain.hasActiveNativeTouchOrPen());
        assertTrue(ShadowMoonBridge.getCapturedTouchEventTypes().contains(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL));
        assertTrue(ShadowMoonBridge.getCapturedPenEventTypes().contains(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL));
        assertFalse(ShadowMoonBridge.getCapturedMouseButtons().isEmpty());
    }

    @Test public void customLayoutOffersOnlyMouseButtons() throws Exception {
        Context ctx = ApplicationProvider.getApplicationContext();
        try (java.io.InputStream input = ctx.getAssets().open("config/keyboard.json")) {
            String data = com.limelight.utils.CacheHelper.readInputStreamToString(input);
            org.json.JSONArray mouse = new org.json.JSONObject(data).getJSONObject("data").getJSONArray("mouse");
            java.util.Set<Integer> actions = new java.util.HashSet<>();
            for (int i = 0; i < mouse.length(); ++i) actions.add(mouse.getJSONObject(i).getInt("code"));
            assertEquals(new java.util.HashSet<>(java.util.Arrays.asList(1, 2, 3)), actions);
        }
    }
}
