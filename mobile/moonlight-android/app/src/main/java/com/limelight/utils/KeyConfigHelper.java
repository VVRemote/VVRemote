package com.limelight.utils;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.Gson;
import com.google.gson.annotations.SerializedName;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Compile-time static Windows Virtual-Key (VK) code resolver and shortcut configuration parser.
 * Uses zero Java reflection so R8/ProGuard obfuscation can never break symbolic VK_* lookups.
 */
public final class KeyConfigHelper {
    private static final Map<String, Short> VK_CODE_TABLE;

    static {
        Map<String, Short> m = new HashMap<>(208);
        m.put("VK_LBUTTON", (short) KeyMapper.VK_LBUTTON);
        m.put("VK_RBUTTON", (short) KeyMapper.VK_RBUTTON);
        m.put("VK_CANCEL", (short) KeyMapper.VK_CANCEL);
        m.put("VK_MBUTTON", (short) KeyMapper.VK_MBUTTON);
        m.put("VK_XBUTTON1", (short) KeyMapper.VK_XBUTTON1);
        m.put("VK_XBUTTON2", (short) KeyMapper.VK_XBUTTON2);
        m.put("VK_BACK", (short) KeyMapper.VK_BACK);
        m.put("VK_TAB", (short) KeyMapper.VK_TAB);
        m.put("VK_CLEAR", (short) KeyMapper.VK_CLEAR);
        m.put("VK_RETURN", (short) KeyMapper.VK_RETURN);
        m.put("VK_NUMPAD_ENTER", (short) WindowsVkConstants.VK_NUMPAD_ENTER);
        m.put("VK_SHIFT", (short) KeyMapper.VK_SHIFT);
        m.put("VK_CONTROL", (short) KeyMapper.VK_CONTROL);
        m.put("VK_MENU", (short) KeyMapper.VK_MENU);
        m.put("VK_PAUSE", (short) KeyMapper.VK_PAUSE);
        m.put("VK_CAPITAL", (short) KeyMapper.VK_CAPITAL);
        m.put("VK_KANA", (short) KeyMapper.VK_KANA);
        m.put("VK_HANGUL", (short) KeyMapper.VK_HANGUL);
        m.put("VK_IME_ON", (short) KeyMapper.VK_IME_ON);
        m.put("VK_JUNJA", (short) KeyMapper.VK_JUNJA);
        m.put("VK_FINAL", (short) KeyMapper.VK_FINAL);
        m.put("VK_HANJA", (short) KeyMapper.VK_HANJA);
        m.put("VK_KANJI", (short) KeyMapper.VK_KANJI);
        m.put("VK_IME_OFF", (short) KeyMapper.VK_IME_OFF);
        m.put("VK_ESCAPE", (short) KeyMapper.VK_ESCAPE);
        m.put("VK_CONVERT", (short) KeyMapper.VK_CONVERT);
        m.put("VK_NONCONVERT", (short) KeyMapper.VK_NONCONVERT);
        m.put("VK_ACCEPT", (short) KeyMapper.VK_ACCEPT);
        m.put("VK_MODECHANGE", (short) KeyMapper.VK_MODECHANGE);
        m.put("VK_SPACE", (short) KeyMapper.VK_SPACE);
        m.put("VK_PRIOR", (short) KeyMapper.VK_PRIOR);
        m.put("VK_NEXT", (short) KeyMapper.VK_NEXT);
        m.put("VK_END", (short) KeyMapper.VK_END);
        m.put("VK_HOME", (short) KeyMapper.VK_HOME);
        m.put("VK_LEFT", (short) KeyMapper.VK_LEFT);
        m.put("VK_UP", (short) KeyMapper.VK_UP);
        m.put("VK_RIGHT", (short) KeyMapper.VK_RIGHT);
        m.put("VK_DOWN", (short) KeyMapper.VK_DOWN);
        m.put("VK_SELECT", (short) KeyMapper.VK_SELECT);
        m.put("VK_PRINT", (short) KeyMapper.VK_PRINT);
        m.put("VK_EXECUTE", (short) KeyMapper.VK_EXECUTE);
        m.put("VK_SNAPSHOT", (short) KeyMapper.VK_SNAPSHOT);
        m.put("VK_INSERT", (short) KeyMapper.VK_INSERT);
        m.put("VK_DELETE", (short) KeyMapper.VK_DELETE);
        m.put("VK_HELP", (short) KeyMapper.VK_HELP);
        m.put("VK_0", (short) KeyMapper.VK_0);
        m.put("VK_1", (short) KeyMapper.VK_1);
        m.put("VK_2", (short) KeyMapper.VK_2);
        m.put("VK_3", (short) KeyMapper.VK_3);
        m.put("VK_4", (short) KeyMapper.VK_4);
        m.put("VK_5", (short) KeyMapper.VK_5);
        m.put("VK_6", (short) KeyMapper.VK_6);
        m.put("VK_7", (short) KeyMapper.VK_7);
        m.put("VK_8", (short) KeyMapper.VK_8);
        m.put("VK_9", (short) KeyMapper.VK_9);
        m.put("VK_A", (short) KeyMapper.VK_A);
        m.put("VK_B", (short) KeyMapper.VK_B);
        m.put("VK_C", (short) KeyMapper.VK_C);
        m.put("VK_D", (short) KeyMapper.VK_D);
        m.put("VK_E", (short) KeyMapper.VK_E);
        m.put("VK_F", (short) KeyMapper.VK_F);
        m.put("VK_G", (short) KeyMapper.VK_G);
        m.put("VK_H", (short) KeyMapper.VK_H);
        m.put("VK_I", (short) KeyMapper.VK_I);
        m.put("VK_J", (short) KeyMapper.VK_J);
        m.put("VK_K", (short) KeyMapper.VK_K);
        m.put("VK_L", (short) KeyMapper.VK_L);
        m.put("VK_M", (short) KeyMapper.VK_M);
        m.put("VK_N", (short) KeyMapper.VK_N);
        m.put("VK_O", (short) KeyMapper.VK_O);
        m.put("VK_P", (short) KeyMapper.VK_P);
        m.put("VK_Q", (short) KeyMapper.VK_Q);
        m.put("VK_R", (short) KeyMapper.VK_R);
        m.put("VK_S", (short) KeyMapper.VK_S);
        m.put("VK_T", (short) KeyMapper.VK_T);
        m.put("VK_U", (short) KeyMapper.VK_U);
        m.put("VK_V", (short) KeyMapper.VK_V);
        m.put("VK_W", (short) KeyMapper.VK_W);
        m.put("VK_X", (short) KeyMapper.VK_X);
        m.put("VK_Y", (short) KeyMapper.VK_Y);
        m.put("VK_Z", (short) KeyMapper.VK_Z);
        m.put("VK_LWIN", (short) KeyMapper.VK_LWIN);
        m.put("VK_RWIN", (short) KeyMapper.VK_RWIN);
        m.put("VK_APPS", (short) KeyMapper.VK_APPS);
        m.put("VK_SLEEP", (short) KeyMapper.VK_SLEEP);
        m.put("VK_NUMPAD0", (short) KeyMapper.VK_NUMPAD0);
        m.put("VK_NUMPAD1", (short) KeyMapper.VK_NUMPAD1);
        m.put("VK_NUMPAD2", (short) KeyMapper.VK_NUMPAD2);
        m.put("VK_NUMPAD3", (short) KeyMapper.VK_NUMPAD3);
        m.put("VK_NUMPAD4", (short) KeyMapper.VK_NUMPAD4);
        m.put("VK_NUMPAD5", (short) KeyMapper.VK_NUMPAD5);
        m.put("VK_NUMPAD6", (short) KeyMapper.VK_NUMPAD6);
        m.put("VK_NUMPAD7", (short) KeyMapper.VK_NUMPAD7);
        m.put("VK_NUMPAD8", (short) KeyMapper.VK_NUMPAD8);
        m.put("VK_NUMPAD9", (short) KeyMapper.VK_NUMPAD9);
        m.put("VK_MULTIPLY", (short) KeyMapper.VK_MULTIPLY);
        m.put("VK_ADD", (short) KeyMapper.VK_ADD);
        m.put("VK_SEPARATOR", (short) KeyMapper.VK_SEPARATOR);
        m.put("VK_SUBTRACT", (short) KeyMapper.VK_SUBTRACT);
        m.put("VK_DECIMAL", (short) KeyMapper.VK_DECIMAL);
        m.put("VK_DIVIDE", (short) KeyMapper.VK_DIVIDE);
        m.put("VK_F1", (short) KeyMapper.VK_F1);
        m.put("VK_F2", (short) KeyMapper.VK_F2);
        m.put("VK_F3", (short) KeyMapper.VK_F3);
        m.put("VK_F4", (short) KeyMapper.VK_F4);
        m.put("VK_F5", (short) KeyMapper.VK_F5);
        m.put("VK_F6", (short) KeyMapper.VK_F6);
        m.put("VK_F7", (short) KeyMapper.VK_F7);
        m.put("VK_F8", (short) KeyMapper.VK_F8);
        m.put("VK_F9", (short) KeyMapper.VK_F9);
        m.put("VK_F10", (short) KeyMapper.VK_F10);
        m.put("VK_F11", (short) KeyMapper.VK_F11);
        m.put("VK_F12", (short) KeyMapper.VK_F12);
        m.put("VK_F13", (short) KeyMapper.VK_F13);
        m.put("VK_F14", (short) KeyMapper.VK_F14);
        m.put("VK_F15", (short) KeyMapper.VK_F15);
        m.put("VK_F16", (short) KeyMapper.VK_F16);
        m.put("VK_F17", (short) KeyMapper.VK_F17);
        m.put("VK_F18", (short) KeyMapper.VK_F18);
        m.put("VK_F19", (short) KeyMapper.VK_F19);
        m.put("VK_F20", (short) KeyMapper.VK_F20);
        m.put("VK_F21", (short) KeyMapper.VK_F21);
        m.put("VK_F22", (short) KeyMapper.VK_F22);
        m.put("VK_F23", (short) KeyMapper.VK_F23);
        m.put("VK_F24", (short) KeyMapper.VK_F24);
        m.put("VK_NUMLOCK", (short) KeyMapper.VK_NUMLOCK);
        m.put("VK_SCROLL", (short) KeyMapper.VK_SCROLL);
        m.put("VK_LSHIFT", (short) KeyMapper.VK_LSHIFT);
        m.put("VK_RSHIFT", (short) KeyMapper.VK_RSHIFT);
        m.put("VK_LCONTROL", (short) KeyMapper.VK_LCONTROL);
        m.put("VK_RCONTROL", (short) KeyMapper.VK_RCONTROL);
        m.put("VK_LMENU", (short) KeyMapper.VK_LMENU);
        m.put("VK_RMENU", (short) KeyMapper.VK_RMENU);
        m.put("VK_BROWSER_BACK", (short) KeyMapper.VK_BROWSER_BACK);
        m.put("VK_BROWSER_FORWARD", (short) KeyMapper.VK_BROWSER_FORWARD);
        m.put("VK_BROWSER_REFRESH", (short) KeyMapper.VK_BROWSER_REFRESH);
        m.put("VK_BROWSER_STOP", (short) KeyMapper.VK_BROWSER_STOP);
        m.put("VK_BROWSER_SEARCH", (short) KeyMapper.VK_BROWSER_SEARCH);
        m.put("VK_BROWSER_FAVORITES", (short) KeyMapper.VK_BROWSER_FAVORITES);
        m.put("VK_BROWSER_HOME", (short) KeyMapper.VK_BROWSER_HOME);
        m.put("VK_VOLUME_MUTE", (short) KeyMapper.VK_VOLUME_MUTE);
        m.put("VK_VOLUME_DOWN", (short) KeyMapper.VK_VOLUME_DOWN);
        m.put("VK_VOLUME_UP", (short) KeyMapper.VK_VOLUME_UP);
        m.put("VK_MEDIA_NEXT_TRACK", (short) KeyMapper.VK_MEDIA_NEXT_TRACK);
        m.put("VK_MEDIA_PREV_TRACK", (short) KeyMapper.VK_MEDIA_PREV_TRACK);
        m.put("VK_MEDIA_STOP", (short) KeyMapper.VK_MEDIA_STOP);
        m.put("VK_MEDIA_PLAY_PAUSE", (short) KeyMapper.VK_MEDIA_PLAY_PAUSE);
        m.put("VK_LAUNCH_MAIL", (short) KeyMapper.VK_LAUNCH_MAIL);
        m.put("VK_LAUNCH_MEDIA_SELECT", (short) KeyMapper.VK_LAUNCH_MEDIA_SELECT);
        m.put("VK_LAUNCH_APP1", (short) KeyMapper.VK_LAUNCH_APP1);
        m.put("VK_LAUNCH_APP2", (short) KeyMapper.VK_LAUNCH_APP2);
        m.put("VK_OEM_1", (short) KeyMapper.VK_OEM_1);
        m.put("VK_OEM_PLUS", (short) KeyMapper.VK_OEM_PLUS);
        m.put("VK_OEM_COMMA", (short) KeyMapper.VK_OEM_COMMA);
        m.put("VK_OEM_MINUS", (short) KeyMapper.VK_OEM_MINUS);
        m.put("VK_OEM_PERIOD", (short) KeyMapper.VK_OEM_PERIOD);
        m.put("VK_OEM_2", (short) KeyMapper.VK_OEM_2);
        m.put("VK_OEM_3", (short) KeyMapper.VK_OEM_3);
        m.put("VK_OEM_4", (short) KeyMapper.VK_OEM_4);
        m.put("VK_OEM_5", (short) KeyMapper.VK_OEM_5);
        m.put("VK_OEM_6", (short) KeyMapper.VK_OEM_6);
        m.put("VK_OEM_7", (short) KeyMapper.VK_OEM_7);
        m.put("VK_OEM_8", (short) KeyMapper.VK_OEM_8);
        m.put("VK_OEM_102", (short) KeyMapper.VK_OEM_102);
        m.put("VK_PROCESSKEY", (short) KeyMapper.VK_PROCESSKEY);
        m.put("VK_PACKET", (short) KeyMapper.VK_PACKET);
        m.put("VK_ATTN", (short) KeyMapper.VK_ATTN);
        m.put("VK_CRSEL", (short) KeyMapper.VK_CRSEL);
        m.put("VK_EXSEL", (short) KeyMapper.VK_EXSEL);
        m.put("VK_EREOF", (short) KeyMapper.VK_EREOF);
        m.put("VK_PLAY", (short) KeyMapper.VK_PLAY);
        m.put("VK_ZOOM", (short) KeyMapper.VK_ZOOM);
        m.put("VK_NONAME", (short) KeyMapper.VK_NONAME);
        m.put("VK_PA1", (short) KeyMapper.VK_PA1);
        m.put("VK_OEM_CLEAR", (short) KeyMapper.VK_OEM_CLEAR);
        VK_CODE_TABLE = Collections.unmodifiableMap(m);
    }

    public static class ShortcutFile {
        @SerializedName("data")
        public List<Shortcut> data;

        public ShortcutFile() {
            this.data = new ArrayList<>();
        }

        public ShortcutFile(List<Shortcut> data) {
            this.data = data;
        }
    }

    public static class Shortcut {
        @SerializedName("id")
        public String id;
        @SerializedName("name")
        public String name;
        @SerializedName("sticky")
        public boolean sticky = false;
        @SerializedName("keys")
        public List<String> keys;

        public Shortcut() {
            this.keys = new ArrayList<>();
        }

        public Shortcut(String id, String name, boolean sticky, List<String> keys) {
            this.id = id;
            this.name = name;
            this.sticky = sticky;
            this.keys = keys;
        }
    }

    private KeyConfigHelper() {
    }

    public static ShortcutFile parseShortcutFile(String json) {
        return new Gson().fromJson(json, ShortcutFile.class);
    }

    /**
     * Parses a hex literal ("0x1B" / "0X1B"), symbolic Windows virtual key name ("VK_ESCAPE",
     * "VK_NUMPAD_ENTER"), or decimal integer literal ("27") in O(1) without reflection.
     */
    public static short parseVkKeyCode(@Nullable String rawCode) {
        if (rawCode == null) {
            throw new IllegalArgumentException("Null key code");
        }
        String trimmed = rawCode.trim();
        if (trimmed.isEmpty()) {
            throw new IllegalArgumentException("Empty key code");
        }
        if (trimmed.startsWith("0x") || trimmed.startsWith("0X")) {
            return (short) Integer.parseInt(trimmed.substring(2), 16);
        }
        if (trimmed.startsWith("VK_")) {
            Short mapped = VK_CODE_TABLE.get(trimmed);
            if (mapped != null) {
                return mapped;
            }
            throw new IllegalArgumentException("Unknown VK constant: " + rawCode);
        }
        char first = trimmed.charAt(0);
        if (first >= '0' && first <= '9') {
            return (short) Integer.parseInt(trimmed, 10);
        }
        throw new IllegalArgumentException("Unknown key code: " + rawCode);
    }

    @NonNull
    public static short[] parseVkKeyCodes(@NonNull List<String> keys) {
        short[] out = new short[keys.size()];
        for (int i = 0; i < keys.size(); i++) {
            out[i] = parseVkKeyCode(keys.get(i));
        }
        return out;
    }
}
