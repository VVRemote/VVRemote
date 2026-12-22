package com.limelight;

import com.limelight.vibe.VibeVsyncFramePacer;

import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

@Config(sdk = {33})
@RunWith(RobolectricTestRunner.class)
public class LtpoMonotonicVsyncPacerTest {

    @BeforeClass
    public static void installLogSuppressor() {
        TestLogSuppressor.install();
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        return direct.exists() ? direct : new File(moduleRelativePath);
    }

    @Test
    public void testLtpo1HzTo240HzRefreshPeriodRange() {
        long p1Hz = VibeVsyncFramePacer.periodNsFromRefreshRateHz(1.0f);
        long p24Hz = VibeVsyncFramePacer.periodNsFromRefreshRateHz(24.0f);
        long p120Hz = VibeVsyncFramePacer.periodNsFromRefreshRateHz(120.0f);
        long p240Hz = VibeVsyncFramePacer.periodNsFromRefreshRateHz(240.0f);

        assertEquals(1_000_000_000L, p1Hz);
        assertEquals(41_666_667L, p24Hz);
        assertEquals(8_333_333L, p120Hz);
        assertEquals(4_166_667L, p240Hz);

        assertEquals(1_000_000_000L, VibeVsyncFramePacer.periodNsFromFpsX100(100));
        assertEquals(4_166_667L, VibeVsyncFramePacer.periodNsFromFpsX100(24000));
    }

    @Test
    public void testAbruptLtpo24HzTo120HzRampMaintainsStrictMonotonicTimestamps() {
        // Start on a 24 Hz LTPO panel (41.67 ms period)
        VibeVsyncFramePacer pacer = new VibeVsyncFramePacer(
                VibeVsyncFramePacer.periodNsFromRefreshRateHz(24.0f));

        long baseNowNs = 10_000_000_000L;
        long t0 = pacer.computeReleaseTimestampNs(baseNowNs);
        long t1 = pacer.computeReleaseTimestampNs(baseNowNs + 500_000L);
        long t2 = pacer.computeReleaseTimestampNs(baseNowNs + 1_000_000L);

        assertTrue(t1 >= t0 + VibeVsyncFramePacer.MIN_STEP_NS);
        assertTrue(t2 >= t1 + VibeVsyncFramePacer.MIN_STEP_NS);
        // At 24 Hz, t2 is ~83.3 ms ahead of baseNowNs!
        assertTrue("24Hz burst lead must exceed 75ms", t2 - baseNowNs > 75_000_000L);

        // LTPO panel abruptly ramps up from 24 Hz -> 120 Hz (8.33 ms period, maxLeadCeiling = now + 16.67 ms)!
        // Previously, clamping to maxLeadCeilingNs caused t3 < t2 (timestamp regression / frame freeze).
        pacer.updateDisplayRefreshRateHz(120.0f);
        long prev = t2;
        for (int i = 0; i < 12; i++) {
            long nowNs = baseNowNs + 2_000_000L + i * 2_000_000L;
            long next = pacer.computeReleaseTimestampNs(nowNs);
            assertTrue("LTPO 24Hz->120Hz transition must NEVER regress presentation timestamp (prev="
                            + prev + ", next=" + next + ")",
                    next >= prev + VibeVsyncFramePacer.MIN_STEP_NS);
            prev = next;
        }

        // Sweep random LTPO swings (1Hz -> 240Hz -> 10Hz -> 144Hz -> 60Hz)
        float[] ltpoSequence = new float[]{1f, 240f, 10f, 120f, 30f, 144f, 60f, 240f};
        long clockNs = prev + 5_000_000L;
        for (float hz : ltpoSequence) {
            pacer.updateDisplayRefreshRateHz(hz);
            for (int f = 0; f < 4; f++) {
                clockNs += 1_000_000L;
                long ts = pacer.computeReleaseTimestampNs(clockNs);
                assertTrue("Monotonic step violated at " + hz + "Hz",
                        ts >= prev + VibeVsyncFramePacer.MIN_STEP_NS);
                prev = ts;
            }
        }
    }

    @Test
    public void testFourPlusFrameBurstDropsOldestDownToThreeFrames() {
        VibeVsyncFramePacer pacer = new VibeVsyncFramePacer(VibeVsyncFramePacer.DEFAULT_60HZ_PERIOD_NS);

        // 3 frames (< 4 threshold): 0 dropped
        List<Integer> threeFrames = new ArrayList<>(Arrays.asList(10, 11, 12));
        List<Integer> droppedIds = new ArrayList<>();
        assertEquals(0, pacer.dropOldestFromBurstIfNeeded(threeFrames, droppedIds::add));
        assertEquals(Arrays.asList(10, 11, 12), threeFrames);
        assertTrue(droppedIds.isEmpty());

        // 6 frames (>= 4 threshold): oldest 3 frames [100, 101, 102] dropped, newest 3 [103, 104, 105] kept
        List<Integer> sixFrames = new ArrayList<>(Arrays.asList(100, 101, 102, 103, 104, 105));
        int dropped = pacer.dropOldestFromBurstIfNeeded(sixFrames, droppedIds::add);
        assertEquals(3, dropped);
        assertEquals(Arrays.asList(100, 101, 102), droppedIds);
        assertEquals(Arrays.asList(103, 104, 105), sixFrames);
        assertEquals(3L, pacer.getDroppedBurstFramesCount());
    }

    @Test
    public void testSingleThreadSurfaceSwapAndSplitScreenMultiWindowContracts() throws Exception {
        String rendererSrc = new String(
                Files.readAllBytes(resolveModuleFile(
                        "src/main/java/com/limelight/binding/video/MediaCodecDecoderRenderer.java").toPath()),
                StandardCharsets.UTF_8);
        String loopSrc = new String(
                Files.readAllBytes(resolveModuleFile(
                        "src/main/java/com/limelight/binding/video/MediaCodecOutputRenderLoop.java").toPath()),
                StandardCharsets.UTF_8);
        String gameSrc = new String(
                Files.readAllBytes(resolveModuleFile("src/main/java/com/limelight/Game.java").toPath()),
                StandardCharsets.UTF_8);
        String facadeSrc = new String(
                Files.readAllBytes(resolveModuleFile(
                        "src/main/java/com/limelight/GameSessionControlFacade.java").toPath()),
                StandardCharsets.UTF_8);

        // 1. setOutputSurface must appear ONLY inside executePendingSurfaceSwapOnRenderThread, never in attach/detach
        int setSurfaceIdx = rendererSrc.indexOf(".setOutputSurface(");
        int execSwapIdx = rendererSrc.indexOf("void executePendingSurfaceSwapOnRenderThread()");
        int detachIdx = rendererSrc.indexOf("public void detachSurfaceForBackground()");
        assertTrue("setOutputSurface must exist inside executePendingSurfaceSwapOnRenderThread",
                execSwapIdx >= 0 && setSurfaceIdx > execSwapIdx && setSurfaceIdx < detachIdx);
        assertEquals("setOutputSurface must not be called anywhere else on UI/caller threads",
                -1, rendererSrc.indexOf(".setOutputSurface(", detachIdx));
        assertTrue("Renderer thread loop must drain old Surface queue before executePendingSurfaceSwapOnRenderThread",
                loopSrc.contains("executePendingSurfaceSwapOnRenderThread()"));

        // 2. Split-screen / freeform multi-window safety: notifyVideoBackground must NEVER run in onPause or onMultiWindowModeChanged
        assertFalse("Game.java onMultiWindowModeChanged/onPause must never call notifyVideoBackground",
                gameSrc.contains("notifyVideoBackground"));
        int handleOnPauseIdx = facadeSrc.indexOf("void handleOnPause()");
        int handleOnStopIdx = facadeSrc.indexOf("void handleOnStop()");
        int notifyBgIdx = facadeSrc.indexOf("notifyVideoBackground");
        assertTrue("notifyVideoBackground must be confined strictly to handleOnStop()",
                handleOnPauseIdx >= 0 && handleOnStopIdx > handleOnPauseIdx && notifyBgIdx > handleOnStopIdx);
    }
}
