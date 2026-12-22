package com.limelight.vibe;

import static org.junit.Assert.*;

import com.limelight.binding.video.VspDecoderOptions;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.jni.MoonBridge;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class VibeNegotiatedVideoTest {
    private static class Decoder extends VideoDecoderRenderer {
        final List<Integer> units = new ArrayList<>();
        byte[] last, input;
        int type;
        public int setup(int format, int w, int h, int fps) { return 0; }
        public void start() {}
        public void stop() {}
        public void cleanup() {}
        public int getCapabilities() { return 0; }
        public void setHdrMode(boolean on, byte[] meta) {}
        public int submitDecodeUnit(
                byte[] data, int length, int kind, int id, int frame, char latency, long s, long e) {
            units.add(kind);
            input = data;
            last = Arrays.copyOf(data, length);
            type = frame;
            return MoonBridge.DR_OK;
        }
    }

    @Test
    public void planKeepsLogicalSizeIndependentOfVideo() {
        VibeVideoPlan plan = new VibeVideoPlan();
        VibeStreamProfile logical = new VibeStreamProfile(3200, 2136, 14400, 50000);
        plan.setPlan(0, logical);
        assertEquals(1, plan.codec());
        assertEquals(3200, plan.width());
        assertEquals(2136, plan.height());
        plan.setPlan(0x390L | (3200L << 16) | (2136L << 32), logical);
        assertEquals(3, plan.codec());
        assertEquals(2240, plan.width());
        assertEquals(1496, plan.height());
        assertTrue(plan.enabled(VspDecoderOptions.CENTER));
        assertFalse(plan.enabled(VspDecoderOptions.MOVES));
        assertEquals(3200, logical.width);
        assertEquals(MoonBridge.VIDEO_FORMAT_AV1_MAIN8, VspDecoderOptions.format(3));
        assertEquals(MoonBridge.VIDEO_FORMAT_H265, VspDecoderOptions.format(2));
    }

    @Test
    public void sameWindowSwitchUpdatesCodecAndCapabilitiesWhileRetainingLogicalGeometry() {
        VibeVideoPlan plan = new VibeVideoPlan();
        VibeStreamProfile logical = new VibeStreamProfile(3200, 2136, 14400, 100000);
        plan.setPlan((1L << 56) | 0x100L, logical);
        assertTrue((plan.current() & (1L << 56)) != 0);
        long dims = (3200L << 16) | (2136L << 32);
        plan.updateExperiments((1L << 56) | (255L << 48) | dims | 0x390L);
        assertEquals(255, (plan.current() >>> 48) & 255);
        assertEquals(3, plan.codec());
        assertEquals(2240, plan.width());
        assertEquals(1496, plan.height());
        plan.updateExperiments(-1);
        plan.updateExperiments((1920L << 16) | (1080L << 32) | 0x100L);
        assertEquals(3, plan.codec());
        plan.detachPresenter();
        plan.updateExperiments(dims | 0x102L);
        assertEquals(1, plan.codec());
        assertTrue(plan.enabled(VspDecoderOptions.REUSE));
        assertEquals(logical.width, plan.width());
        assertEquals(logical.height, plan.height());
        assertEquals(-1L, VibeQuicNativeBridge.nativeApplyExperiments(0, 0x17F));
    }

    @Test
    public void predictivePayloadCanGoStraightToMediaCodecWithAnExplicitLength() {
        Decoder d = new Decoder();
        for (int codec = 1; codec <= 2; ++codec) {
            VibeAnnexBFrameSplitter parser = new VibeAnnexBFrameSplitter(codec, true);
            byte[] data = {0, 0, 0, 1, (byte) (codec == 1 ? 65 : 2), 1, 23, 0, 0, 3, 1, 42, 99, 99};
            assertEquals(MoonBridge.DR_OK, parser.submitAccessUnit(d, 8, 0, data, 12));
            assertSame(data, d.input);
            assertArrayEquals(Arrays.copyOf(data, 12), d.last);
            assertEquals(MoonBridge.FRAME_TYPE_PFRAME, d.type);
            assertEquals(MoonBridge.DR_NEED_IDR, parser.submitAccessUnit(d, 9, 0, data, 15));
            parser.submitAccessUnit(d, 10, VibeProtocolConstants.VIDEO_FLAG_KEYFRAME, data, 12);
            assertNotSame(data, d.input);
            assertEquals(MoonBridge.FRAME_TYPE_IDR, d.type);
        }
    }

    @Test
    public void av1ObusCannotBeMistakenForAnnexB() {
        Decoder d = new Decoder();
        VibeAnnexBFrameSplitter parser = new VibeAnnexBFrameSplitter(3);
        byte[] bytes = {18, 0, 10, 5, 0, 0, 1, 103, 9};
        parser.submitAccessUnit(d, 1, VibeProtocolConstants.VIDEO_FLAG_KEYFRAME, bytes, bytes.length);
        assertArrayEquals(bytes, d.last);
        assertEquals(MoonBridge.FRAME_TYPE_IDR, d.type);
        parser.submitAccessUnit(d, 2, 0, bytes, bytes.length);
        assertEquals(MoonBridge.FRAME_TYPE_PFRAME, d.type);
        assertEquals(Arrays.asList(MoonBridge.BUFFER_TYPE_PICDATA, MoonBridge.BUFFER_TYPE_PICDATA), d.units);
    }

    @Test
    public void hevcInterPictureDoesNotBecomeAnAvcParameterSet() {
        Decoder d = new Decoder();
        VibeAnnexBFrameSplitter parser = new VibeAnnexBFrameSplitter(2);
        byte[] key = {0, 0, 1, 64, 1, 99, 0, 0, 1, 66, 1, 98, 0, 0, 1, 68, 1, 97, 0, 0, 1, 38, 1, 96};
        parser.submitAccessUnit(d, 7, 0, key, key.length);
        assertEquals(Arrays.asList(MoonBridge.BUFFER_TYPE_VPS, MoonBridge.BUFFER_TYPE_SPS,
                             MoonBridge.BUFFER_TYPE_PPS, MoonBridge.BUFFER_TYPE_PICDATA),
                d.units);
        assertEquals(MoonBridge.FRAME_TYPE_IDR, d.type);
        byte[] p = {0, 0, 0, 1, 8, 1, 66};
        parser.submitAccessUnit(d, 8, 0, p, p.length);
        assertArrayEquals(p, d.last);
        assertEquals(MoonBridge.FRAME_TYPE_PFRAME, d.type);
    }
}
