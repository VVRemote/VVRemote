package com.limelight.binding.video;

import static org.junit.Assert.*;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import org.junit.Test;

public class VspPresenterTest {
    @Test
    public void groupStaysOnExactDecodedFrameEvenWhenCodecDropsOutput() {
        VspDesktopLayers cache = new VspDesktopLayers();
        byte[] update = new byte[28];
        ByteBuffer bytes = ByteBuffer.wrap(update).order(ByteOrder.LITTLE_ENDIAN);
        for (int v : new int[] {0, 0, 1, 0, 16, 0, 0, 1, 65535, 65535, 0, 0, 65535, 65534})
            bytes.putShort((short) v);
        cache.noteInput(9000, -2);
        cache.noteInput(9300, -1);
        assertTrue(cache.offer(-1, update, 28));
        assertFalse(cache.consume());
        assertNull(cache.active());
        cache.video(9300);
        assertNotNull(cache.active());
        assertEquals(1, cache.active().layout.moveCount);
        cache.video(9333);
        assertNull(cache.active());
        for (int i = 0; i < 10000; ++i) {
            cache.noteInput(10000 + i, i);
            assertTrue(cache.offer(i, update, 28));
            assertFalse(cache.offer(i, update, 27));
            if ((i & 1) == 0) assertFalse(cache.consume());
            cache.video(10000 + i);
            if ((i & 1) != 0) assertFalse(cache.consume());
            assertEquals(i, cache.active().base);
            assertTrue(cache.active().markSubmitted());
            assertFalse(cache.active().markSubmitted());
        }
        cache.video(9300);
        assertNull(cache.active());
        cache.reset();
        assertNull(cache.active());
    }

    @Test
    public void onlyMovementStripsUseTheLargerDecodeBuffer() {
        final int pixels = 768 * 80, body = 28 + 4 * pixels;
        byte[] update = new byte[12 + body];
        ByteBuffer bytes = ByteBuffer.wrap(update).order(ByteOrder.LITTLE_ENDIAN);
        for (int v : new int[] {0, 1, 1, 0, body, body >> 16, 768, 80, 0, 50000, 65535, 65535,
                0, 1, 65535, 65535, 0, 0, 65535, 65534}) bytes.putShort((short)v);
        update[update.length-1] = (byte) 187;
        assertTrue(update.length <= com.limelight.vibe.VibeQuicNativeBridge.DEFAULT_ADAPTIVE_VIDEO_FRAME_BYTES);
        VspDesktopLayers cache = new VspDesktopLayers();
        cache.noteInput(64000, 42);
        cache.video(64000);
        assertTrue(cache.offer(42, update, update.length));
        assertTrue(cache.consume());
        ByteBuffer plane = cache.active().pixels;
        assertEquals(4 * pixels, plane.remaining());
        assertEquals(187, plane.get(4 * pixels-1) & 255);
        assertFalse(cache.offer(42, update, update.length-1));
        update[6] = 1;
        assertFalse(cache.offer(42, update, update.length));
        update[6] = 0;
        update[4] = 0;
        assertFalse(cache.offer(42, update, update.length));
        byte[] large = new byte[256 * 1024 + 1];
        assertFalse(cache.offer(42, large, large.length));
    }

    @Test
    public void inverseIsMonotoneAndPreservesCenterWithoutMovingTouches() {
        assertEquals(2240, VspFixedCenter.coded(3200));
        assertEquals(1496, VspFixedCenter.coded(2136));
        assertEquals(2688, VspFixedCenter.coded(3840));
        assertEquals(1512, VspFixedCenter.coded(2160));
        for (int w = 240; w <= 4096; w += 2) {
            int cw = VspFixedCenter.coded(w), m = VspFixedCenter.margin(w);
            assertEquals(0, cw & 1);
            float[] points = VspFixedCenter.line(w);
            for (int i = 2; i < points.length; i += 2) {
                assertTrue(points[i] > points[i - 2] && points[i + 1] > points[i - 1]);
                double u = (points[i - 1] + points[i + 1]) * .5 * cw;
                double x = (points[i - 2] + points[i]) * .5 * w;
                assertEquals(VspFixedCenter.expand(w, u), x, .07);
            }
            assertEquals(m, VspFixedCenter.expand(w, m * .5), .00001);
            assertEquals(w / 2., VspFixedCenter.expand(w, cw * .5), .00001);
        }
        float[] mesh = VspFixedCenter.mesh(3200, 2136);
        assertEquals(0, mesh[0], 0);
        assertEquals(1, mesh[mesh.length - 1], 0);
    }

    @Test
    public void onlyRemoveResidualAlignmentPadding() {
        assertEquals(2136f / 2138f, VspGpuPresenter.crop(2136, 2138, 16), 1e-6f);
        assertEquals(1f, VspGpuPresenter.crop(2136, 2136, 16), 0);
        assertEquals(1f, VspGpuPresenter.crop(2136, 1080, 16), 0);
        assertEquals(1f, VspGpuPresenter.crop(2136, 2160, 16), 0);
        assertEquals(1f, VspGpuPresenter.crop(0, 0, 16), 0);
    }
}
