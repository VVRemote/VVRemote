package com.limelight.binding.input.virtual_controller;

import static com.limelight.binding.input.virtual_controller.VirtualControllerElement.*;

/** Size the original 128 x 72 layout by available width and physical touch size.
 * Unused vertical space is split between the upper, middle and lower clusters. */
final class GamepadGeometry {
    final int screenWidth, screenHeight, gridHeight, rightOffset;

    GamepadGeometry(int width, int height, float density) {
        screenWidth = width;
        screenHeight = height;
        // Cap the face buttons at 64dp and sticks at 166dp on large tablets.
        // Small phones keep as much as possible of a 46dp touch target.
        float preferred = Math.max(height * .86f, Math.min(height * .94f, 332f * density));
        gridHeight = Math.max(1, Math.round(Math.min(Math.min(preferred, 460f * density), width * 72f / 118f)));
        rightOffset = width - units(128);
    }

    int units(int n) { return (int)(gridHeight / 72f * n); }

    int x(int id, int original, int width) {
        switch (id) {
            case EID_TOUCHPAD:
            case EID_GDB: return (screenWidth - width) / 2;
            case EID_LSB:
            case EID_BACK: return units(36);
            case EID_RSB:
            case EID_START: return screenWidth - units(36) - width;
            default: return Math.max(0,Math.min(original, screenWidth - width));
        }
    }

    int y(int id, int original, int height) {
        int slack = screenHeight - gridHeight;
        if (id == EID_LSB || id == EID_RSB) original = units(51);
        float shift = original < units(31) ? .22f : original <= units(40) ? .5f : .90f;
        return Math.max(0, Math.min(original + Math.round(slack * shift), screenHeight - height));
    }

    void add(VirtualController controller, VirtualControllerElement element, int x, int y, int w, int h) {
        controller.addElement(element, x(element.elementId, x, w), y(element.elementId, y, h), w, h);
    }
}
