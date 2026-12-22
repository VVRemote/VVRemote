package com.limelight.binding.input;

import android.annotation.TargetApi;
import android.hardware.input.InputManager;
import android.os.Build;
import android.util.SparseArray;
import android.view.InputDevice;
import android.view.KeyEvent;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.KeyMapper;
import com.limelight.utils.LinuxScancodeToVkTable;
import com.limelight.utils.WindowsVkConstants;

import java.util.Arrays;

/**
 * Translates Android {@link KeyEvent} keycodes and Linux evdev scancodes into
 * Win32 {@code 0x8000 | VK_*} key codes plus {@link MoonBridge#SS_KBE_FLAG_EXTENDED}
 * and {@link MoonBridge#SS_KBE_FLAG_NON_NORMALIZED} flags. All {@code VK_*} aliases
 * delegate strictly to {@link WindowsVkConstants} (never legacy Java AWT keycodes).
 */
public class KeyboardTranslator implements InputManager.InputDeviceListener {

    public static final short KEY_PREFIX = (short) 0x80;

    public static final int VK_0 = WindowsVkConstants.VK_0;
    public static final int VK_9 = WindowsVkConstants.VK_9;
    public static final int VK_A = WindowsVkConstants.VK_A;
    public static final int VK_Z = WindowsVkConstants.VK_Z;
    public static final int VK_NUMPAD0 = WindowsVkConstants.VK_NUMPAD0;
    public static final int VK_BACK_SLASH = WindowsVkConstants.VK_OEM_5;
    public static final int VK_CAPS_LOCK = WindowsVkConstants.VK_CAPITAL;
    public static final int VK_CLEAR = WindowsVkConstants.VK_CLEAR;
    public static final int VK_COMMA = WindowsVkConstants.VK_OEM_COMMA;
    public static final int VK_BACK_SPACE = WindowsVkConstants.VK_BACK;
    public static final int VK_EQUALS = WindowsVkConstants.VK_OEM_PLUS;
    public static final int VK_ESCAPE = WindowsVkConstants.VK_ESCAPE;
    public static final int VK_F1 = WindowsVkConstants.VK_F1;
    public static final int VK_F12 = WindowsVkConstants.VK_F12;
    public static final int VK_END = WindowsVkConstants.VK_END;
    public static final int VK_HOME = WindowsVkConstants.VK_HOME;
    public static final int VK_NUM_LOCK = WindowsVkConstants.VK_NUMLOCK;
    public static final int VK_PAGE_UP = WindowsVkConstants.VK_PRIOR;
    public static final int VK_PAGE_DOWN = WindowsVkConstants.VK_NEXT;
    public static final int VK_PLUS = WindowsVkConstants.VK_OEM_PLUS;
    public static final int VK_CLOSE_BRACKET = WindowsVkConstants.VK_OEM_6;
    public static final int VK_SCROLL_LOCK = WindowsVkConstants.VK_SCROLL;
    public static final int VK_SEMICOLON = WindowsVkConstants.VK_OEM_1;
    public static final int VK_SLASH = WindowsVkConstants.VK_OEM_2;
    public static final int VK_SPACE = WindowsVkConstants.VK_SPACE;
    public static final int VK_PRINTSCREEN = WindowsVkConstants.VK_SNAPSHOT;
    public static final int VK_SNAPSHOT = WindowsVkConstants.VK_SNAPSHOT;
    public static final int VK_TAB = WindowsVkConstants.VK_TAB;
    public static final int VK_LEFT = WindowsVkConstants.VK_LEFT;
    public static final int VK_RIGHT = WindowsVkConstants.VK_RIGHT;
    public static final int VK_UP = WindowsVkConstants.VK_UP;
    public static final int VK_DOWN = WindowsVkConstants.VK_DOWN;
    public static final int VK_BACK_QUOTE = WindowsVkConstants.VK_OEM_3;
    public static final int VK_QUOTE = WindowsVkConstants.VK_OEM_7;
    public static final int VK_PAUSE = WindowsVkConstants.VK_PAUSE;
    public static final int VK_CANCEL = WindowsVkConstants.VK_CANCEL;
    public static final int VK_B = WindowsVkConstants.VK_B;
    public static final int VK_C = WindowsVkConstants.VK_C;
    public static final int VK_D = WindowsVkConstants.VK_D;
    public static final int VK_G = WindowsVkConstants.VK_G;
    public static final int VK_V = WindowsVkConstants.VK_V;
    public static final int VK_Q = WindowsVkConstants.VK_Q;
    public static final int VK_S = WindowsVkConstants.VK_S;
    public static final int VK_U = WindowsVkConstants.VK_U;
    public static final int VK_X = WindowsVkConstants.VK_X;
    public static final int VK_R = WindowsVkConstants.VK_R;
    public static final int VK_I = WindowsVkConstants.VK_I;
    public static final int VK_F11 = WindowsVkConstants.VK_F11;
    public static final int VK_LWIN = WindowsVkConstants.VK_LWIN;
    public static final int VK_RWIN = WindowsVkConstants.VK_RWIN;
    public static final int VK_LSHIFT = WindowsVkConstants.VK_LSHIFT;
    public static final int VK_RSHIFT = WindowsVkConstants.VK_RSHIFT;
    public static final int VK_LCONTROL = WindowsVkConstants.VK_LCONTROL;
    public static final int VK_RCONTROL = WindowsVkConstants.VK_RCONTROL;
    public static final int VK_LMENU = WindowsVkConstants.VK_LMENU;
    public static final int VK_RMENU = WindowsVkConstants.VK_RMENU;
    public static final int VK_RETURN = WindowsVkConstants.VK_RETURN;
    public static final int VK_F4 = WindowsVkConstants.VK_F4;

    public static final class TranslatedKey {
        public final short keyMap;
        public final byte flags;

        public TranslatedKey(short keyMap, byte flags) {
            this.keyMap = keyMap;
            this.flags = flags;
        }

        public boolean isValid() {
            return keyMap != 0;
        }

        public boolean isExtended() {
            return (flags & MoonBridge.SS_KBE_FLAG_EXTENDED) != 0;
        }
    }

    public static short toWireKeyCode(int vkCode) {
        int masked = vkCode & 0xFF;
        return masked == 0 ? 0 : (short) ((KEY_PREFIX << 8) | masked);
    }

    public static byte getModifier(short key) {
        int vk = key & 0xFF;
        switch (vk) {
            case WindowsVkConstants.VK_LSHIFT:
            case WindowsVkConstants.VK_RSHIFT:
            case WindowsVkConstants.VK_SHIFT:
                return KeyboardPacket.MODIFIER_SHIFT;
            case WindowsVkConstants.VK_LCONTROL:
            case WindowsVkConstants.VK_RCONTROL:
            case WindowsVkConstants.VK_CONTROL:
                return KeyboardPacket.MODIFIER_CTRL;
            case WindowsVkConstants.VK_LMENU:
            case WindowsVkConstants.VK_RMENU:
            case WindowsVkConstants.VK_MENU:
                return KeyboardPacket.MODIFIER_ALT;
            case WindowsVkConstants.VK_LWIN:
            case WindowsVkConstants.VK_RWIN:
                return KeyboardPacket.MODIFIER_META;
            default:
                return 0;
        }
    }

    private final PreferenceConfiguration prefConfig;

    private static class KeyboardMapping {
        private final InputDevice device;
        private final int[] deviceKeyCodeToQwertyKeyCode;

        @TargetApi(33)
        KeyboardMapping(InputDevice device) {
            int maxKeyCode = KeyEvent.getMaxKeyCode();
            this.device = device;
            this.deviceKeyCodeToQwertyKeyCode = new int[maxKeyCode + 1];
            Arrays.fill(deviceKeyCodeToQwertyKeyCode, KeyEvent.KEYCODE_UNKNOWN);
            for (int i = 0; i <= maxKeyCode; i++) {
                int deviceKeyCode = device.getKeyCodeForKeyLocation(i);
                if (deviceKeyCode >= 0 && deviceKeyCode <= maxKeyCode
                        && deviceKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
                    deviceKeyCodeToQwertyKeyCode[deviceKeyCode] = i;
                }
            }
        }

        int getQwertyKeyCodeForDeviceKeyCode(int deviceKeyCode) {
            if (deviceKeyCode < 0 || deviceKeyCode >= deviceKeyCodeToQwertyKeyCode.length) {
                return KeyEvent.KEYCODE_UNKNOWN;
            }
            return deviceKeyCodeToQwertyKeyCode[deviceKeyCode];
        }
    }

    private final SparseArray<KeyboardMapping> keyboardMappings = new SparseArray<>();

    public KeyboardTranslator(PreferenceConfiguration prefConfig) {
        this.prefConfig = prefConfig;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            for (int deviceId : InputDevice.getDeviceIds()) {
                InputDevice device = InputDevice.getDevice(deviceId);
                if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                    keyboardMappings.set(deviceId, new KeyboardMapping(device));
                }
            }
        }
    }

    public boolean hasNormalizedMapping(int keycode, int deviceId) {
        if (deviceId > 0) {
            KeyboardMapping mapping = keyboardMappings.get(deviceId);
            if (mapping != null) {
                return mapping.getQwertyKeyCodeForDeviceKeyCode(keycode) != KeyEvent.KEYCODE_UNKNOWN;
            }
        }
        return false;
    }

    /**
     * Determines whether {@link MoonBridge#SS_KBE_FLAG_NON_NORMALIZED} should be set.
     * Avoids false positives on API &lt; 33 (where {@code getKeyCodeForKeyLocation} does not exist)
     * and on virtual/software keyboards ({@code deviceId <= 0}, {@code FLAG_SOFT_KEYBOARD}, or {@code isVirtual()}).
     */
    public boolean shouldSetNonNormalizedFlag(int keycode, int deviceId, int eventFlags) {
        if (deviceId <= 0 || (eventFlags & KeyEvent.FLAG_SOFT_KEYBOARD) != 0) {
            return false;
        }
        InputDevice device = InputDevice.getDevice(deviceId);
        if (device == null || device.isVirtual()
                || device.getKeyboardType() != InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
            return false;
        }
        if (prefConfig != null && !prefConfig.forceQwerty) {
            return true;
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            return false;
        }
        KeyboardMapping mapping = keyboardMappings.get(deviceId);
        return mapping != null && mapping.getQwertyKeyCodeForDeviceKeyCode(keycode) == KeyEvent.KEYCODE_UNKNOWN;
    }

    @NonNull
    public TranslatedKey translateEvent(@Nullable KeyEvent event, boolean externalCtrlHeld) {
        if (event == null) {
            return new TranslatedKey((short) 0, (byte) 0);
        }
        boolean ctrlHeld = externalCtrlHeld || event.isCtrlPressed();
        boolean numLockOn = event.isNumLockOn();
        return translateDetailed(
                event.getKeyCode(),
                event.getScanCode(),
                event.getDeviceId(),
                event.getFlags(),
                numLockOn,
                ctrlHeld);
    }

    @NonNull
    public TranslatedKey translateDetailed(
            int keycode,
            int scancode,
            int deviceId,
            int eventFlags,
            boolean isNumLockOn,
            boolean ctrlHeld
    ) {
        int effectiveKeyCode = normalizeQwertyKeyCode(keycode, deviceId);
        int vk = resolveVkCode(effectiveKeyCode, scancode, deviceId, isNumLockOn, ctrlHeld);
        if (vk <= 0) {
            return new TranslatedKey((short) 0, (byte) 0);
        }

        byte flags = 0;
        if (isExtendedKeyEvent(effectiveKeyCode, scancode, vk, isNumLockOn, ctrlHeld)) {
            flags |= MoonBridge.SS_KBE_FLAG_EXTENDED;
        }
        if (shouldSetNonNormalizedFlag(keycode, deviceId, eventFlags)) {
            flags |= MoonBridge.SS_KBE_FLAG_NON_NORMALIZED;
        }
        return new TranslatedKey(toWireKeyCode(vk), flags);
    }

    public short translate(int keycode, int scancode, int deviceId) {
        int effectiveKeyCode = normalizeQwertyKeyCode(keycode, deviceId);
        int vk = resolveVkCode(effectiveKeyCode, scancode, deviceId, true, false);
        return vk <= 0 ? 0 : toWireKeyCode(vk);
    }

    public byte resolveExtendedFlag(int keycode, int scancode, short translatedKeyMap) {
        int vk = translatedKeyMap & 0xFF;
        if (vk == 0) {
            return 0;
        }
        int effectiveKeyCode = normalizeQwertyKeyCode(keycode, -1);
        return isExtendedKeyEvent(effectiveKeyCode, scancode, vk, true, false)
                ? MoonBridge.SS_KBE_FLAG_EXTENDED
                : 0;
    }

    private int normalizeQwertyKeyCode(int keycode, int deviceId) {
        if (prefConfig != null && prefConfig.forceQwerty && deviceId > 0) {
            KeyboardMapping mapping = keyboardMappings.get(deviceId);
            if (mapping != null) {
                int qwertyKeyCode = mapping.getQwertyKeyCodeForDeviceKeyCode(keycode);
                if (qwertyKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
                    return qwertyKeyCode;
                }
            }
        }
        return keycode;
    }

    private int resolveVkCode(
            int keycode,
            int scancode,
            int deviceId,
            boolean isNumLockOn,
            boolean ctrlHeld
    ) {
        if (keycode == KeyEvent.KEYCODE_BACK && scancode == 1) {
            return WindowsVkConstants.VK_ESCAPE;
        }
        // Physical Pause/Break with Ctrl held maps to Win32 VK_CANCEL (0x03) + E0 extended
        if (keycode == KeyEvent.KEYCODE_BREAK
                || scancode == LinuxScancodeToVkTable.KEY_BREAK
                || scancode == LinuxScancodeToVkTable.KEY_PAUSE) {
            return ctrlHeld ? WindowsVkConstants.VK_CANCEL : WindowsVkConstants.VK_PAUSE;
        }

        // Physical numpad decimal/delete key (scancode 83) with NumLock OFF acts as VK_DELETE (0x2E)
        if (keycode == KeyEvent.KEYCODE_NUMPAD_DOT) {
            if (!isNumLockOn && scancode == LinuxScancodeToVkTable.KEY_KPDOT) {
                return WindowsVkConstants.VK_DELETE;
            }
            return WindowsVkConstants.VK_DECIMAL;
        }

        int translated = mapAndroidKeyCodeToVk(keycode);
        if (translated == 0) {
            if (hasNormalizedMapping(keycode, deviceId)) {
                return 0;
            }
            translated = KeyMapper.getWindowsKeyCode(scancode);
            if (translated < 0) {
                return 0;
            }
        }
        return translated;
    }

    private static int mapAndroidKeyCodeToVk(int keycode) {
        if (keycode >= KeyEvent.KEYCODE_0 && keycode <= KeyEvent.KEYCODE_9) {
            return (keycode - KeyEvent.KEYCODE_0) + WindowsVkConstants.VK_0;
        }
        if (keycode >= KeyEvent.KEYCODE_A && keycode <= KeyEvent.KEYCODE_Z) {
            return (keycode - KeyEvent.KEYCODE_A) + WindowsVkConstants.VK_A;
        }
        if (keycode >= KeyEvent.KEYCODE_NUMPAD_0 && keycode <= KeyEvent.KEYCODE_NUMPAD_9) {
            return (keycode - KeyEvent.KEYCODE_NUMPAD_0) + WindowsVkConstants.VK_NUMPAD0;
        }
        if (keycode >= KeyEvent.KEYCODE_F1 && keycode <= KeyEvent.KEYCODE_F12) {
            return (keycode - KeyEvent.KEYCODE_F1) + WindowsVkConstants.VK_F1;
        }

        switch (keycode) {
            case KeyEvent.KEYCODE_ALT_LEFT:
                return WindowsVkConstants.VK_LMENU;
            case KeyEvent.KEYCODE_ALT_RIGHT:
                return WindowsVkConstants.VK_RMENU;
            case KeyEvent.KEYCODE_BACKSLASH:
                return WindowsVkConstants.VK_OEM_5;
            case KeyEvent.KEYCODE_CAPS_LOCK:
                return WindowsVkConstants.VK_CAPITAL;
            case KeyEvent.KEYCODE_CLEAR:
                return WindowsVkConstants.VK_CLEAR;
            case KeyEvent.KEYCODE_COMMA:
            case KeyEvent.KEYCODE_NUMPAD_COMMA:
                return WindowsVkConstants.VK_OEM_COMMA;
            case KeyEvent.KEYCODE_CTRL_LEFT:
                return WindowsVkConstants.VK_LCONTROL;
            case KeyEvent.KEYCODE_CTRL_RIGHT:
                return WindowsVkConstants.VK_RCONTROL;
            case KeyEvent.KEYCODE_DEL:
                return WindowsVkConstants.VK_BACK;
            case KeyEvent.KEYCODE_ENTER:
            case KeyEvent.KEYCODE_NUMPAD_ENTER:
                return WindowsVkConstants.VK_RETURN;
            case KeyEvent.KEYCODE_PLUS:
            case KeyEvent.KEYCODE_EQUALS:
            case KeyEvent.KEYCODE_NUMPAD_EQUALS:
                return WindowsVkConstants.VK_OEM_PLUS;
            case KeyEvent.KEYCODE_ESCAPE:
                return WindowsVkConstants.VK_ESCAPE;
            case KeyEvent.KEYCODE_FORWARD_DEL:
                return WindowsVkConstants.VK_DELETE;
            case KeyEvent.KEYCODE_INSERT:
                return WindowsVkConstants.VK_INSERT;
            case KeyEvent.KEYCODE_LEFT_BRACKET:
                return WindowsVkConstants.VK_OEM_4;
            case KeyEvent.KEYCODE_META_LEFT:
                return WindowsVkConstants.VK_LWIN;
            case KeyEvent.KEYCODE_META_RIGHT:
                return WindowsVkConstants.VK_RWIN;
            case KeyEvent.KEYCODE_MENU:
                return WindowsVkConstants.VK_APPS;
            case KeyEvent.KEYCODE_MINUS:
                return WindowsVkConstants.VK_OEM_MINUS;
            case KeyEvent.KEYCODE_MOVE_END:
                return WindowsVkConstants.VK_END;
            case KeyEvent.KEYCODE_MOVE_HOME:
                return WindowsVkConstants.VK_HOME;
            case KeyEvent.KEYCODE_NUM_LOCK:
                return WindowsVkConstants.VK_NUMLOCK;
            case KeyEvent.KEYCODE_PAGE_DOWN:
                return WindowsVkConstants.VK_NEXT;
            case KeyEvent.KEYCODE_PAGE_UP:
                return WindowsVkConstants.VK_PRIOR;
            case KeyEvent.KEYCODE_PERIOD:
                return WindowsVkConstants.VK_OEM_PERIOD;
            case KeyEvent.KEYCODE_RIGHT_BRACKET:
                return WindowsVkConstants.VK_OEM_6;
            case KeyEvent.KEYCODE_SCROLL_LOCK:
                return WindowsVkConstants.VK_SCROLL;
            case KeyEvent.KEYCODE_SEMICOLON:
                return WindowsVkConstants.VK_OEM_1;
            case KeyEvent.KEYCODE_SHIFT_LEFT:
                return WindowsVkConstants.VK_LSHIFT;
            case KeyEvent.KEYCODE_SHIFT_RIGHT:
                return WindowsVkConstants.VK_RSHIFT;
            case KeyEvent.KEYCODE_SLASH:
                return WindowsVkConstants.VK_OEM_2;
            case KeyEvent.KEYCODE_SPACE:
                return WindowsVkConstants.VK_SPACE;
            case KeyEvent.KEYCODE_SYSRQ:
                return WindowsVkConstants.VK_SNAPSHOT;
            case KeyEvent.KEYCODE_TAB:
                return WindowsVkConstants.VK_TAB;
            case KeyEvent.KEYCODE_DPAD_LEFT:
                return WindowsVkConstants.VK_LEFT;
            case KeyEvent.KEYCODE_DPAD_RIGHT:
                return WindowsVkConstants.VK_RIGHT;
            case KeyEvent.KEYCODE_DPAD_UP:
                return WindowsVkConstants.VK_UP;
            case KeyEvent.KEYCODE_DPAD_DOWN:
                return WindowsVkConstants.VK_DOWN;
            case KeyEvent.KEYCODE_GRAVE:
                return WindowsVkConstants.VK_OEM_3;
            case KeyEvent.KEYCODE_APOSTROPHE:
                return WindowsVkConstants.VK_OEM_7;
            case KeyEvent.KEYCODE_BREAK:
                return WindowsVkConstants.VK_PAUSE;
            case KeyEvent.KEYCODE_NUMPAD_DIVIDE:
                return WindowsVkConstants.VK_DIVIDE;
            case KeyEvent.KEYCODE_NUMPAD_MULTIPLY:
                return WindowsVkConstants.VK_MULTIPLY;
            case KeyEvent.KEYCODE_NUMPAD_SUBTRACT:
                return WindowsVkConstants.VK_SUBTRACT;
            case KeyEvent.KEYCODE_NUMPAD_ADD:
                return WindowsVkConstants.VK_ADD;
            case KeyEvent.KEYCODE_VOLUME_MUTE:
                return WindowsVkConstants.VK_VOLUME_MUTE;
            case KeyEvent.KEYCODE_VOLUME_DOWN:
                return WindowsVkConstants.VK_VOLUME_DOWN;
            case KeyEvent.KEYCODE_VOLUME_UP:
                return WindowsVkConstants.VK_VOLUME_UP;
            case KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE:
                return WindowsVkConstants.VK_MEDIA_PLAY_PAUSE;
            case KeyEvent.KEYCODE_MEDIA_STOP:
                return WindowsVkConstants.VK_MEDIA_STOP;
            case KeyEvent.KEYCODE_MEDIA_NEXT:
                return WindowsVkConstants.VK_MEDIA_NEXT_TRACK;
            case KeyEvent.KEYCODE_MEDIA_PREVIOUS:
                return WindowsVkConstants.VK_MEDIA_PREV_TRACK;
            case KeyEvent.KEYCODE_EXPLORER:
                return WindowsVkConstants.VK_BROWSER_HOME;
            case KeyEvent.KEYCODE_ENVELOPE:
                return WindowsVkConstants.VK_LAUNCH_MAIL;
            case KeyEvent.KEYCODE_CALCULATOR:
                return WindowsVkConstants.VK_LAUNCH_APP2;
            default:
                return 0;
        }
    }

    public static boolean isExtendedKeyEvent(
            int keycode,
            int scancode,
            int vkCode,
            boolean isNumLockOn,
            boolean ctrlHeld
    ) {
        if (WindowsVkConstants.neverCarriesExtendedE0(vkCode)) {
            return false;
        }
        if (vkCode == WindowsVkConstants.VK_CANCEL) {
            return ctrlHeld || scancode == LinuxScancodeToVkTable.KEY_BREAK
                    || scancode == LinuxScancodeToVkTable.KEY_PAUSE
                    || keycode == KeyEvent.KEYCODE_BREAK;
        }
        if (keycode == KeyEvent.KEYCODE_NUMPAD_ENTER
                || scancode == LinuxScancodeToVkTable.KEY_KPENTER) {
            return true;
        }
        if (keycode == KeyEvent.KEYCODE_ENTER && scancode != LinuxScancodeToVkTable.KEY_KPENTER) {
            return false;
        }
        // Physical numpad 0..9 / dot acting as nav/delete when NumLock is OFF are non-extended PS/2 keys
        if (!isNumLockOn && LinuxScancodeToVkTable.isPhysicalNumpadClusterScancode(scancode)) {
            return false;
        }
        if (scancode > 0 && LinuxScancodeToVkTable.isPhysicalNumpadClusterScancode(scancode)) {
            return false;
        }
        if (LinuxScancodeToVkTable.isExtendedLinuxScancode(scancode)) {
            return true;
        }
        return WindowsVkConstants.isDefaultExtendedVk(vkCode);
    }

    @Override
    public void onInputDeviceAdded(int index) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            InputDevice device = InputDevice.getDevice(index);
            if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                keyboardMappings.put(index, new KeyboardMapping(device));
            }
        }
    }

    @Override
    public void onInputDeviceRemoved(int index) {
        keyboardMappings.remove(index);
    }

    @Override
    public void onInputDeviceChanged(int index) {
        keyboardMappings.remove(index);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            InputDevice device = InputDevice.getDevice(index);
            if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                keyboardMappings.set(index, new KeyboardMapping(device));
            }
        }
    }
}
