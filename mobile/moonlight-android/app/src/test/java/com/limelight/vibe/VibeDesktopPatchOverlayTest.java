package com.limelight.vibe;

import static org.junit.Assert.*;
import org.junit.Test;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

public class VibeDesktopPatchOverlayTest {
    @Test
    public void boundedGeometryAndExactLayout() {
        int[] rect = new int[6];
        byte[] payload = new byte[12 + 4 * 16 * 12];
        ByteBuffer b = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN);
        for (int n : new int[] {16, 12, 500, 60, 65535, 4096}) b.putShort((short) n);
        assertTrue(VibeDesktopPatchOverlay.parse(payload, payload.length, rect));
        assertArrayEquals(new int[] {16, 12, 500, 60, 65535, 4096}, rect);
        assertFalse(VibeDesktopPatchOverlay.parse(payload, payload.length-4, rect));
        b.putShort(8, (short) 500);
        assertFalse(VibeDesktopPatchOverlay.parse(payload, payload.length, rect));
        b.putShort(8, (short) 600);
        b.putShort(0, (short) 65535);
        assertFalse(VibeDesktopPatchOverlay.parse(payload, payload.length, rect));
    }

    @Test
    public void patchesNeverReachDecoderOrLtrConfirmation() {
        VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest((handle, data, meta) -> {
            meta[0] = -1;
            meta[1] = 10;
            meta[2] = 0;
            meta[3] = -1;
            return 16;
        });
        try {
            VibeVideoReceiveLoop loop = new VibeVideoReceiveLoop((h, t, l, f) -> {
                throw new AssertionError("unexpected LTR");
            });
            assertEquals(2, loop.drainAvailableFramesOnce(1, (t, f, flag, slot, data, length) -> {
                throw new AssertionError("patch submitted as AVC");
            }, new VibeQuicNativeBridge.AdaptiveVideoFrameBuffer(), new int[4], 2));
        } finally {
            VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest(null);
        }
    }
}
