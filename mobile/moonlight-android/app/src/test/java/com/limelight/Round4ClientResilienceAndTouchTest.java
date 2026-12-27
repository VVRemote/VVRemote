package com.limelight;

import android.app.Activity;
import android.content.Context;
import android.graphics.SurfaceTexture;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.Surface;
import android.widget.FrameLayout;

import androidx.test.core.app.ApplicationProvider;

import com.google.gson.Gson;
import com.google.gson.annotations.SerializedName;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.MediaCodecRecoveryCoordinator;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.ui.StreamContainer;
import com.limelight.utils.KeyConfigHelper;
import com.limelight.vibe.VibeDuplexMicController;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeTouchPacketEncoder;

import org.junit.After;
import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.stream.Collectors;
import java.util.stream.Stream;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

@Config(sdk = {33}, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class Round4ClientResilienceAndTouchTest {

    @BeforeClass
    public static void installLogSuppressor() {
        TestLogSuppressor.install();
    }

    @Before
    public void resetState() {
        ShadowMoonBridge.resetCapturedEvents();
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(null);
    }

    @After
    public void tearDown() {
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(null);
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        return direct.exists() ? direct : new File(moduleRelativePath);
    }

    private static NvConnection createDummyConnection(Context ctx) {
        StreamConfiguration streamCfg = new StreamConfiguration.Builder()
                .setApp(new NvApp("Desktop", "desktop-uuid", 42, false))
                .setResolution(1280, 720)
                .setRefreshRate(60)
                .setBitrate(15000)
                .build();
        return new NvConnection(
                ctx,
                new ComputerDetails.AddressTuple("10.144.144.1", 47989),
                47984,
                "0123456789ABCDEF",
                streamCfg,
                null,
                null);
    }

    @Test
    public void testP0VspSidecarVsStandaloneBootstrapBindsRealHandleWithoutDuplicateAppLaunch() throws Exception {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        prefs.enableVspQuicTransport = true;

        String pubHex = "a0b1c2d3e4f5061728394a5b6c7d8e9fa0b1c2d3e4f5061728394a5b6c7d8e9f";
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(activity);
        idMgr.pinHostPublicKey("10.144.144.22:48443", pubHex, 0x7);

        // 1. Hybrid dual-stack (game.conn != null -> skipDuplicateAppLaunch = true):
        //    MUST establish non-zero VSP handle with effectiveAppId == 0 (no duplicate host app launch!)
        VibeSessionCoordinator sidecarCoord = new VibeSessionCoordinator(activity, prefs, 2560, 1440);
        CountDownLatch sidecarLatch = new CountDownLatch(1);
        AtomicInteger sidecarAppId = new AtomicInteger(-99);
        sidecarCoord.setConnectHooksForTest((addr, idHandle, hex, appId, w, h, fpsX100, br, cat) -> {
            sidecarAppId.set(appId);
            sidecarLatch.countDown();
            return 1337L;
        }, null);

        assertTrue(sidecarCoord.tryAutoConnectPairedHostAsync("10.144.144.22", 47989, null, 888, true));
        assertTrue(sidecarLatch.await(1, TimeUnit.SECONDS));
        for (int i = 0; i < 40 && sidecarCoord.getActiveVspClientHandle() == 0L; i++) {
            Thread.sleep(10L);
        }
        assertEquals(VibeSessionCoordinator.SessionAttachMode.NV_PRIMARY_SIDECAR_ENHANCEMENT,
                sidecarCoord.getLastSessionAttachMode());
        assertEquals(VibeSessionCoordinator.SIDECAR_ATTACH_APP_ID, sidecarAppId.get());
        assertEquals(1337L, sidecarCoord.getActiveVspClientHandle());
        sidecarCoord.destroy();

        // 2. Standalone VSP primary session (skipDuplicateAppLaunch = false):
        //    MUST pass target appId (888) and bind non-zero handle
        VibeSessionCoordinator standaloneCoord = new VibeSessionCoordinator(activity, prefs, 2560, 1440);
        CountDownLatch standaloneLatch = new CountDownLatch(1);
        AtomicInteger standaloneAppId = new AtomicInteger(-99);
        standaloneCoord.setConnectHooksForTest((addr, idHandle, hex, appId, w, h, fpsX100, br, cat) -> {
            standaloneAppId.set(appId);
            standaloneLatch.countDown();
            return 2468L;
        }, null);

        assertTrue(standaloneCoord.tryAutoConnectPairedHostAsync("10.144.144.22", 47989, null, 888, false));
        assertTrue(standaloneLatch.await(1, TimeUnit.SECONDS));
        for (int i = 0; i < 40 && standaloneCoord.getActiveVspClientHandle() == 0L; i++) {
            Thread.sleep(10L);
        }
        assertEquals(VibeSessionCoordinator.SessionAttachMode.VSP_PRIMARY_STANDALONE,
                standaloneCoord.getLastSessionAttachMode());
        assertEquals(888, standaloneAppId.get());
        assertEquals(2468L, standaloneCoord.getActiveVspClientHandle());
        standaloneCoord.destroy();
    }

    @Test
    public void testP0MediaCodecDekkerOrderInvalidSurfaceSuspendFullRebuildEscalationAndImmediateCsdIdr() throws Exception {
        // 1. Source contract: submitDecodeUnitInternal checks isCodecRecoveryPending() immediately after r.stopping
        //    BEFORE touching nextInputBuffer or vps/sps/ppsBuffers or backgroundSuspended!
        String submitterSrc = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/binding/video/MediaCodecInputSubmitter.java").toPath()),
                StandardCharsets.UTF_8).replaceAll("(?m)//.*$", "");
        int internalStart = submitterSrc.indexOf("private int submitDecodeUnitInternal(");
        assertTrue(internalStart > 0);
        int firstRecoveryCheck = submitterSrc.indexOf("if (r.isCodecRecoveryPending())", internalStart);
        int firstNextInputBuf = submitterSrc.indexOf("nextInputBuffer", internalStart);
        int firstVpsBuf = submitterSrc.indexOf("vpsBuffers", internalStart);
        int firstBgCheck = submitterSrc.indexOf("if (r.backgroundSuspended)", internalStart);
        assertTrue("Dekker barrier must precede nextInputBuffer, vpsBuffers, and backgroundSuspended",
                firstRecoveryCheck > internalStart
                        && firstRecoveryCheck < firstNextInputBuf
                        && firstRecoveryCheck < firstVpsBuf
                        && firstRecoveryCheck < firstBgCheck);

        // Verify placeholderSurface is declared volatile
        String surfaceLifecycleSrc = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/binding/video/MediaCodecSurfaceLifecycleController.java").toPath()),
                StandardCharsets.UTF_8);
        assertTrue(surfaceLifecycleSrc.contains("private volatile Surface placeholderSurface;"));

        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        MediaCodecHelper.initialize(activity, "Adreno");
        AtomicInteger fatalCrashes = new AtomicInteger(0);
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(
                activity, prefs, e -> fatalCrashes.incrementAndGet(), 0, false, false, false, "Adreno", text -> {});
        MediaCodecRecoveryCoordinator recovery = renderer.getRecoveryCoordinatorForTest();

        // 2. Invalid Surface prior to configure: MUST NOT set r.stopping = true; MUST defer to recreateCodecOnResume!
        AtomicBoolean surfaceValid = new AtomicBoolean(false);
        AtomicInteger restartCalls = new AtomicInteger(0);
        AtomicInteger resetCalls = new AtomicInteger(0);
        AtomicInteger releaseCalls = new AtomicInteger(0);
        AtomicInteger fullRebuildCalls = new AtomicInteger(0);

        recovery.setRecoveryOperationsForTest(new MediaCodecRecoveryCoordinator.RecoveryOperations() {
            @Override public boolean hasActiveCodecInstance() { return true; }
            @Override public boolean isStreamSetupInitialized() { return true; }
            @Override public boolean hasCachedConfiguredFormat() { return true; }
            @Override public boolean ensureValidTargetSurface() { return surfaceValid.get(); }
            @Override public void flushCodec() {}
            @Override public void stopAndConfigureWithCachedFormat() {
                restartCalls.incrementAndGet();
                throw new IllegalArgumentException("Simulated stale HDR configuredFormat rejection");
            }
            @Override public void resetAndConfigureWithCachedFormat() {
                resetCalls.incrementAndGet();
                throw new IllegalArgumentException("Simulated stale configuredFormat rejection on reset");
            }
            @Override public void releaseCodecInstance() { releaseCalls.incrementAndGet(); }
            @Override public int fullRebuildFreshCodec() {
                fullRebuildCalls.incrementAndGet();
                return 0;
            }
        });

        recovery.scheduleRestartForTest();
        assertTrue(recovery.doCodecRecoveryIfRequired(0x1 | 0x2 | 0x4));
        assertFalse("Invalid Surface during recovery MUST NEVER poison r.stopping = true",
                renderer.isStoppingForTest());
        assertTrue("Invalid Surface must defer codec recreation until next valid attachSurface",
                renderer.isRecreateCodecOnResumeForTest());
        assertEquals("Must not invoke stop/configure on an invalid Surface", 0, restartCalls.get());

        // 3. Now Surface becomes valid and RESTART + RESET throw IllegalArgumentException on stale configuredFormat:
        //    MUST escalate RESTART -> RESET -> FULL rebuild (release + initializeDecoder(false)) with 0 crashes!
        surfaceValid.set(true);
        recovery.scheduleRestartForTest();
        assertTrue(recovery.doCodecRecoveryIfRequired(0x1 | 0x2 | 0x4));
        assertFalse("RESTART/RESET IllegalArgumentException MUST NOT set r.stopping = true",
                renderer.isStoppingForTest());
        assertEquals(1, restartCalls.get());
        assertEquals(1, resetCalls.get());
        assertEquals(1, releaseCalls.get());
        assertEquals("Must automatically fall back to FULL fresh MediaFormat rebuild", 1, fullRebuildCalls.get());
        assertEquals("Successful FULL rebuild fallback must report zero fatal crashes", 0, fatalCrashes.get());
        assertFalse(recovery.isRecoveryPending());

        // 4. [P1] CSD reset immediate IDR: setHdrMode / proactive request sets throttle timestamp, then
        //    onDecoderConfigured resets lastProactiveIdrRequestMs = 0L, so a discarded !csdComplete PICDATA
        //    fires MoonBridge.requestIdrFrame() immediately (< 120ms) AND returns DR_NEED_IDR!
        ShadowMoonBridge.resetCapturedEvents();
        SurfaceTexture st = new SurfaceTexture(0);
        Surface validSurf = new Surface(st);
        renderer.attachSurface(validSurf); // sets lastProactiveIdrRequestMs = now (> 0)
        int idrCountAfterAttach = ShadowMoonBridge.getIdrRequestCallCount();
        assertTrue(idrCountAfterAttach >= 1);
        assertTrue(renderer.getLastProactiveIdrRequestMsForTest() > 0L);

        renderer.notifyDecoderConfiguredForTest(MoonBridge.VIDEO_FORMAT_H265_MAIN10);
        assertEquals("onDecoderConfigured MUST reset lastProactiveIdrRequestMs to 0L",
                0L, renderer.getLastProactiveIdrRequestMsForTest());

        byte[] dummyPic = new byte[]{0x00, 0x00, 0x00, 0x01, 0x26, 0x01};
        int rc = renderer.submitDecodeUnit(
                dummyPic, dummyPic.length, MoonBridge.BUFFER_TYPE_PICDATA,
                77, MoonBridge.FRAME_TYPE_IDR, (char) 0, 100L, 101L);
        assertEquals("Incomplete-CSD PICDATA after CSD reset MUST return MoonBridge.DR_NEED_IDR",
                MoonBridge.DR_NEED_IDR, rc);
        assertEquals("Unthrottled proactive IDR request must fire immediately without waiting 120ms",
                idrCountAfterAttach + 1, ShadowMoonBridge.getIdrRequestCallCount());

        validSurf.release();
        st.release();
        recovery.setRecoveryOperationsForTest(null);
        renderer.cleanup();
    }

    @Test
    public void testP1OrderedKeyTextQueue128KeyUpSlackRcMinusOneRetryUninterruptibleAllChannelBarrierAndStartReset() throws Exception {
        // 1. Fill queue to 2048 events, verify KEY_DOWN #2049 is dropped while KEY_UP uses +128 emergency slack
        ShadowMoonBridge.resetCapturedEvents();
        AtomicBoolean holdKeyQueue = new AtomicBoolean(true);
        ShadowMoonBridge.setKeyboardReturnCodeOverride(() -> holdKeyQueue.get() ? 1 : 0);

        for (int i = 0; i < MoonBridge.MAX_ORDERED_CAUSAL_EVENTS; i++) {
            short uniqueVk = (short) (0x8000 | (i + 1));
            MoonBridge.sendKeyboardInput(uniqueVk, KeyboardPacket.KEY_DOWN, (byte) 0, (byte) 0);
        }
        assertEquals(2048, MoonBridge.getPendingCausalQueueSizeForTest());

        // Excess KEY_DOWN beyond 2048 must be rejected
        MoonBridge.sendKeyboardInput((short) 0x8F01, KeyboardPacket.KEY_DOWN, (byte) 0, (byte) 0);
        assertEquals(2048, MoonBridge.getPendingCausalQueueSizeForTest());

        // KEY_UP events MUST be accepted into the +128 anti-stuck-key reserve!
        for (int k = 0; k < 16; k++) {
            MoonBridge.sendKeyboardInput((short) (0x8001 + k), KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
        }
        assertEquals(2048 + 16, MoonBridge.getPendingCausalQueueSizeForTest());

        holdKeyQueue.set(false);
        assertTrue(MoonBridge.awaitPendingUtf8DrainForTest(3_000L));
        List<ShadowMoonBridge.CapturedKeyPacket> drained = ShadowMoonBridge.getCapturedKeyPackets();
        assertEquals(2048 + 16, drained.size());
        long deliveredKeyUps = drained.stream().filter(p -> p.keyDirection == KeyboardPacket.KEY_UP).count();
        assertEquals("100% of queued KEY_UP events in emergency slack must be delivered", 16L, deliveredKeyUps);

        // 2. Transient rc == -1 (allocatePacketHolder == NULL) must retain head event and retry after 8ms backoff
        ShadowMoonBridge.resetCapturedEvents();
        AtomicInteger transientMinusOneRemaining = new AtomicInteger(3);
        ShadowMoonBridge.setKeyboardReturnCodeOverride(() ->
                transientMinusOneRemaining.getAndDecrement() > 0 ? -1 : 0);

        MoonBridge.sendKeyboardInput((short) 0x8041, KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
        assertEquals("rc == -1 must enqueue for backoff retry instead of dropping KEY_UP",
                1, MoonBridge.getPendingCausalQueueSizeForTest());
        assertTrue(MoonBridge.awaitPendingUtf8DrainForTest(1_500L));
        assertEquals(1, ShadowMoonBridge.getCapturedKeyPackets().size());
        assertEquals((short) 0x8041, ShadowMoonBridge.getCapturedKeyPackets().get(0).keyMap);

        // 3. Uninterruptible all-channel stop barrier + symmetric startConnection reset
        ShadowMoonBridge.resetCapturedEvents();
        CountDownLatch mouseInsideJni = new CountDownLatch(1);
        CountDownLatch releaseMouseJni = new CountDownLatch(1);
        AtomicBoolean mouseStillInJni = new AtomicBoolean(false);
        AtomicBoolean stopRanWhileMouseInJni = new AtomicBoolean(false);
        AtomicBoolean stopperPreservedInterrupt = new AtomicBoolean(false);

        ShadowMoonBridge.setDirectInputNativeCallHook(() -> {
            if (mouseInsideJni.getCount() > 0) {
                mouseStillInJni.set(true);
                mouseInsideJni.countDown();
                try {
                    releaseMouseJni.await(2, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                } finally {
                    mouseStillInJni.set(false);
                }
            }
        });
        ShadowMoonBridge.setStopConnectionNativeHook(() -> {
            if (mouseStillInJni.get()) {
                stopRanWhileMouseInJni.set(true);
            }
        });

        Thread mouseThread = new Thread(() -> MoonBridge.sendMouseMove((short) 5, (short) -3), "Test-InFlightMouse");
        mouseThread.start();
        assertTrue(mouseInsideJni.await(1, TimeUnit.SECONDS));

        Thread stopper = new Thread(() -> {
            MoonBridge.stopConnection();
            stopperPreservedInterrupt.set(Thread.currentThread().isInterrupted());
        }, "Test-UninterruptibleStopper");
        stopper.start();
        Thread.sleep(25L);

        // Interrupt stopper while sendMouseMoveNative is STILL inside C JNI!
        stopper.interrupt();
        Thread.sleep(30L);
        assertEquals("Interrupted stopConnection() MUST NOT bypass barrier while mouse JNI is in flight!",
                0, ShadowMoonBridge.getStopConnectionNativeCallCount());

        releaseMouseJni.countDown();
        mouseThread.join(1_500L);
        stopper.join(1_500L);

        assertFalse("stopConnectionNative() must never race an in-flight mouse JNI call",
                stopRanWhileMouseInJni.get());
        assertEquals(1, ShadowMoonBridge.getStopConnectionNativeCallCount());
        assertTrue("stopConnection() must restore Thread.currentThread().interrupt() on exit",
                stopperPreservedInterrupt.get());

        // Verify ALL direct input channels are gated closed after stopConnection()
        ShadowMoonBridge.setDirectInputNativeCallHook(null);
        int movesBefore = ShadowMoonBridge.getMouseMoveNativeCallCount();
        MoonBridge.sendMouseMove((short) 10, (short) 10);
        assertEquals("Post-stop sendMouseMove must be rejected by direct input gate",
                movesBefore, ShadowMoonBridge.getMouseMoveNativeCallCount());
        assertEquals(-2, MoonBridge.sendTouchEvent(MoonBridge.LI_TOUCH_EVENT_DOWN, 0, 0.5f, 0.5f, 1f, 0f, 0f, (short) 0));

        // Calling MoonBridge.startConnection(...) must symmetrically re-open all input channels!
        assertEquals(0, MoonBridge.startConnection(
                "10.144.144.1", "7.1.431.0", "3.27.0.0", "rtsp://10.144.144.1:48010",
                0, 1920, 1080, 60, 20000, 1392, 0,
                MoonBridge.AUDIO_CONFIGURATION_STEREO.toInt(), MoonBridge.VIDEO_FORMAT_H264,
                6000, new byte[16], new byte[16], 0,
                MoonBridge.COLORSPACE_REC_709, MoonBridge.COLOR_RANGE_LIMITED));
        assertTrue(MoonBridge.isAcceptingInputForTest());
        MoonBridge.sendMouseMove((short) 4, (short) 4);
        assertEquals(movesBefore + 1, ShadowMoonBridge.getMouseMoveNativeCallCount());
    }

    @Test
    public void testP1Mic480SampleShortReadAccumulatorZeroPhaseSlipAndZoomedUpdateMousePosition() {
        // 1. Feed irregular non-multiple-of-3 short reads (192, 256, 333, 179, 511, ...) totaling 25 * 480 samples
        Context ctx = ApplicationProvider.getApplicationContext();
        VibeDuplexMicController mic = new VibeDuplexMicController(ctx);
        final int totalFrames = 25;
        final int totalSamples = totalFrames * VibeDuplexMicController.SAMPLES_PER_10MS_FRAME; // 12,000
        short[] continuous48k = new short[totalSamples];
        for (int n = 0; n < totalSamples; n++) {
            double phase = (2.0 * Math.PI * 1_000.0 * n) / 48_000.0;
            continuous48k[n] = (short) Math.round(22_000.0 * Math.sin(phase));
        }

        int[] irregularReads = new int[]{192, 256, 333, 179, 511, 64, 127, 385, 299};
        List<byte[]> emittedPackets = new ArrayList<>();
        int cursor = 0;
        int step = 0;
        while (cursor < totalSamples) {
            int chunk = Math.min(irregularReads[step % irregularReads.length], totalSamples - cursor);
            mic.ingestCapturedPcmSamples(continuous48k, cursor, chunk, (pcm480, encoded164) -> {
                assertEquals(480, pcm480.length);
                assertEquals(164, encoded164.length);
                emittedPackets.add(Arrays.copyOf(encoded164, encoded164.length));
            });
            cursor += chunk;
            step++;
        }

        assertEquals("12,000 samples across irregular short reads must emit exact 25 complete 10ms frames",
                totalFrames, emittedPackets.size());
        assertEquals(0, mic.getAccumulatedSampleCountForTest());

        short[] decoded16k = new short[totalFrames * 160];
        for (int f = 0; f < totalFrames; f++) {
            byte[] pkt = emittedPackets.get(f);
            int headerSamples = (pkt[2] & 0xFF) | ((pkt[3] & 0xFF) << 8);
            assertEquals("Every emitted packet must represent an exact 480-sample frame", 480, headerSamples);
            for (int i = 0; i < 160; i++) {
                decoded16k[f * 160 + i] = VibeDuplexMicController.muLawToLinear16(pkt[4 + i]);
            }
        }
        int maxBoundaryDelta = 0;
        for (int f = 1; f < totalFrames; f++) {
            int b = f * 160;
            maxBoundaryDelta = Math.max(maxBoundaryDelta, Math.abs((int) decoded16k[b] - (int) decoded16k[b - 1]));
        }
        assertTrue("Short-read accumulator must eliminate zero-pad clicks & 3:1 phase slip (maxDelta="
                + maxBoundaryDelta + ")", maxBoundaryDelta < 11_500);

        // 2. Zoomed updateMousePosition scale normalization + MouseModeOption dead-file removal
        assertFalse("Dead MouseModeOption.java must be deleted",
                resolveModuleFile("src/main/java/com/limelight/utils/MouseModeOption.java").exists());

        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(ctx);
        game.conn = createDummyConnection(ctx);
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);

        FrameLayout outerView = new FrameLayout(ctx);
        StreamContainer container = new StreamContainer(ctx, null);
        container.init(game, game.prefConfig);
        container.layout(0, 0, 1000, 500);
        container.setPivotX(0f);
        container.setPivotY(0f);
        container.setX(100f);
        container.setY(50f);
        android.view.SurfaceView innerSurface = container.getSurfaceView();
        innerSurface.layout(0, 0, 1000, 500);
        innerSurface.setPivotX(0f);
        innerSurface.setPivotY(0f);
        innerSurface.setScaleX(2.0f);
        innerSurface.setScaleY(2.0f);
        game.streamContainer = container;

        ShadowMoonBridge.resetCapturedEvents();
        long now = SystemClock.uptimeMillis();
        // Outer touch at (900, 450) with container offset (100, 50) and 2.0x innerSurface zoom ->
        // container=(800, 400) -> innerSurface=((800 - 0) / 2.0, (400 - 0) / 2.0) = (400, 200)!
        MotionEvent outerMouseMove = MotionEvent.obtain(
                now, now, MotionEvent.ACTION_HOVER_MOVE, 900f, 450f, 0);
        game.touchPointerController.dispatchUpdateMousePositionForTest(outerView, outerMouseMove);
        outerMouseMove.recycle();

        // Direct touch on streamContainer at (600, 300) under 2.0x innerSurface zoom -> (300, 150)!
        MotionEvent directMouseMove = MotionEvent.obtain(
                now, now + 5L, MotionEvent.ACTION_HOVER_MOVE, 600f, 300f, 0);
        game.touchPointerController.dispatchUpdateMousePositionForTest(container, directMouseMove);
        directMouseMove.recycle();

        List<ShadowMoonBridge.CapturedMousePositionPacket> mousePos = ShadowMoonBridge.getCapturedMousePositions();
        assertEquals(2, mousePos.size());
        assertEquals(400, mousePos.get(0).x);
        assertEquals(200, mousePos.get(0).y);
        assertEquals(1000, mousePos.get(0).referenceWidth);
        assertEquals(500, mousePos.get(0).referenceHeight);
        assertEquals(300, mousePos.get(1).x);
        assertEquals(150, mousePos.get(1).y);
    }

    @Test
    public void testAbiR401NativeTouchAndPopVideoJniSignaturesZeroAlloc40ByteLePackingAndP2Hygiene() throws Exception {
        // 1. Verify exact JNI declarations nativeSendTouchFrame ((JIIJI[B)I) and nativePopVideoFrame ((J[B[I)I)
        Method sendTouchM = VibeQuicNativeBridge.class.getDeclaredMethod(
                "nativeSendTouchFrame", long.class, int.class, int.class, long.class, int.class, byte[].class);
        assertTrue(Modifier.isPublic(sendTouchM.getModifiers()) && Modifier.isStatic(sendTouchM.getModifiers())
                && Modifier.isNative(sendTouchM.getModifiers()));
        assertEquals(int.class, sendTouchM.getReturnType());

        Method popVideoM = VibeQuicNativeBridge.class.getDeclaredMethod(
                "nativePopVideoFrame", long.class, byte[].class, int[].class);
        assertTrue(Modifier.isPublic(popVideoM.getModifiers()) && Modifier.isStatic(popVideoM.getModifiers())
                && Modifier.isNative(popVideoM.getModifiers()));
        assertEquals(int.class, popVideoM.getReturnType());

        // 2. Verify ThreadLocal zero-allocation exact-length 8-byte-aligned buffer reuse (16B + 48B * contactCount)
        byte[] buf2First = VibeTouchPacketEncoder.acquireThreadLocalBatchBuffer(2);
        byte[] buf2Second = VibeTouchPacketEncoder.acquireThreadLocalBatchBuffer(2);
        assertEquals(112, buf2First.length);
        assertSame("ThreadLocal 16B+48B*N batch packer must reuse exact buffer with zero heap allocation",
                buf2First, buf2Second);

        // 3. End-to-end GameStylusAndTouchPacketSender -> VibeSessionCoordinator -> 40B LE wire layout
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        Context ctx = ApplicationProvider.getApplicationContext();
        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(ctx);
        game.prefConfig.enableTouchSensitivity = false;
        game.conn = createDummyConnection(ctx);
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);

        StreamContainer container = new StreamContainer(ctx, null);
        container.layout(0, 0, 1000, 500);
        game.streamContainer = container;

        VibeSessionCoordinator vsp = new VibeSessionCoordinator(activity, game.prefConfig, 1000, 500);
        vsp.bindActiveTransportHandle(4242L, null);
        game.vibeSessionCoordinator = vsp;

        List<byte[]> capturedFrames = new ArrayList<>();
        AtomicInteger lastContactCount = new AtomicInteger(0);
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(
                (handle, trackId, frameSeq, clientTsUs, contactCount, packedBatch) -> {
                    assertEquals(4242L, handle);
                    assertEquals(VibeTouchPacketEncoder.batchByteLength(contactCount), packedBatch.length);
                    assertEquals(0, packedBatch.length % 8);
                    lastContactCount.set(contactCount);
                    capturedFrames.add(Arrays.copyOf(packedBatch, packedBatch.length));
                    return 0;
                });

        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[]{
                new MotionEvent.PointerProperties(), new MotionEvent.PointerProperties()
        };
        props[0].id = 2;
        props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
        props[1].id = 7;
        props[1].toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[]{
                new MotionEvent.PointerCoords(), new MotionEvent.PointerCoords()
        };
        coords[0].x = 250f;
        coords[0].y = 125f;
        coords[0].pressure = 0.75f;
        coords[1].x = 800f;
        coords[1].y = 400f;
        coords[1].pressure = 0.50f;

        MotionEvent twoFingerMove = MotionEvent.obtain(
                1000L, 1005L, MotionEvent.ACTION_MOVE, 2, props, coords,
                0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        assertTrue(game.touchPointerController.getPacketSenderForTest().trySendTouchEvent(container, twoFingerMove));
        twoFingerMove.recycle();

        assertEquals("VSP vsp.touch.v1 active path must NOT duplicate onto legacy NvConnection",
                0, ShadowMoonBridge.getCapturedTouchPoints().size());
        assertEquals(1, capturedFrames.size());
        assertEquals(2, lastContactCount.get());
        byte[] wire112 = capturedFrames.get(0);
        assertEquals(1005_000L, VibeTouchPacketEncoder.readLongLe(wire112, 0));
        assertEquals(2, wire112[13] & 0xFF);
        int c0 = VibeTouchPacketEncoder.contactOffset(0);
        int c1 = VibeTouchPacketEncoder.contactOffset(1);
        assertEquals(16, c0);
        assertEquals(64, c1);
        // Contact 0 (offset 16..63)
        assertEquals(2, VibeTouchPacketEncoder.readIntLe(wire112, c0));
        assertEquals(VibeProtocolConstants.TOUCH_TOOL_FINGER, VibeTouchPacketEncoder.readIntLe(wire112, c0 + 4));
        assertEquals(VibeProtocolConstants.TOUCH_PHASE_MOVE, VibeTouchPacketEncoder.readIntLe(wire112, c0 + 8));
        assertEquals(0.25f, VibeTouchPacketEncoder.readFloatLe(wire112, c0 + 12), 0.001f);
        assertEquals(0.25f, VibeTouchPacketEncoder.readFloatLe(wire112, c0 + 16), 0.001f);
        assertEquals(0.75f, VibeTouchPacketEncoder.readFloatLe(wire112, c0 + 20), 0.001f);
        // Contact 1 (offset 64..111)
        assertEquals(7, VibeTouchPacketEncoder.readIntLe(wire112, c1));
        assertEquals(0.80f, VibeTouchPacketEncoder.readFloatLe(wire112, c1 + 12), 0.001f);
        assertEquals(0.80f, VibeTouchPacketEncoder.readFloatLe(wire112, c1 + 16), 0.001f);
        assertEquals(0.50f, VibeTouchPacketEncoder.readFloatLe(wire112, c1 + 20), 0.001f);
        vsp.destroy();

        // 4. [P2] AndroidAudioRenderer single-writer pendingPlayheadReset + ProGuard & @SerializedName checks
        AndroidAudioRenderer audio = new AndroidAudioRenderer(ctx, false);
        assertFalse(audio.isPendingPlayheadResetForTest());
        audio.setMuted(true);
        assertTrue("setMuted must arm AtomicBoolean pendingPlayheadReset instead of mutating 64-bit playhead across threads",
                audio.isPendingPlayheadResetForTest());
        audio.cleanup();

        String proguard = new String(Files.readAllBytes(
                resolveModuleFile("proguard-rules.pro").toPath()), StandardCharsets.UTF_8);
        assertFalse("Ghost com.limelight.easytier.SettingsProfile rule must be removed",
                proguard.contains("com.limelight.easytier.SettingsProfile"));
        assertTrue(proguard.contains("com.limelight.profiles.SettingsProfile"));

        for (Class<?> dto : new Class<?>[]{
                KeyConfigHelper.ShortcutFile.class,
                KeyConfigHelper.Shortcut.class,
                VibeEd25519IdentityManager.PinnedHostRecord.class
        }) {
            for (Field f : dto.getDeclaredFields()) {
                int mod = f.getModifiers();
                if (Modifier.isStatic(mod) || Modifier.isTransient(mod) || f.isSynthetic()) {
                    continue;
                }
                assertNotNull("Field " + dto.getName() + "." + f.getName() + " must carry @SerializedName",
                        f.getAnnotation(SerializedName.class));
            }
        }

        Gson gson = new Gson();
        KeyConfigHelper.ShortcutFile sf = new KeyConfigHelper.ShortcutFile(Collections.singletonList(
                new KeyConfigHelper.Shortcut("s1", "TaskMgr", true, Arrays.asList("VK_LCONTROL", "VK_LSHIFT", "VK_ESCAPE"))));
        KeyConfigHelper.ShortcutFile parsedSf = gson.fromJson(gson.toJson(sf), KeyConfigHelper.ShortcutFile.class);
        assertEquals("TaskMgr", parsedSf.data.get(0).name);
        assertTrue(parsedSf.data.get(0).sticky);

        // 5. Enforce < 800 lines across 100% of production .java files
        File mainJavaRoot = resolveModuleFile("src/main/java");
        List<Path> allJava;
        try (Stream<Path> walk = Files.walk(mainJavaRoot.toPath())) {
            allJava = walk.filter(p -> p.toString().endsWith(".java")).collect(Collectors.toList());
        }
        for (Path p : allJava) {
            long lines = Files.lines(p, StandardCharsets.UTF_8).count();
            assertTrue("Production file " + p + " must stay strictly < 800 lines (actual=" + lines + ")",
                    lines < 800L);
        }
    }
}
