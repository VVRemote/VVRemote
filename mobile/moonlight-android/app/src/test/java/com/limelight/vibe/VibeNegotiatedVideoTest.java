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
    @Test public void av1DirectRequiresAlignedVideoAndNoComposition() {
        assertFalse(VibeVideoPlan.needsComposition(3, 0, 2560, 1440));
        assertFalse(VibeVideoPlan.needsComposition(3, VspDecoderOptions.REUSE, 3840, 2160));
        assertTrue(VibeVideoPlan.needsComposition(3, 0, 3200, 2136));
        assertTrue(VibeVideoPlan.needsComposition(3, 0, 1920, 1080));
        assertTrue(VibeVideoPlan.needsComposition(3, 0, 2558, 1440));
        assertTrue(VibeVideoPlan.needsComposition(3, VspDecoderOptions.MOVES, 2560, 1440));
        assertTrue(VibeVideoPlan.needsComposition(3, VspDecoderOptions.CENTER, 2560, 1440));
        assertFalse(VibeVideoPlan.needsComposition(2, 0, 3200, 2136));
        assertTrue(VibeVideoPlan.needsComposition(1, VspDecoderOptions.MOVES, 1920, 1080));
    }

    private static class Decoder extends VideoDecoderRenderer {
        final List<Integer> units = new ArrayList<>();
        final List<byte[]> headers = new ArrayList<>();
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
            if (kind != MoonBridge.BUFFER_TYPE_PICDATA) headers.add(last);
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
    public void fullParserReusesOnePictureAcrossMixedPrefixesAndShorterFrames() {
        for (int codec = 1; codec <= 2; ++codec) {
            VibeAnnexBFrameSplitter parser = new VibeAnnexBFrameSplitter(codec, false);
            Decoder d = new Decoder();
            byte nal = (byte) (codec == 1 ? 65 : 2);
            byte[] data = {0, 0, 1, nal, 1, 0, 0, 3, 1, 0, 0, 0, 1, nal, 1, 42, 99};
            byte[] expected = {0, 0, 0, 1, nal, 1, 0, 0, 3, 1, 0, 0, 0, 1, nal, 1, 42};
            byte[] first = null;
            for (int i = 0; i < 256; i++) {
                boolean both = (i & 1) == 0;
                assertEquals(MoonBridge.DR_OK, parser.submitAccessUnit(d, i, 0, data, both ? 16 : 9));
                if (i == 0) first = d.input;
                assertSame(first, d.input);
                assertArrayEquals(both ? expected : Arrays.copyOf(expected, 10), d.last);
            }
            assertEquals(256, d.units.size());
        }
    }

    @Test
    public void shortestSlicesGrowToFourBytePrefixesWithoutTruncatingOrPinningLargePictures() {
        VibeAnnexBFrameSplitter parser = new VibeAnnexBFrameSplitter(1);
        Decoder d = new Decoder();
        byte[] dense = new byte[4096];
        for (int i = 0; i < dense.length; i += 4) {
            dense[i + 2] = 1;
            dense[i + 3] = 65;
        }
        parser.submitAccessUnit(d, 1, 0, dense, dense.length);
        assertEquals(5120, d.last.length);
        for (int i = 0; i < d.last.length; i += 5) {
            assertArrayEquals(new byte[]{0, 0, 0, 1, 65}, Arrays.copyOfRange(d.last, i, i + 5));
        }
        byte[] small = d.input;
        byte[] large = new byte[VibeQuicNativeBridge.DEFAULT_ADAPTIVE_VIDEO_FRAME_BYTES + 1];
        large[2] = 1;
        large[3] = 101;
        parser.submitAccessUnit(d, 2, 0, large, large.length);
        assertEquals(large.length + 1, d.last.length);
        assertEquals(MoonBridge.FRAME_TYPE_IDR, d.type);
        parser.submitAccessUnit(d, 3, 0, dense, 4);
        assertSame(small, d.input);
        assertEquals(5, d.last.length);
    }

    @Test
    public void parametersSurviveReceiveBufferReuseAndAreReplayedBeforeIdr() {
        VibeAnnexBFrameSplitter parser = new VibeAnnexBFrameSplitter(1);
        Decoder d = new Decoder();
        byte[] fused = {0, 0, 1, 9, 3, 0, 0, 1, 103, 11, 0, 0, 0, 1, 104, 12,
                0, 0, 1, 101, 13, 0, 0, 1, 101, 14};
        parser.submitAccessUnit(d, 1, 0, fused, fused.length);
        assertArrayEquals(new byte[]{0, 0, 0, 1, 101, 13, 0, 0, 0, 1, 101, 14}, d.last);
        Arrays.fill(fused, (byte) 0);
        fused[2] = 1;
        fused[3] = 65;
        parser.submitAccessUnit(d, 2, 0, fused, 5);
        fused[3] = 101;
        parser.submitAccessUnit(d, 3, 0, fused, 5);
        assertEquals(Arrays.asList(MoonBridge.BUFFER_TYPE_SPS, MoonBridge.BUFFER_TYPE_PPS,
                MoonBridge.BUFFER_TYPE_PICDATA, MoonBridge.BUFFER_TYPE_PICDATA,
                MoonBridge.BUFFER_TYPE_SPS, MoonBridge.BUFFER_TYPE_PPS, MoonBridge.BUFFER_TYPE_PICDATA), d.units);
        assertArrayEquals(new byte[]{0, 0, 0, 1, 103, 11}, d.headers.get(2));
        assertArrayEquals(new byte[]{0, 0, 0, 1, 104, 12}, d.headers.get(3));
    }

    @Test
    public void overlappingSubmissionCannotOverwritePendingDecoderInput() {
        VibeAnnexBFrameSplitter parser = new VibeAnnexBFrameSplitter(1);
        Decoder nested = new Decoder();
        Decoder pending = new Decoder() {
            @Override public int submitDecodeUnit(byte[] data, int length, int kind, int id, int frame,
                                                   char latency, long s, long e) {
                parser.submitAccessUnit(nested, 2, 0, new byte[]{0, 0, 1, 65, 22}, 5);
                assertNotSame(data, nested.input);
                assertArrayEquals(new byte[]{0, 0, 0, 1, 65, 11}, Arrays.copyOf(data, length));
                return MoonBridge.DR_NEED_IDR;
            }
        };
        assertEquals(MoonBridge.DR_NEED_IDR,
                parser.submitAccessUnit(pending, 1, 0, new byte[]{0, 0, 1, 65, 11}, 5));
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
