package com.limelight.utils;

/**
 * Single Source of Truth Win32 Virtual-Key ({@code VK_*}) constants, VSP/1 v1.2 16-bit key-edge
 * wire prefix masks, and PS/2 Set-1 {@code 0xE0}/{@code 0xE1} scancode predicates shared across
 * keyboard translation, custom virtual keys, sidebar shortcuts, Linux evdev mapping, Rust
 * {@code dgram_input.rs}, and C++23 {@code Vibepollo/src/vsp_host_input_mapping.h}.
 */
public class WindowsVkConstants {
    /** Low-byte Win32 Virtual-Key mask ({@code 0x00FF}). */
    public static final int KEY_EDGE_VK_MASK = 0x00FF;
    /** VSP/1 16-bit key-edge PS/2 Set-1 {@code 0xE0} extended prefix flag ({@code 0x0100}). */
    public static final int KEY_EDGE_EXTENDED_E0 = 0x0100;
    /** VSP/1 16-bit key-edge PS/2 Set-1 {@code 0xE1 0x1D 0x45} Pause/Break prefix flag ({@code 0x0200}). */
    public static final int KEY_EDGE_PAUSE_E1 = 0x0200;
    /** Legacy Moonlight wire key prefix ({@code 0x8000 | vk}). */
    public static final int LEGACY_MOONLIGHT_KEY_PREFIX = 0x8000;
    /**
     * Allowed non-PS/2 upper-byte bits on a 16-bit VSP/Moonlight key code
     * ({@code 0x8000 | 0x0200 | 0x0100 == 0x8300}); any stray or sign-extended high bits outside
     * this mask (unless equal to {@link #KEY_EDGE_PS2_EXTENDED_E0} or {@link #KEY_EDGE_PS2_PAUSE_E1})
     * are rejected in parity with {@code dgram_input.rs} and {@code vsp_host_input_mapping.h}.
     */
    public static final int KEY_EDGE_CLEAN_HIGH_MASK =
            LEGACY_MOONLIGHT_KEY_PREFIX | KEY_EDGE_PAUSE_E1 | KEY_EDGE_EXTENDED_E0;
    /** Raw PS/2 Set-1 {@code 0xE000} extended scancode high-byte prefix. */
    public static final int KEY_EDGE_PS2_EXTENDED_E0 = 0xE000;
    /** Raw PS/2 Set-1 {@code 0xE100} Pause/Break scancode high-byte prefix. */
    public static final int KEY_EDGE_PS2_PAUSE_E1 = 0xE100;

    /**
     * Synthetic E0-extended Numpad Enter identifier ({@code VK_RETURN | KEY_EDGE_EXTENDED_E0 == 0x010D}).
     * Lower 8 bits equal {@link #VK_RETURN} ({@code 0x0D}); bit {@code 0x0100} marks E0 extended.
     */
    public static final int VK_NUMPAD_ENTER = 0x010D;

    public static final int VK_LBUTTON = 0x01;
    public static final int VK_RBUTTON = 0x02;
    public static final int VK_CANCEL = 0x03;
    public static final int VK_MBUTTON = 0x04;
    public static final int VK_XBUTTON1 = 0x05;
    public static final int VK_XBUTTON2 = 0x06;
    public static final int VK_BACK = 0x08;
    public static final int VK_TAB = 0x09;
    public static final int VK_CLEAR = 0x0C;
    public static final int VK_RETURN = 0x0D;
    public static final int VK_SHIFT = 0x10;
    public static final int VK_CONTROL = 0x11;
    public static final int VK_MENU = 0x12;
    public static final int VK_PAUSE = 0x13;
    public static final int VK_CAPITAL = 0x14;
    public static final int VK_KANA = 0x15;
    public static final int VK_HANGUL = 0x15;
    public static final int VK_IME_ON = 0x16;
    public static final int VK_JUNJA = 0x17;
    public static final int VK_FINAL = 0x18;
    public static final int VK_HANJA = 0x19;
    public static final int VK_KANJI = 0x19;
    public static final int VK_IME_OFF = 0x1A;
    public static final int VK_ESCAPE = 0x1B;
    public static final int VK_CONVERT = 0x1C;
    public static final int VK_NONCONVERT = 0x1D;
    public static final int VK_ACCEPT = 0x1E;
    public static final int VK_MODECHANGE = 0x1F;
    public static final int VK_SPACE = 0x20;
    public static final int VK_PRIOR = 0x21;
    public static final int VK_NEXT = 0x22;
    public static final int VK_END = 0x23;
    public static final int VK_HOME = 0x24;
    public static final int VK_LEFT = 0x25;
    public static final int VK_UP = 0x26;
    public static final int VK_RIGHT = 0x27;
    public static final int VK_DOWN = 0x28;
    public static final int VK_SELECT = 0x29;
    public static final int VK_PRINT = 0x2A;
    public static final int VK_EXECUTE = 0x2B;
    public static final int VK_SNAPSHOT = 0x2C;
    public static final int VK_INSERT = 0x2D;
    public static final int VK_DELETE = 0x2E;
    public static final int VK_HELP = 0x2F;
    public static final int VK_0 = 0x30;
    public static final int VK_1 = 0x31;
    public static final int VK_2 = 0x32;
    public static final int VK_3 = 0x33;
    public static final int VK_4 = 0x34;
    public static final int VK_5 = 0x35;
    public static final int VK_6 = 0x36;
    public static final int VK_7 = 0x37;
    public static final int VK_8 = 0x38;
    public static final int VK_9 = 0x39;
    public static final int VK_A = 0x41;
    public static final int VK_B = 0x42;
    public static final int VK_C = 0x43;
    public static final int VK_D = 0x44;
    public static final int VK_E = 0x45;
    public static final int VK_F = 0x46;
    public static final int VK_G = 0x47;
    public static final int VK_H = 0x48;
    public static final int VK_I = 0x49;
    public static final int VK_J = 0x4A;
    public static final int VK_K = 0x4B;
    public static final int VK_L = 0x4C;
    public static final int VK_M = 0x4D;
    public static final int VK_N = 0x4E;
    public static final int VK_O = 0x4F;
    public static final int VK_P = 0x50;
    public static final int VK_Q = 0x51;
    public static final int VK_R = 0x52;
    public static final int VK_S = 0x53;
    public static final int VK_T = 0x54;
    public static final int VK_U = 0x55;
    public static final int VK_V = 0x56;
    public static final int VK_W = 0x57;
    public static final int VK_X = 0x58;
    public static final int VK_Y = 0x59;
    public static final int VK_Z = 0x5A;
    public static final int VK_LWIN = 0x5B;
    public static final int VK_RWIN = 0x5C;
    public static final int VK_APPS = 0x5D;
    public static final int VK_SLEEP = 0x5F;
    public static final int VK_NUMPAD0 = 0x60;
    public static final int VK_NUMPAD1 = 0x61;
    public static final int VK_NUMPAD2 = 0x62;
    public static final int VK_NUMPAD3 = 0x63;
    public static final int VK_NUMPAD4 = 0x64;
    public static final int VK_NUMPAD5 = 0x65;
    public static final int VK_NUMPAD6 = 0x66;
    public static final int VK_NUMPAD7 = 0x67;
    public static final int VK_NUMPAD8 = 0x68;
    public static final int VK_NUMPAD9 = 0x69;
    public static final int VK_MULTIPLY = 0x6A;
    public static final int VK_ADD = 0x6B;
    public static final int VK_SEPARATOR = 0x6C;
    public static final int VK_SUBTRACT = 0x6D;
    public static final int VK_DECIMAL = 0x6E;
    public static final int VK_DIVIDE = 0x6F;
    public static final int VK_F1 = 0x70;
    public static final int VK_F2 = 0x71;
    public static final int VK_F3 = 0x72;
    public static final int VK_F4 = 0x73;
    public static final int VK_F5 = 0x74;
    public static final int VK_F6 = 0x75;
    public static final int VK_F7 = 0x76;
    public static final int VK_F8 = 0x77;
    public static final int VK_F9 = 0x78;
    public static final int VK_F10 = 0x79;
    public static final int VK_F11 = 0x7A;
    public static final int VK_F12 = 0x7B;
    public static final int VK_F13 = 0x7C;
    public static final int VK_F14 = 0x7D;
    public static final int VK_F15 = 0x7E;
    public static final int VK_F16 = 0x7F;
    public static final int VK_F17 = 0x80;
    public static final int VK_F18 = 0x81;
    public static final int VK_F19 = 0x82;
    public static final int VK_F20 = 0x83;
    public static final int VK_F21 = 0x84;
    public static final int VK_F22 = 0x85;
    public static final int VK_F23 = 0x86;
    public static final int VK_F24 = 0x87;
    public static final int VK_NUMLOCK = 0x90;
    public static final int VK_SCROLL = 0x91;
    public static final int VK_LSHIFT = 0xA0;
    public static final int VK_RSHIFT = 0xA1;
    public static final int VK_LCONTROL = 0xA2;
    public static final int VK_RCONTROL = 0xA3;
    public static final int VK_LMENU = 0xA4;
    public static final int VK_RMENU = 0xA5;
    public static final int VK_BROWSER_BACK = 0xA6;
    public static final int VK_BROWSER_FORWARD = 0xA7;
    public static final int VK_BROWSER_REFRESH = 0xA8;
    public static final int VK_BROWSER_STOP = 0xA9;
    public static final int VK_BROWSER_SEARCH = 0xAA;
    public static final int VK_BROWSER_FAVORITES = 0xAB;
    public static final int VK_BROWSER_HOME = 0xAC;
    public static final int VK_VOLUME_MUTE = 0xAD;
    public static final int VK_VOLUME_DOWN = 0xAE;
    public static final int VK_VOLUME_UP = 0xAF;
    public static final int VK_MEDIA_NEXT_TRACK = 0xB0;
    public static final int VK_MEDIA_PREV_TRACK = 0xB1;
    public static final int VK_MEDIA_STOP = 0xB2;
    public static final int VK_MEDIA_PLAY_PAUSE = 0xB3;
    public static final int VK_LAUNCH_MAIL = 0xB4;
    public static final int VK_LAUNCH_MEDIA_SELECT = 0xB5;
    public static final int VK_LAUNCH_APP1 = 0xB6;
    public static final int VK_LAUNCH_APP2 = 0xB7;
    public static final int VK_OEM_1 = 0xBA;
    public static final int VK_OEM_PLUS = 0xBB;
    public static final int VK_OEM_COMMA = 0xBC;
    public static final int VK_OEM_MINUS = 0xBD;
    public static final int VK_OEM_PERIOD = 0xBE;
    public static final int VK_OEM_2 = 0xBF;
    public static final int VK_OEM_3 = 0xC0;
    public static final int VK_OEM_4 = 0xDB;
    public static final int VK_OEM_5 = 0xDC;
    public static final int VK_OEM_6 = 0xDD;
    public static final int VK_OEM_7 = 0xDE;
    public static final int VK_OEM_8 = 0xDF;
    public static final int VK_OEM_102 = 0xE2;
    public static final int VK_PROCESSKEY = 0xE5;
    public static final int VK_PACKET = 0xE7;
    public static final int VK_ATTN = 0xF6;
    public static final int VK_CRSEL = 0xF7;
    public static final int VK_EXSEL = 0xF8;
    public static final int VK_EREOF = 0xF9;
    public static final int VK_PLAY = 0xFA;
    public static final int VK_ZOOM = 0xFB;
    public static final int VK_NONAME = 0xFC;
    public static final int VK_PA1 = 0xFD;
    public static final int VK_OEM_CLEAR = 0xFE;

    protected WindowsVkConstants() {
    }

    /**
     * Returns {@code true} for Win32 Virtual-Key codes (including high-byte Pause/Break prefixes
     * {@code 0x0200}, {@code 0x8200}, and {@code 0xE100} where {@code vk & 0xFF == 0}) that NEVER
     * carry a PS/2 Set-1 {@code 0xE0} extended prefix ({@link #VK_PAUSE} = {@code 0xE1 0x1D 0x45},
     * and {@link #VK_RSHIFT} = 1-byte Set-1 scancode {@code 0x36}), matching
     * {@code Vibepollo/src/vsp_host_input_mapping.h::normalize_vsp_key_for_platf}.
     */
    public static boolean neverCarriesExtendedE0(int vkCode) {
        int baseVk = vkCode & KEY_EDGE_VK_MASK;
        return baseVk == VK_PAUSE || baseVk == VK_RSHIFT || hasValidPauseE1HighBits(vkCode);
    }

    /**
     * Returns {@code true} iff {@code vkCode}'s upper 16-bit prefix carries a valid VSP/Moonlight
     * {@link #KEY_EDGE_PAUSE_E1} ({@code 0x0200}) flag (excluding sign-extended or stray high bytes
     * outside {@link #KEY_EDGE_CLEAN_HIGH_MASK} {@code 0x8300}) or a raw PS/2
     * {@link #KEY_EDGE_PS2_PAUSE_E1} ({@code 0xE100}) scancode prefix, matching Rust
     * {@code dgram_input.rs::InputEdgeEvent::normalize_vk_code} and C++23
     * {@code Vibepollo/src/vsp_host_input_mapping.h::normalize_vsp_edge_vk_code}.
     */
    public static boolean hasValidPauseE1HighBits(int vkCode) {
        int high16 = (vkCode & 0xFFFF) & ~KEY_EDGE_VK_MASK;
        boolean isCleanEdgeHigh = ((high16 & ~KEY_EDGE_CLEAN_HIGH_MASK) == 0);
        return (isCleanEdgeHigh && (high16 & KEY_EDGE_PAUSE_E1) != 0)
                || high16 == KEY_EDGE_PS2_PAUSE_E1;
    }

    /**
     * Returns {@code true} iff {@code vkCode}'s upper 16-bit prefix carries a valid VSP/Moonlight
     * {@link #KEY_EDGE_EXTENDED_E0} ({@code 0x0100}) flag (excluding sign-extended or stray high
     * bytes outside {@link #KEY_EDGE_CLEAN_HIGH_MASK} {@code 0x8300}) or a raw PS/2
     * {@link #KEY_EDGE_PS2_EXTENDED_E0} ({@code 0xE000}) scancode prefix.
     */
    public static boolean hasValidExtendedE0HighBits(int vkCode) {
        int high16 = (vkCode & 0xFFFF) & ~KEY_EDGE_VK_MASK;
        boolean isCleanEdgeHigh = ((high16 & ~KEY_EDGE_CLEAN_HIGH_MASK) == 0);
        return (isCleanEdgeHigh && (high16 & KEY_EDGE_EXTENDED_E0) != 0)
                || high16 == KEY_EDGE_PS2_EXTENDED_E0;
    }

    /**
     * Returns true when a Win32 VK code is inherently an E0-extended key when no
     * non-extended physical numpad scancode overrides it. PS/2 {@code 0xE1} {@link #VK_PAUSE}
     * ({@code 0x13} / {@code 0x0213} / {@code 0xE100}) and 1-byte {@code 0x36} {@link #VK_RSHIFT}
     * ({@code 0xA1}) never carry {@code 0xE0}.
     */
    public static boolean isDefaultExtendedVk(int vkCode) {
        if (neverCarriesExtendedE0(vkCode)) {
            return false;
        }
        int baseVk = vkCode & KEY_EDGE_VK_MASK;
        if (hasValidExtendedE0HighBits(vkCode)) {
            return baseVk != 0;
        }
        switch (baseVk) {
            case VK_CANCEL:
            case VK_PRIOR:
            case VK_NEXT:
            case VK_END:
            case VK_HOME:
            case VK_LEFT:
            case VK_UP:
            case VK_RIGHT:
            case VK_DOWN:
            case VK_SNAPSHOT:
            case VK_INSERT:
            case VK_DELETE:
            case VK_LWIN:
            case VK_RWIN:
            case VK_APPS:
            case VK_DIVIDE:
            case VK_NUMLOCK:
            case VK_RCONTROL:
            case VK_RMENU:
            case VK_BROWSER_BACK:
            case VK_BROWSER_FORWARD:
            case VK_BROWSER_REFRESH:
            case VK_BROWSER_STOP:
            case VK_BROWSER_SEARCH:
            case VK_BROWSER_FAVORITES:
            case VK_BROWSER_HOME:
            case VK_VOLUME_MUTE:
            case VK_VOLUME_DOWN:
            case VK_VOLUME_UP:
            case VK_MEDIA_NEXT_TRACK:
            case VK_MEDIA_PREV_TRACK:
            case VK_MEDIA_STOP:
            case VK_MEDIA_PLAY_PAUSE:
            case VK_LAUNCH_MAIL:
            case VK_LAUNCH_MEDIA_SELECT:
            case VK_LAUNCH_APP1:
            case VK_LAUNCH_APP2:
                return true;
            default:
                return false;
        }
    }
}
