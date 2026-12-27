package com.limelight.binding.video;

import static org.junit.Assert.*;
import android.app.Activity;
import android.media.MediaCodec;
import android.os.SystemClock;
import com.limelight.vibe.VibeQuicNativeBridge;
import java.util.Locale;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33)
public class VspNetworkHudTest {
    @Test public void microsecondsAndUnavailableRemainDistinct() {
        Locale before=Locale.getDefault();
        try {
            Locale.setDefault(Locale.FRANCE);
            assertEquals("—",VideoPerfHudFormatter.formatMicros(-1));
            assertEquals("—",VideoPerfHudFormatter.formatMicros(0xffffffffL));
            assertEquals("0.00 ms",VideoPerfHudFormatter.formatMicros(0));
            assertEquals("<0.01 ms",VideoPerfHudFormatter.formatMicros(4));
            assertEquals("0.23 ms",VideoPerfHudFormatter.formatMicros(230));
            assertEquals("18.75 ms",VideoPerfHudFormatter.formatMicros(18750));
        } finally {
            Locale.setDefault(before);
        }
    }

    @Test public void matchedTimestampsPreserveSubMillisecondSamplesAcrossWindows() {
        VideoStats first = new VideoStats();
        first.totalFramesReceived = 40;
        first.recordDecode(-1);
        first.recordDecode(0);
        first.recordDecode(1_000_000_000L);
        assertEquals(0, first.decoderSamples);
        first.recordDecode(250_000L);
        assertEquals(250, first.meanDecodeUs());
        assertEquals(0.25f, first.meanDecodeMs(), 1e-6f);
        VideoStats more = new VideoStats();
        more.totalFramesReceived = 80;
        more.recordDecode(1_250_000L);
        VideoStats all = new VideoStats();
        all.copy(first);
        all.add(more);
        assertEquals(120, all.totalFramesReceived);
        assertEquals(2, all.decoderSamples);
        assertEquals(750, all.meanDecodeUs());
        assertEquals(0.75f, all.meanDecodeMs(), 1e-6f);
        all.clear();
        assertEquals(0, all.decoderSamples);
        assertEquals(0, all.meanDecodeUs());
        all.totalFramesReceived = 2;
        all.totalTimeMs = 12;
        all.recordDecode(750_000);
        all.recordDecode(750_000);
        assertEquals(7, all.meanTotalMs(true));
        assertEquals(6, all.meanTotalMs(false));
    }

    @Test public void missingClientReturnsSentinel() {
        assertTrue(VibeQuicNativeBridge.isNativeLoaded());
        assertEquals(-1L,VibeQuicNativeBridge.nativeNetworkTiming(0L));
        assertEquals(-1L,VibeQuicNativeBridge.nativeMediaLoss(0L));
        assertEquals(0,VibeQuicNativeBridge.nativeStreamQuality(0L));
        assertEquals(-1L,VibeQuicNativeBridge.nativeVideoStage(0L, 1, 1, 300));
        assertEquals(-1,VibeQuicNativeBridge.nativeRequestVideoRepair(0L));
    }

    @Test @Config(qualifiers="zh-rCN")
    public void fingerIntervalsSeparateClientSubmissionFromReceiptAndIgnoreIdleTime() {
        try (var activity=Robolectric.buildActivity(Activity.class).setup()) {
            SwipeIntervals monitor = new SwipeIntervals();
            VideoStats window = new VideoStats();
            monitor.record(window, false, 125_000_000L);
            monitor.finger(1_000_000_000L);
            monitor.record(window, false, 1_001_000_000L);
            monitor.record(window, true, 1_004_000_000L);
            monitor.record(window, false, 1_008_000_000L);
            monitor.finger(1_012_000_000L);
            monitor.record(window, true, 1_052_500_000L);
            monitor.finger(0);
            monitor.record(window, true, 1_170_000_000L);
            monitor.finishWindow(window);
            assertEquals(12000, window.swipeInputUs);
            assertEquals(7000, window.swipeReceiveUs);
            assertEquals(48500, window.swipeSubmitUs);
            VideoStats saved = new VideoStats();
            saved.copy(window);
            window.clear();
            monitor.finger(5_000_000_000L);
            monitor.record(window, false, 5_005_000_000L);
            monitor.record(window, true, 5_007_000_000L);
            monitor.finishWindow(window);
            assertEquals(0, window.swipeInputUs);
            assertEquals(0, window.swipeReceiveUs);
            assertEquals(0, window.swipeSubmitUs);
            window.add(saved);
            for (boolean lite : new boolean[]{true,false}) {
                var view = new VideoPerfHudFormatter.PerfHudSnapshot(lite, 3200, 2136, "av1",
                        window, new VideoStatsFps(), -1, true, 0, 0);
                String text = view.format(activity.get());
                assertTrue(text, text.contains("触摸 12.00 ms"));
                assertTrue(text, text.contains("收帧 7.00 ms / 提交 48.50 ms"));
            }
        }
    }

    @Test @Config(qualifiers="zh-rCN")
    public void missingPicturesAndMediaDatagramsHaveIndependentDenominators() {
        try (var context=Robolectric.buildActivity(Activity.class).setup()) {
            VideoStats stats = new VideoStats();
            stats.totalFrames = stats.totalFramesReceived = 3;
            stats.recordGap(10, 18);
            assertEquals(7, stats.framesLost);
            assertEquals(10, stats.totalFrames);
            for (boolean lite : new boolean[]{true,false}) {
                var view = new VideoPerfHudFormatter.PerfHudSnapshot(lite, 3200, 2136, "av1",
                        stats, new VideoStatsFps(), -1, true, 0, 0, (1L << 32) | 1000L);
                String report = view.format(context.get());
                assertTrue(report, report.contains("数据报丢包 0.10%"));
                assertTrue(report, report.contains("视频缺帧 70.00%"));
                var idle = new VideoPerfHudFormatter.PerfHudSnapshot(lite, 3200, 2136, "av1",
                        new VideoStats(), new VideoStatsFps(), -1, true, 0, 0);
                String empty = idle.format(context.get());
                assertTrue(empty, empty.contains("数据报丢包 —"));
                assertTrue(empty, empty.contains("视频缺帧 —"));
            }
        }
    }

    @Test public void codecIndexReuseDoesNotMixPictures() {
        VspOutputTracker tracker = new VspOutputTracker();
        tracker.input(1970, 991);
        tracker.input(3030, -1);
        assertEquals(-1L, tracker.match(3031, 9));
        assertEquals(991L, tracker.match(1970, 9));
        assertEquals(991L, tracker.detach(9));
        assertEquals(-1L, tracker.detach(9));
        assertEquals(0xffffffffL, tracker.match(3030, 9));
        assertEquals(0xffffffffL, tracker.detach(9));
        assertEquals(-1L, tracker.match(1970, 9));
        tracker.input(96, 11);
        tracker.clear();
        assertEquals(-1L, tracker.match(96, 10));
    }

    @Test public void onlyMatchedDecoderPicturesCanAcknowledgeAnInput() {
        VspOutputTracker tracker = new VspOutputTracker();
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        tracker.input(1000, 11);
        tracker.input(2000, 12);
        tracker.input(3000, 13);
        tracker.reject(2000);
        info.set(0, 32, 1000, MediaCodec.BUFFER_FLAG_CODEC_CONFIG);
        assertEquals(-1L, tracker.matchPicture(info, 1));
        info.set(0, 0, 1000, MediaCodec.BUFFER_FLAG_END_OF_STREAM);
        assertEquals(-1L, tracker.matchPicture(info, 1));
        info.set(0, 32, 2000, 0);
        assertEquals(-1L, tracker.matchPicture(info, 1));
        info.set(0, 32, 1000, 0);
        assertEquals(11L, tracker.matchPicture(info, 1));
        assertEquals(-1L, tracker.matchPicture(info, 1));
        assertEquals(11L, tracker.detach(1));
        tracker.clear();
        tracker.input(4000, 13);
        info.set(0, 32, 3000, 0);
        assertEquals(-1L, tracker.matchPicture(info, 1));
        info.set(0, 32, 4000, 0);
        assertEquals(13L, tracker.matchPicture(info, 1));
    }

    @Test public void gapsHandleWrapDuplicateAndReset() {
        VideoStats stats = new VideoStats();
        stats.recordGap(103, 103);
        stats.recordGap(100, 10);
        stats.recordGap(-1, 0);
        stats.recordGap(Integer.MAX_VALUE, Integer.MIN_VALUE);
        assertEquals(0, stats.frameLossEvents);
        stats.recordGap(-2, 2);
        assertEquals(3, stats.framesLost);
        assertEquals(1, stats.frameLossEvents);
        assertEquals("<0.01%", VideoPerfHudFormatter.gapRate(1, 40_000));
        assertEquals("0.00%", VideoPerfHudFormatter.gapRate(0, 40_000));
        assertEquals("—", VideoPerfHudFormatter.gapRate(1, 0));
    }

    @Test public void patchRateIsNotAddedToDecoderFps() {
        VideoStats current=new VideoStats(), combined=new VideoStats();
        current.measurementStartTimestamp=SystemClock.uptimeMillis()-1000;
        current.desktopUpdates=100;
        current.desktopSubmitted=83;
        current.totalFramesReceived=19;
        current.totalFramesRendered=18;
        current.totalFrames=19;
        combined.add(current);
        VideoStats copied=new VideoStats();
        copied.copy(combined);
        current.clear();
        assertEquals(0,current.desktopUpdates);
        assertEquals(0,current.desktopSubmitted);
        VideoStatsFps rates=copied.getFps();
        assertEquals(100,rates.updatesPerSecond,1);
        assertEquals(83,rates.submittedPerSecond,1);
        assertEquals(19,rates.receivedFps,1);
        assertEquals(18,rates.renderedFps,1);
        assertEquals(19,rates.totalFps,1);
    }

    @Test @Config(qualifiers="zh-rCN")
    public void fullAndLiteStatsReportTheLiveTransport() {
        try (var context=Robolectric.buildActivity(Activity.class).setup()) {
            VideoStats stats=new VideoStats();
            VideoStatsFps fps=new VideoStatsFps();
            fps.updatesPerSecond=35.5f;
            fps.submittedPerSecond=32.75f;
            fps.totalFps=144f;
            fps.receivedFps=125.3f;
            fps.renderedFps=110.5f;
            long timing=(2387L<<32)|170L;
            for(boolean lite:new boolean[]{true,false}) {
                var view=new VideoPerfHudFormatter.PerfHudSnapshot(lite,3200,2136,"avc",stats,fps,timing,true,0,0);
                String text=view.format(context.get());
                assertTrue(text,text.contains("2.39 ms"));
                assertTrue(text,text.contains("局部提交/接收 32.8/35.5"));
                if (lite) {
                    assertTrue(text,text.contains("视频渲染 110.50 FPS"));
                    assertFalse(text,text.contains("144.00 FPS"));
                    assertTrue(text,text.contains(" / —"));
                }
                assertTrue(text,text.contains("抖动 0.17 ms"));
                String waiting=VideoPerfHudFormatter.formatHudText(context.get(),lite,3200,2136,"avc",
                        stats,fps,-1L,null,true);
                assertTrue(waiting,waiting.contains("抖动 —"));
            }
            stats.totalFramesReceived = 20;
            stats.recordDecode(625_000);
            for (boolean lite : new boolean[] {true, false}) {
                var sample = new VideoPerfHudFormatter.PerfHudSnapshot(lite, 3200, 2136, "avc",
                        stats, fps, timing, true, 0, 0);
                String rendered = sample.format(context.get());
                assertTrue(rendered, rendered.contains("0.63 ms"));
            }
            String missing=VideoPerfHudFormatter.formatHudText(context.get(),false,3200,2136,"avc",
                    stats,fps,-1L,null,true);
            assertTrue(missing,missing.contains("往返延迟 —") && missing.contains("抖动 —"));
            String rttOnly=VideoPerfHudFormatter.formatHudText(context.get(),false,3200,2136,"avc",
                    stats,fps,(325L<<32)|0xffffffffL,null,true);
            assertTrue(rttOnly,rttOnly.contains("0.33 ms") && rttOnly.contains("抖动 —"));
            String legacy=VideoPerfHudFormatter.formatHudText(context.get(),false,3200,2136,"avc",
                    stats,fps,(28L<<32)|5L,null);
            assertTrue(legacy,legacy.contains("28 ms") && legacy.contains("5 ms"));
        }
    }
}
