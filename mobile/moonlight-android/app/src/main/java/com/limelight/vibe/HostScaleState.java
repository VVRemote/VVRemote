package com.limelight.vibe;

import androidx.annotation.Nullable;

import java.util.Arrays;

/** Read-back from Windows. The output id changes when the active monitor is replaced. */
public final class HostScaleState {
    public static final int QUERY = 0;
    public static final int FOLLOW = -1;
    private static final int[] STEPS = {100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500};

    public final int current, original, maximum, output, width, height;
    public final boolean virtual, applied;

    private HostScaleState(long packed, int width, int height) {
        boolean valid = width > 0 && height > 0 && width <= 65535 && height <= 65535;
        this.width = valid ? width : 0;
        this.height = valid ? height : 0;
        current = (int) (packed & 1023);
        original = (int) ((packed >>> 10) & 1023);
        maximum = (int) ((packed >>> 20) & 1023);
        virtual = (packed & (1L << 30)) != 0;
        applied = (packed & (1L << 31)) != 0;
        output = (int) (packed >>> 32);
    }

    @Nullable public static HostScaleState unpack(long packed) {
        return unpack(packed, 0, 0);
    }

    @Nullable public static HostScaleState unpack(long packed, int width, int height) {
        HostScaleState result = new HostScaleState(packed, width, height);
        return result.output != 0 && result.supports(result.current) && result.supports(result.original)
                && result.supports(result.maximum) ? result : null;
    }

    // A physical monitor can legitimately be scaled to a different stream
    // size. A virtual monitor must confirm the requested desktop in pixels.
    public boolean matchesOutput(boolean expectVirtual, int targetWidth, int targetHeight) {
        return applied && virtual == expectVirtual && (!virtual
                || (width > 0 && height > 0 && width == targetWidth && height == targetHeight));
    }

    public int[] options() {
        return Arrays.copyOf(STEPS, Arrays.binarySearch(STEPS, maximum) + 1);
    }

    public boolean supports(int percent) {
        return percent <= maximum && Arrays.binarySearch(STEPS, percent) >= 0;
    }

    public int adjacent(int step) {
        int index = Arrays.binarySearch(STEPS, current) + step;
        return index < 0 || index >= STEPS.length || STEPS[index] > maximum ? current : STEPS[index];
    }

    public boolean confirms(int wanted, int expectedOutput) {
        return applied && output == expectedOutput && (wanted == FOLLOW ? current == original : current == wanted);
    }
}
