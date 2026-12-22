package com.limelight.utils;

import java.util.Arrays;

/**
 * Linux evdev scancode constants ({@code linux/input-event-codes.h}) and lookup tables
 * mapping scancodes to Win32 Virtual-Key codes and PS/2 Set 1 {@code E0} extended flags.
 */
public class LinuxScancodeToVkTable extends WindowsVkConstants {
    public static final int KEY_RESERVED = 0;
    public static final int KEY_ESC = 1;
    public static final int KEY_1 = 2;
    public static final int KEY_2 = 3;
    public static final int KEY_3 = 4;
    public static final int KEY_4 = 5;
    public static final int KEY_5 = 6;
    public static final int KEY_6 = 7;
    public static final int KEY_7 = 8;
    public static final int KEY_8 = 9;
    public static final int KEY_9 = 10;
    public static final int KEY_0 = 11;
    public static final int KEY_MINUS = 12;
    public static final int KEY_EQUAL = 13;
    public static final int KEY_BACKSPACE = 14;
    public static final int KEY_TAB = 15;
    public static final int KEY_Q = 16;
    public static final int KEY_W = 17;
    public static final int KEY_E = 18;
    public static final int KEY_R = 19;
    public static final int KEY_T = 20;
    public static final int KEY_Y = 21;
    public static final int KEY_U = 22;
    public static final int KEY_I = 23;
    public static final int KEY_O = 24;
    public static final int KEY_P = 25;
    public static final int KEY_LEFTBRACE = 26;
    public static final int KEY_RIGHTBRACE = 27;
    public static final int KEY_ENTER = 28;
    public static final int KEY_LEFTCTRL = 29;
    public static final int KEY_A = 30;
    public static final int KEY_S = 31;
    public static final int KEY_D = 32;
    public static final int KEY_F = 33;
    public static final int KEY_G = 34;
    public static final int KEY_H = 35;
    public static final int KEY_J = 36;
    public static final int KEY_K = 37;
    public static final int KEY_L = 38;
    public static final int KEY_SEMICOLON = 39;
    public static final int KEY_APOSTROPHE = 40;
    public static final int KEY_GRAVE = 41;
    public static final int KEY_LEFTSHIFT = 42;
    public static final int KEY_BACKSLASH = 43;
    public static final int KEY_Z = 44;
    public static final int KEY_X = 45;
    public static final int KEY_C = 46;
    public static final int KEY_V = 47;
    public static final int KEY_B = 48;
    public static final int KEY_N = 49;
    public static final int KEY_M = 50;
    public static final int KEY_COMMA = 51;
    public static final int KEY_DOT = 52;
    public static final int KEY_SLASH = 53;
    public static final int KEY_RIGHTSHIFT = 54;
    public static final int KEY_KPASTERISK = 55;
    public static final int KEY_LEFTALT = 56;
    public static final int KEY_SPACE = 57;
    public static final int KEY_CAPSLOCK = 58;
    public static final int KEY_F1 = 59;
    public static final int KEY_F2 = 60;
    public static final int KEY_F3 = 61;
    public static final int KEY_F4 = 62;
    public static final int KEY_F5 = 63;
    public static final int KEY_F6 = 64;
    public static final int KEY_F7 = 65;
    public static final int KEY_F8 = 66;
    public static final int KEY_F9 = 67;
    public static final int KEY_F10 = 68;
    public static final int KEY_NUMLOCK = 69;
    public static final int KEY_SCROLLLOCK = 70;
    public static final int KEY_KP7 = 71;
    public static final int KEY_KP8 = 72;
    public static final int KEY_KP9 = 73;
    public static final int KEY_KPMINUS = 74;
    public static final int KEY_KP4 = 75;
    public static final int KEY_KP5 = 76;
    public static final int KEY_KP6 = 77;
    public static final int KEY_KPPLUS = 78;
    public static final int KEY_KP1 = 79;
    public static final int KEY_KP2 = 80;
    public static final int KEY_KP3 = 81;
    public static final int KEY_KP0 = 82;
    public static final int KEY_KPDOT = 83;
    public static final int KEY_ZENKAKUHANKAKU = 85;
    public static final int KEY_102ND = 86;
    public static final int KEY_F11 = 87;
    public static final int KEY_F12 = 88;
    public static final int KEY_RO = 89;
    public static final int KEY_KATAKANA = 90;
    public static final int KEY_HIRAGANA = 91;
    public static final int KEY_HENKAN = 92;
    public static final int KEY_KATAKANAHIRAGANA = 93;
    public static final int KEY_MUHENKAN = 94;
    public static final int KEY_KPJPCOMMA = 95;
    public static final int KEY_KPENTER = 96;
    public static final int KEY_RIGHTCTRL = 97;
    public static final int KEY_KPSLASH = 98;
    public static final int KEY_SYSRQ = 99;
    public static final int KEY_RIGHTALT = 100;
    public static final int KEY_LINEFEED = 101;
    public static final int KEY_HOME = 102;
    public static final int KEY_UP = 103;
    public static final int KEY_PAGEUP = 104;
    public static final int KEY_LEFT = 105;
    public static final int KEY_RIGHT = 106;
    public static final int KEY_END = 107;
    public static final int KEY_DOWN = 108;
    public static final int KEY_PAGEDOWN = 109;
    public static final int KEY_INSERT = 110;
    public static final int KEY_DELETE = 111;
    public static final int KEY_MUTE = 113;
    public static final int KEY_VOLUMEDOWN = 114;
    public static final int KEY_VOLUMEUP = 115;
    public static final int KEY_KPEQUAL = 117;
    public static final int KEY_PAUSE = 119;
    public static final int KEY_KPCOMMA = 121;
    public static final int KEY_HANGEUL = 122;
    public static final int KEY_HANGUEL = KEY_HANGEUL;
    public static final int KEY_HANJA = 123;
    public static final int KEY_YEN = 124;
    public static final int KEY_LEFTMETA = 125;
    public static final int KEY_RIGHTMETA = 126;
    public static final int KEY_COMPOSE = 127;
    public static final int KEY_STOP = 128;
    public static final int KEY_FIND = 136;
    public static final int KEY_HELP = 138;
    public static final int KEY_MENU = 139;
    public static final int KEY_CALC = 140;
    public static final int KEY_SLEEP = 142;
    public static final int KEY_FILE = 144;
    public static final int KEY_WWW = 150;
    public static final int KEY_MAIL = 155;
    public static final int KEY_BOOKMARKS = 156;
    public static final int KEY_COMPUTER = 157;
    public static final int KEY_BACK = 158;
    public static final int KEY_FORWARD = 159;
    public static final int KEY_NEXTSONG = 163;
    public static final int KEY_PLAYPAUSE = 164;
    public static final int KEY_PREVIOUSSONG = 165;
    public static final int KEY_STOPCD = 166;
    public static final int KEY_HOMEPAGE = 172;
    public static final int KEY_REFRESH = 173;
    public static final int KEY_F13 = 183;
    public static final int KEY_F14 = 184;
    public static final int KEY_F15 = 185;
    public static final int KEY_F16 = 186;
    public static final int KEY_F17 = 187;
    public static final int KEY_F18 = 188;
    public static final int KEY_F19 = 189;
    public static final int KEY_F20 = 190;
    public static final int KEY_F21 = 191;
    public static final int KEY_F22 = 192;
    public static final int KEY_F23 = 193;
    public static final int KEY_F24 = 194;
    public static final int KEY_PLAY = 207;
    public static final int KEY_PRINT = 210;
    public static final int KEY_EMAIL = 215;
    public static final int KEY_SEARCH = 217;
    public static final int KEY_CANCEL = 223;
    public static final int KEY_MEDIA = 226;
    public static final int KEY_CLEAR = 0x163;
    public static final int KEY_FAVORITES = 0x16c;
    public static final int KEY_BREAK = 0x19b;
    public static final int KEY_CONTEXT_MENU = 0x1b6;

    public static final int KEY_MIN_INTERESTING = KEY_MUTE;
    public static final int KEY_MAX = 0x2ff;
    public static final int KEY_CNT = KEY_MAX + 1;

    private static final int[] LINUX_TO_WINDOWS_VK = new int[KEY_CNT];
    private static final boolean[] EXTENDED_SCANCODES = new boolean[KEY_CNT];

    static {
        Arrays.fill(LINUX_TO_WINDOWS_VK, -1);

        LINUX_TO_WINDOWS_VK[KEY_ESC] = VK_ESCAPE;
        LINUX_TO_WINDOWS_VK[KEY_1] = VK_1;
        LINUX_TO_WINDOWS_VK[KEY_2] = VK_2;
        LINUX_TO_WINDOWS_VK[KEY_3] = VK_3;
        LINUX_TO_WINDOWS_VK[KEY_4] = VK_4;
        LINUX_TO_WINDOWS_VK[KEY_5] = VK_5;
        LINUX_TO_WINDOWS_VK[KEY_6] = VK_6;
        LINUX_TO_WINDOWS_VK[KEY_7] = VK_7;
        LINUX_TO_WINDOWS_VK[KEY_8] = VK_8;
        LINUX_TO_WINDOWS_VK[KEY_9] = VK_9;
        LINUX_TO_WINDOWS_VK[KEY_0] = VK_0;
        LINUX_TO_WINDOWS_VK[KEY_MINUS] = VK_OEM_MINUS;
        LINUX_TO_WINDOWS_VK[KEY_EQUAL] = VK_OEM_PLUS;
        LINUX_TO_WINDOWS_VK[KEY_BACKSPACE] = VK_BACK;
        LINUX_TO_WINDOWS_VK[KEY_TAB] = VK_TAB;
        LINUX_TO_WINDOWS_VK[KEY_Q] = VK_Q;
        LINUX_TO_WINDOWS_VK[KEY_W] = VK_W;
        LINUX_TO_WINDOWS_VK[KEY_E] = VK_E;
        LINUX_TO_WINDOWS_VK[KEY_R] = VK_R;
        LINUX_TO_WINDOWS_VK[KEY_T] = VK_T;
        LINUX_TO_WINDOWS_VK[KEY_Y] = VK_Y;
        LINUX_TO_WINDOWS_VK[KEY_U] = VK_U;
        LINUX_TO_WINDOWS_VK[KEY_I] = VK_I;
        LINUX_TO_WINDOWS_VK[KEY_O] = VK_O;
        LINUX_TO_WINDOWS_VK[KEY_P] = VK_P;
        LINUX_TO_WINDOWS_VK[KEY_LEFTBRACE] = VK_OEM_4;
        LINUX_TO_WINDOWS_VK[KEY_RIGHTBRACE] = VK_OEM_6;
        LINUX_TO_WINDOWS_VK[KEY_ENTER] = VK_RETURN;
        LINUX_TO_WINDOWS_VK[KEY_A] = VK_A;
        LINUX_TO_WINDOWS_VK[KEY_S] = VK_S;
        LINUX_TO_WINDOWS_VK[KEY_D] = VK_D;
        LINUX_TO_WINDOWS_VK[KEY_F] = VK_F;
        LINUX_TO_WINDOWS_VK[KEY_G] = VK_G;
        LINUX_TO_WINDOWS_VK[KEY_H] = VK_H;
        LINUX_TO_WINDOWS_VK[KEY_J] = VK_J;
        LINUX_TO_WINDOWS_VK[KEY_K] = VK_K;
        LINUX_TO_WINDOWS_VK[KEY_L] = VK_L;
        LINUX_TO_WINDOWS_VK[KEY_SEMICOLON] = VK_OEM_1;
        LINUX_TO_WINDOWS_VK[KEY_APOSTROPHE] = VK_OEM_7;
        LINUX_TO_WINDOWS_VK[KEY_GRAVE] = VK_OEM_3;
        LINUX_TO_WINDOWS_VK[KEY_LEFTCTRL] = VK_LCONTROL;
        LINUX_TO_WINDOWS_VK[KEY_RIGHTCTRL] = VK_RCONTROL;
        LINUX_TO_WINDOWS_VK[KEY_LEFTSHIFT] = VK_LSHIFT;
        LINUX_TO_WINDOWS_VK[KEY_RIGHTSHIFT] = VK_RSHIFT;
        LINUX_TO_WINDOWS_VK[KEY_LEFTALT] = VK_LMENU;
        LINUX_TO_WINDOWS_VK[KEY_RIGHTALT] = VK_RMENU;
        LINUX_TO_WINDOWS_VK[KEY_LEFTMETA] = VK_LWIN;
        LINUX_TO_WINDOWS_VK[KEY_RIGHTMETA] = VK_RWIN;
        LINUX_TO_WINDOWS_VK[KEY_BACKSLASH] = VK_OEM_5;
        LINUX_TO_WINDOWS_VK[KEY_Z] = VK_Z;
        LINUX_TO_WINDOWS_VK[KEY_X] = VK_X;
        LINUX_TO_WINDOWS_VK[KEY_C] = VK_C;
        LINUX_TO_WINDOWS_VK[KEY_V] = VK_V;
        LINUX_TO_WINDOWS_VK[KEY_B] = VK_B;
        LINUX_TO_WINDOWS_VK[KEY_N] = VK_N;
        LINUX_TO_WINDOWS_VK[KEY_M] = VK_M;
        LINUX_TO_WINDOWS_VK[KEY_COMMA] = VK_OEM_COMMA;
        LINUX_TO_WINDOWS_VK[KEY_DOT] = VK_OEM_PERIOD;
        LINUX_TO_WINDOWS_VK[KEY_SLASH] = VK_OEM_2;
        LINUX_TO_WINDOWS_VK[KEY_KPASTERISK] = VK_MULTIPLY;
        LINUX_TO_WINDOWS_VK[KEY_SPACE] = VK_SPACE;
        LINUX_TO_WINDOWS_VK[KEY_CAPSLOCK] = VK_CAPITAL;

        for (int i = 0; i < 10; i++) {
            LINUX_TO_WINDOWS_VK[KEY_F1 + i] = VK_F1 + i;
        }
        LINUX_TO_WINDOWS_VK[KEY_F11] = VK_F11;
        LINUX_TO_WINDOWS_VK[KEY_F12] = VK_F12;
        for (int i = 0; i < 12; i++) {
            LINUX_TO_WINDOWS_VK[KEY_F13 + i] = VK_F13 + i;
        }

        LINUX_TO_WINDOWS_VK[KEY_KPENTER] = VK_RETURN;
        LINUX_TO_WINDOWS_VK[KEY_KPSLASH] = VK_DIVIDE;
        LINUX_TO_WINDOWS_VK[KEY_SYSRQ] = VK_SNAPSHOT;
        LINUX_TO_WINDOWS_VK[KEY_PRINT] = VK_SNAPSHOT;
        LINUX_TO_WINDOWS_VK[KEY_SCROLLLOCK] = VK_SCROLL;
        LINUX_TO_WINDOWS_VK[KEY_PAUSE] = VK_PAUSE;
        LINUX_TO_WINDOWS_VK[KEY_BREAK] = VK_PAUSE;
        LINUX_TO_WINDOWS_VK[KEY_INSERT] = VK_INSERT;
        LINUX_TO_WINDOWS_VK[KEY_HOME] = VK_HOME;
        LINUX_TO_WINDOWS_VK[KEY_PAGEUP] = VK_PRIOR;
        LINUX_TO_WINDOWS_VK[KEY_DELETE] = VK_DELETE;
        LINUX_TO_WINDOWS_VK[KEY_END] = VK_END;
        LINUX_TO_WINDOWS_VK[KEY_PAGEDOWN] = VK_NEXT;
        LINUX_TO_WINDOWS_VK[KEY_RIGHT] = VK_RIGHT;
        LINUX_TO_WINDOWS_VK[KEY_LEFT] = VK_LEFT;
        LINUX_TO_WINDOWS_VK[KEY_DOWN] = VK_DOWN;
        LINUX_TO_WINDOWS_VK[KEY_UP] = VK_UP;
        LINUX_TO_WINDOWS_VK[KEY_NUMLOCK] = VK_NUMLOCK;
        LINUX_TO_WINDOWS_VK[KEY_KP7] = VK_NUMPAD7;
        LINUX_TO_WINDOWS_VK[KEY_KP8] = VK_NUMPAD8;
        LINUX_TO_WINDOWS_VK[KEY_KP9] = VK_NUMPAD9;
        LINUX_TO_WINDOWS_VK[KEY_KPMINUS] = VK_SUBTRACT;
        LINUX_TO_WINDOWS_VK[KEY_KP4] = VK_NUMPAD4;
        LINUX_TO_WINDOWS_VK[KEY_KP5] = VK_NUMPAD5;
        LINUX_TO_WINDOWS_VK[KEY_KP6] = VK_NUMPAD6;
        LINUX_TO_WINDOWS_VK[KEY_KPPLUS] = VK_ADD;
        LINUX_TO_WINDOWS_VK[KEY_KP1] = VK_NUMPAD1;
        LINUX_TO_WINDOWS_VK[KEY_KP2] = VK_NUMPAD2;
        LINUX_TO_WINDOWS_VK[KEY_KP3] = VK_NUMPAD3;
        LINUX_TO_WINDOWS_VK[KEY_KP0] = VK_NUMPAD0;
        LINUX_TO_WINDOWS_VK[KEY_KPDOT] = VK_DECIMAL;
        LINUX_TO_WINDOWS_VK[KEY_102ND] = VK_OEM_102;
        LINUX_TO_WINDOWS_VK[KEY_COMPOSE] = VK_APPS;
        LINUX_TO_WINDOWS_VK[KEY_MENU] = VK_APPS;
        LINUX_TO_WINDOWS_VK[KEY_CONTEXT_MENU] = VK_APPS;
        LINUX_TO_WINDOWS_VK[KEY_CLEAR] = VK_CLEAR;
        LINUX_TO_WINDOWS_VK[KEY_SLEEP] = VK_SLEEP;
        LINUX_TO_WINDOWS_VK[KEY_HELP] = VK_HELP;
        LINUX_TO_WINDOWS_VK[KEY_HANGEUL] = VK_HANGUL;
        LINUX_TO_WINDOWS_VK[KEY_HANJA] = VK_HANJA;

        // Multimedia, volume, and browser keys
        LINUX_TO_WINDOWS_VK[KEY_MUTE] = VK_VOLUME_MUTE;
        LINUX_TO_WINDOWS_VK[KEY_VOLUMEDOWN] = VK_VOLUME_DOWN;
        LINUX_TO_WINDOWS_VK[KEY_VOLUMEUP] = VK_VOLUME_UP;
        LINUX_TO_WINDOWS_VK[KEY_NEXTSONG] = VK_MEDIA_NEXT_TRACK;
        LINUX_TO_WINDOWS_VK[KEY_PREVIOUSSONG] = VK_MEDIA_PREV_TRACK;
        LINUX_TO_WINDOWS_VK[KEY_STOPCD] = VK_MEDIA_STOP;
        LINUX_TO_WINDOWS_VK[KEY_PLAYPAUSE] = VK_MEDIA_PLAY_PAUSE;
        LINUX_TO_WINDOWS_VK[KEY_PLAY] = VK_PLAY;
        LINUX_TO_WINDOWS_VK[KEY_BACK] = VK_BROWSER_BACK;
        LINUX_TO_WINDOWS_VK[KEY_FORWARD] = VK_BROWSER_FORWARD;
        LINUX_TO_WINDOWS_VK[KEY_REFRESH] = VK_BROWSER_REFRESH;
        LINUX_TO_WINDOWS_VK[KEY_STOP] = VK_BROWSER_STOP;
        LINUX_TO_WINDOWS_VK[KEY_SEARCH] = VK_BROWSER_SEARCH;
        LINUX_TO_WINDOWS_VK[KEY_FIND] = VK_BROWSER_SEARCH;
        LINUX_TO_WINDOWS_VK[KEY_BOOKMARKS] = VK_BROWSER_FAVORITES;
        LINUX_TO_WINDOWS_VK[KEY_FAVORITES] = VK_BROWSER_FAVORITES;
        LINUX_TO_WINDOWS_VK[KEY_HOMEPAGE] = VK_BROWSER_HOME;
        LINUX_TO_WINDOWS_VK[KEY_WWW] = VK_BROWSER_HOME;
        LINUX_TO_WINDOWS_VK[KEY_MAIL] = VK_LAUNCH_MAIL;
        LINUX_TO_WINDOWS_VK[KEY_EMAIL] = VK_LAUNCH_MAIL;
        LINUX_TO_WINDOWS_VK[KEY_MEDIA] = VK_LAUNCH_MEDIA_SELECT;
        LINUX_TO_WINDOWS_VK[KEY_COMPUTER] = VK_LAUNCH_APP1;
        LINUX_TO_WINDOWS_VK[KEY_FILE] = VK_LAUNCH_APP1;
        LINUX_TO_WINDOWS_VK[KEY_CALC] = VK_LAUNCH_APP2;

        int[] extendedList = new int[] {
                KEY_KPENTER, KEY_RIGHTCTRL, KEY_KPSLASH, KEY_SYSRQ, KEY_PRINT, KEY_RIGHTALT,
                KEY_HOME, KEY_UP, KEY_PAGEUP, KEY_LEFT, KEY_RIGHT, KEY_END, KEY_DOWN,
                KEY_PAGEDOWN, KEY_INSERT, KEY_DELETE, KEY_LEFTMETA, KEY_RIGHTMETA,
                KEY_COMPOSE, KEY_MENU, KEY_CONTEXT_MENU, KEY_NUMLOCK,
                KEY_MUTE, KEY_VOLUMEDOWN, KEY_VOLUMEUP, KEY_NEXTSONG, KEY_PREVIOUSSONG,
                KEY_STOPCD, KEY_PLAYPAUSE, KEY_BACK, KEY_FORWARD, KEY_REFRESH, KEY_STOP,
                KEY_SEARCH, KEY_FIND, KEY_BOOKMARKS, KEY_FAVORITES, KEY_HOMEPAGE, KEY_WWW,
                KEY_MAIL, KEY_EMAIL, KEY_MEDIA, KEY_COMPUTER, KEY_FILE, KEY_CALC
        };
        for (int code : extendedList) {
            EXTENDED_SCANCODES[code] = true;
        }
    }

    protected LinuxScancodeToVkTable() {
    }

    public static int lookupWindowsVk(int linuxKeyCode) {
        if (linuxKeyCode >= 0 && linuxKeyCode < KEY_CNT) {
            return LINUX_TO_WINDOWS_VK[linuxKeyCode];
        }
        return -1;
    }

    public static void overrideWindowsVk(int linuxKeyCode, int windowsKeyCode) {
        if (linuxKeyCode >= 0 && linuxKeyCode < KEY_CNT) {
            LINUX_TO_WINDOWS_VK[linuxKeyCode] = windowsKeyCode;
        }
    }

    public static boolean isExtendedLinuxScancode(int linuxKeyCode) {
        return linuxKeyCode >= 0 && linuxKeyCode < KEY_CNT && EXTENDED_SCANCODES[linuxKeyCode];
    }

    /**
     * Returns true when {@code linuxKeyCode} originates from the physical non-extended
     * PS/2 Set 1 numeric keypad cluster ({@code KP0..KP9}, {@code KPDOT}).
     */
    public static boolean isPhysicalNumpadClusterScancode(int linuxKeyCode) {
        switch (linuxKeyCode) {
            case KEY_KP7:
            case KEY_KP8:
            case KEY_KP9:
            case KEY_KP4:
            case KEY_KP5:
            case KEY_KP6:
            case KEY_KP1:
            case KEY_KP2:
            case KEY_KP3:
            case KEY_KP0:
            case KEY_KPDOT:
                return true;
            default:
                return false;
        }
    }
}
