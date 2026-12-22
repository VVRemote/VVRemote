package com.limelight.binding.input;

import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.utils.WindowsVkConstants;

/**
 * 8-bit independent Left/Right hardware modifier state machine with dedicated remapped
 * {@code RightAlt-as-Meta} and {@code Back-as-Meta} bits.
 *
 * <p>Prevents releasing {@code LSHIFT} while {@code RSHIFT} is still held (or vice versa)
 * from prematurely clearing {@link KeyboardPacket#MODIFIER_SHIFT} on the wire.</p>
 */
public final class KeyboardModifierStateTracker {

    public static final int BIT_LSHIFT = 1 << 0; // 0x01
    public static final int BIT_RSHIFT = 1 << 1; // 0x02
    public static final int BIT_LCTRL  = 1 << 2; // 0x04
    public static final int BIT_RCTRL  = 1 << 3; // 0x08
    public static final int BIT_LALT   = 1 << 4; // 0x10
    public static final int BIT_RALT   = 1 << 5; // 0x20
    public static final int BIT_LMETA  = 1 << 6; // 0x40
    public static final int BIT_RMETA  = 1 << 7; // 0x80

    private static final int BIT_REMAPPED_RALT_META = 1 << 8;
    private static final int BIT_REMAPPED_BACK_META = 1 << 9;

    private int stateMask;

    public synchronized void updateForVk(short keyMapOrVk, boolean down) {
        int bit = vkToBit(keyMapOrVk & 0xFF);
        if (bit == 0) {
            return;
        }
        if (down) {
            stateMask |= bit;
        } else {
            stateMask &= ~bit;
        }
    }

    public synchronized void updateRightAltAsMeta(boolean down) {
        if (down) {
            stateMask |= BIT_REMAPPED_RALT_META;
        } else {
            stateMask &= ~BIT_REMAPPED_RALT_META;
        }
    }

    public synchronized void updateBackAsMeta(boolean down) {
        if (down) {
            stateMask |= BIT_REMAPPED_BACK_META;
        } else {
            stateMask &= ~BIT_REMAPPED_BACK_META;
        }
    }

    public synchronized int get8BitMask() {
        int base = stateMask & 0xFF;
        if ((stateMask & (BIT_REMAPPED_RALT_META | BIT_REMAPPED_BACK_META)) != 0) {
            base |= BIT_LMETA;
        }
        return base;
    }

    public synchronized byte getWireModifierFlags() {
        int m = stateMask;
        byte wire = 0;
        if ((m & (BIT_LSHIFT | BIT_RSHIFT)) != 0) {
            wire |= KeyboardPacket.MODIFIER_SHIFT;
        }
        if ((m & (BIT_LCTRL | BIT_RCTRL)) != 0) {
            wire |= KeyboardPacket.MODIFIER_CTRL;
        }
        if ((m & (BIT_LALT | BIT_RALT)) != 0) {
            wire |= KeyboardPacket.MODIFIER_ALT;
        }
        if ((m & (BIT_LMETA | BIT_RMETA | BIT_REMAPPED_RALT_META | BIT_REMAPPED_BACK_META)) != 0) {
            wire |= KeyboardPacket.MODIFIER_META;
        }
        return wire;
    }

    public synchronized boolean isCtrlHeld() {
        return (stateMask & (BIT_LCTRL | BIT_RCTRL)) != 0;
    }

    public synchronized boolean isShiftHeld() {
        return (stateMask & (BIT_LSHIFT | BIT_RSHIFT)) != 0;
    }

    public synchronized boolean isAltHeld() {
        return (stateMask & (BIT_LALT | BIT_RALT)) != 0;
    }

    public synchronized boolean isMetaHeld() {
        return (stateMask & (BIT_LMETA | BIT_RMETA | BIT_REMAPPED_RALT_META | BIT_REMAPPED_BACK_META)) != 0;
    }

    public synchronized void clear() {
        stateMask = 0;
    }

    public static int vkToBit(int vk) {
        switch (vk & 0xFF) {
            case WindowsVkConstants.VK_LSHIFT:
            case WindowsVkConstants.VK_SHIFT:
                return BIT_LSHIFT;
            case WindowsVkConstants.VK_RSHIFT:
                return BIT_RSHIFT;
            case WindowsVkConstants.VK_LCONTROL:
            case WindowsVkConstants.VK_CONTROL:
                return BIT_LCTRL;
            case WindowsVkConstants.VK_RCONTROL:
                return BIT_RCTRL;
            case WindowsVkConstants.VK_LMENU:
            case WindowsVkConstants.VK_MENU:
                return BIT_LALT;
            case WindowsVkConstants.VK_RMENU:
                return BIT_RALT;
            case WindowsVkConstants.VK_LWIN:
                return BIT_LMETA;
            case WindowsVkConstants.VK_RWIN:
                return BIT_RMETA;
            default:
                return 0;
        }
    }
}
