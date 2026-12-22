package com.limelight.utils;

/**
 * Thin facade preserving full source and binary compatibility for callers referencing
 * {@code KeyMapper.VK_*}, {@code KeyMapper.KEY_*}, {@link #getWindowsKeyCode(int)},
 * and {@link #setKeyMapping(int, int)}.
 */
public class KeyMapper extends LinuxScancodeToVkTable {

    public static int getWindowsKeyCode(int linuxKeyCode) {
        return lookupWindowsVk(linuxKeyCode);
    }

    public static void setKeyMapping(int linuxKeyCode, int windowsKeyCode) {
        overrideWindowsVk(linuxKeyCode, windowsKeyCode);
    }

    public static boolean isExtendedScancode(int linuxKeyCode) {
        return isExtendedLinuxScancode(linuxKeyCode);
    }
}
