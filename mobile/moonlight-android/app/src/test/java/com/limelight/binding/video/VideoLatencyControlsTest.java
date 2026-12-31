package com.limelight.binding.video;

import android.app.Activity;
import android.media.MediaCodec;
import android.media.MediaFormat;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeVsyncFramePacer;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;
import static org.mockito.ArgumentMatchers.*;
import static org.mockito.Mockito.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class VideoLatencyControlsTest {
    @Test public void outputPressureFollowsActualDisplayWithoutDelayingFreshFrames() {
        long refresh120 = 8_333_333L;
        assertFalse(DecodedOutputDrain.overdue(refresh120 - 1, refresh120, 144));
        assertTrue(DecodedOutputDrain.overdue(refresh120, refresh120, 144));
        assertFalse(DecodedOutputDrain.overdue(refresh120, refresh120, 120));
        assertFalse(DecodedOutputDrain.overdue(refresh120, refresh120, 60));
        assertTrue(DecodedOutputDrain.overdue(2 * refresh120, refresh120, 60));
        assertFalse(DecodedOutputDrain.overdue(refresh120, 0, 144));
        assertFalse(DecodedOutputDrain.overdue(6_950_000, 6_944_444, 144));
    }

    private static final long PERIOD = 6_944_444L;

    @Test public void desktopSdrUsesTheHostRangeWithoutChangingOtherSessionPreferences() {
        try (var context = Robolectric.buildActivity(Activity.class).setup()) {
            Activity activity = context.get();
            MediaCodecHelper.initialize(activity, "Adreno");
            PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
            prefs.fullRange = true;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(
                    activity, prefs, e -> {}, 0, false, false, false, "Adreno", text -> {});
            assertEquals(MoonBridge.COLOR_RANGE_FULL, renderer.getPreferredColorRange());
            renderer.bindVspClient(1);
            MediaFormat format = new MediaFormat();
            MediaCodecDecoderSelector.applyColorAspectsToFormat(format, false, null,
                    renderer.getPreferredColorRange(), renderer.getPreferredColorSpace());
            assertEquals(MediaFormat.COLOR_RANGE_LIMITED, format.getInteger(MediaFormat.KEY_COLOR_RANGE));
            assertEquals(MediaFormat.COLOR_STANDARD_BT709, format.getInteger(MediaFormat.KEY_COLOR_STANDARD));
            assertEquals(MediaFormat.COLOR_TRANSFER_SDR_VIDEO, format.getInteger(MediaFormat.KEY_COLOR_TRANSFER));
            renderer.bindVspClient(0);
            assertTrue(prefs.fullRange);
            assertEquals(MoonBridge.COLOR_RANGE_FULL, renderer.getPreferredColorRange());
            renderer.cleanup();
        }
    }

    @Test public void replacementRendererUsesTheSameDeviceSettings() {
        try (var context = Robolectric.buildActivity(Activity.class).setup()) {
            Activity activity = context.get();
            MediaCodecHelper.initialize(activity, "Adreno");
            PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
            for (int mode : new int[] {0, 1, 2, 3}) {
                prefs.framePacing = mode;
                for (int mask = 0; mask < 4; ++mask) {
                    prefs.preferLowerDelays = (mask & 1) != 0;
                    prefs.forceTightThresholds = (mask & 2) != 0;
                    for (int attempt = 0; attempt < 2; ++attempt) {
                        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(
                                activity, prefs, e -> {}, 0, false, false, false, "Adreno", text -> {});
                        assertEquals(mode == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY ||
                                prefs.preferLowerDelays, renderer.isPreferLowerDelays());
                        assertEquals(prefs.forceTightThresholds, renderer.isForceTightThresholds());
                        renderer.cleanup();
                    }
                }
            }
        }
        assertEquals(3, DecodedOutputDrain.balancedLimit(false, false));
        assertEquals(2, DecodedOutputDrain.balancedLimit(false, true));
        assertEquals(1, DecodedOutputDrain.balancedLimit(true, false));
        assertEquals(1, DecodedOutputDrain.balancedLimit(true, true));
    }

    @Test public void queueModeOnlyBypassesTheDirectRendererWhenAppropriate() {
        for (int mode = 0; mode < 4; ++mode) {
            assertTrue(DecodedOutputDrain.immediate(mode, false, true));
            assertEquals(mode == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY,
                    DecodedOutputDrain.immediate(mode, false, false));
            assertEquals(mode != PreferenceConfiguration.FRAME_PACING_BALANCED,
                    DecodedOutputDrain.immediate(mode, true, false));
        }
    }

    @Test public void tighterLeadAndDrainThresholdTrackTheCurrentDisplayPeriod() {
        for (int hz : new int[] {24, 30, 48, 60, 90, 120, 144, 165, 240}) {
            long period = VibeVsyncFramePacer.periodNsFromRefreshRateHz(hz);
            assertFalse(DecodedOutputDrain.checkForNewer(false, true, period / 2 - 1, period));
            assertTrue(DecodedOutputDrain.checkForNewer(false, true, period / 2, period));
            assertFalse(DecodedOutputDrain.checkForNewer(false, true, -1, period));
            assertTrue(DecodedOutputDrain.checkForNewer(true, false, 0, period));
            long start = 9_000_000_000L;
            VibeVsyncFramePacer normal = new VibeVsyncFramePacer(period);
            VibeVsyncFramePacer tight = new VibeVsyncFramePacer(period);
            assertEquals(start, normal.computeReleaseTimestampNs(start));
            assertEquals(start, tight.computeReleaseTimestampNs(start, true));
            long second = start + period * 3 / 5;
            assertEquals(start + period, normal.computeReleaseTimestampNs(second));
            assertEquals(second, tight.computeReleaseTimestampNs(second, true));
            long t = second;
            for (int i = 0; i < 400; i++) {
                long arrived = second + i * period / 3;
                long next = tight.computeReleaseTimestampNs(arrived, true);
                assertTrue(next >= t + VibeVsyncFramePacer.MIN_STEP_NS);
                assertTrue(next <= arrived + period);
                t = next;
            }
        }
    }

    @Test public void compositorDropsOnlyReplacedOutputsAndPreservesCodecPts() {
        MediaCodec codec = mock(MediaCodec.class);
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        MediaCodecDecoderRenderer renderer = mock(MediaCodecDecoderRenderer.class);
        VspGpuPresenter gl = mock(VspGpuPresenter.class);
        when(codec.dequeueOutputBuffer(same(info), anyLong())).thenReturn(1, 2, 3, -1);
        assertEquals(3, DecodedOutputDrain.submit(codec, info, renderer, gl, true, false, PERIOD, 4000));
        verify(codec).dequeueOutputBuffer(info, 4000L);
        verify(codec, times(3)).dequeueOutputBuffer(info, 0L);
        verify(codec).releaseOutputBuffer(1, false);
        verify(codec).releaseOutputBuffer(2, false);
        verify(codec).releaseOutputBuffer(3, true);
        verify(codec, never()).releaseOutputBuffer(anyInt(), anyLong());
        verify(renderer, never()).recordFrameRendered(); // GL counts only after EGL swap
        assertEquals(3, renderer.numFramesOut);
    }

    @Test public void noReplacementNeverLosesTheLastPictureOrTheFormatNotice() {
        MediaCodec codec = mock(MediaCodec.class);
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        MediaCodecDecoderRenderer renderer = mock(MediaCodecDecoderRenderer.class);
        VspGpuPresenter gl = mock(VspGpuPresenter.class);
        MediaFormat changed = MediaFormat.createVideoFormat("video/av01", 3200, 2136);
        when(codec.getOutputFormat()).thenReturn(changed);
        when(renderer.updateDecodeLatencyStats(anyLong())).thenReturn(10_000_000L);
        when(codec.dequeueOutputBuffer(same(info), anyLong())).thenReturn(5, -1, 8,
                MediaCodec.INFO_OUTPUT_FORMAT_CHANGED, MediaCodec.INFO_TRY_AGAIN_LATER);
        assertEquals(1, DecodedOutputDrain.submit(codec, info, renderer, gl, false, true, PERIOD, 4000));
        assertEquals(1, DecodedOutputDrain.submit(codec, info, renderer, gl, false, true, PERIOD, 4000));
        assertEquals(0, DecodedOutputDrain.submit(codec, info, renderer, gl, false, true, PERIOD, 4000));
        verify(codec).releaseOutputBuffer(5, true);
        verify(codec).releaseOutputBuffer(8, true);
        verify(codec, never()).releaseOutputBuffer(anyInt(), eq(false));
        verify(gl).onFormat(changed);
    }

    @Test public void freshPictureIsImmediateAndBacklogWorkIsBounded() {
        MediaCodec codec = mock(MediaCodec.class);
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        MediaCodecDecoderRenderer renderer = mock(MediaCodecDecoderRenderer.class);
        VspGpuPresenter gl = mock(VspGpuPresenter.class);
        when(renderer.updateDecodeLatencyStats(anyLong())).thenReturn(200_000L);
        when(codec.dequeueOutputBuffer(same(info), anyLong())).thenReturn(1,2,3,4,5,6,7,8,9,10);
        assertEquals(1, DecodedOutputDrain.submit(codec, info, renderer, gl, false, true, PERIOD, 1000));
        verify(codec, never()).dequeueOutputBuffer(info, 0L);
        verify(codec).releaseOutputBuffer(1, true);
        assertEquals(8, DecodedOutputDrain.submit(codec, info, renderer, null, true, true, PERIOD, 1000));
        verify(codec).releaseOutputBuffer(9, true);
        verify(renderer).recordFrameRendered();
        verify(codec, times(7)).releaseOutputBuffer(anyInt(), eq(false));
    }

    @Test public void interruptedDrainReleasesTheHeldOutputWithoutDisplayingIt() {
        MediaCodec codec = mock(MediaCodec.class);
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        MediaCodecDecoderRenderer renderer = mock(MediaCodecDecoderRenderer.class);
        when(codec.dequeueOutputBuffer(same(info), anyLong())).thenReturn(9)
                .thenThrow(new IllegalStateException("surface closed"));
        assertThrows(IllegalStateException.class, () ->
                DecodedOutputDrain.submit(codec, info, renderer, null, true, false, PERIOD, 1000));
        verify(codec).releaseOutputBuffer(9, false);
        verify(renderer, never()).recordFrameRendered();
    }

    @Test public void realtimeIsAnExtraRequestAndExplicitCodecChoiceWins() {
        for (boolean ultra : new boolean[] {false, true}) {
            for (int retry : new int[] {0, 1, 6}) {
                MediaFormat fmt = MediaFormat.createVideoFormat("video/av01", 3200, 2136);
                boolean active = VendorCodecLowLatencyProfiles.applyLowLatencyOptions(
                        fmt, "c2.qti.av1.decoder", ultra, retry, true, true);
                assertEquals(retry < 6, active);
                assertEquals(retry < 6, fmt.containsKey("low-latency"));
                assertEquals(ultra && retry == 0, fmt.containsKey(MediaFormat.KEY_PRIORITY));
                if (ultra && retry == 0) assertEquals(0, fmt.getInteger(MediaFormat.KEY_PRIORITY));
            }
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.enableUltraLowLatency = ultra;
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            assertEquals(ultra ? 1 : 0, VspDecoderOptions.preference(prefs));
            prefs.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
            assertEquals(2, VspDecoderOptions.preference(prefs));
            prefs.videoFormat = PreferenceConfiguration.FormatOption.FORCE_AV1;
            assertEquals(3, VspDecoderOptions.preference(prefs));
        }
    }
}
