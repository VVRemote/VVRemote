package com.limelight.vibe;

import android.view.MotionEvent;

import com.limelight.nvstream.input.MouseButtonPacket;

/** VSP uses HID bit order (left, right, middle, back, forward). The legacy
 * mouse packet uses one-based indices in left, middle, right order. */
public final class VibeMouseButtons {
    public static final int LEFT = 1;
    public static final int RIGHT = 2;
    public static final int MIDDLE = 4;
    public static final int BACK = 8;
    public static final int FORWARD = 16;

    private VibeMouseButtons() {}

    public static int fromPacketIndex(int index) {
        switch (index) {
            case MouseButtonPacket.BUTTON_LEFT: return LEFT;
            case MouseButtonPacket.BUTTON_RIGHT: return RIGHT;
            case MouseButtonPacket.BUTTON_MIDDLE: return MIDDLE;
            case MouseButtonPacket.BUTTON_X1: return BACK;
            case MouseButtonPacket.BUTTON_X2: return FORWARD;
            default: return 0;
        }
    }

    public static int fromMotionEvent(int state, boolean includeNavigation) {
        int flags = 0;
        if ((state & MotionEvent.BUTTON_PRIMARY) != 0) flags |= LEFT;
        if ((state & (MotionEvent.BUTTON_SECONDARY | MotionEvent.BUTTON_STYLUS_PRIMARY)) != 0) flags |= RIGHT;
        if ((state & (MotionEvent.BUTTON_TERTIARY | MotionEvent.BUTTON_STYLUS_SECONDARY)) != 0) flags |= MIDDLE;
        if (includeNavigation && (state & MotionEvent.BUTTON_BACK) != 0) flags |= BACK;
        if (includeNavigation && (state & MotionEvent.BUTTON_FORWARD) != 0) flags |= FORWARD;
        return flags;
    }
}
