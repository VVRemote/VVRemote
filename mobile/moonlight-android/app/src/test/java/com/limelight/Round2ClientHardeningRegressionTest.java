package com.limelight;

import android.app.Activity;
import android.content.Context;
import android.os.Handler;
import android.os.SystemClock;
import android.view.Display;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.widget.FrameLayout;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.binding.input.ImeCommitRouter;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardController;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardLayoutController;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.MediaCodecRecoveryCoordinator;
import com.limelight.easytier.EasyTierController;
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
import com.limelight.utils.WindowsVkConstants;
import com.limelight.vibe.NetworkHandoverCoordinator;
import com.limelight.vibe.VibeDuplexMicController;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeVsyncFramePacer;

import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.mockito.Mockito;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.ByteArrayOutputStream;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

@Config(sdk = {33}, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class Round2ClientHardeningRegressionTest {

    @BeforeClass
    public static void installLogSuppressor() {
        TestLogSuppressor.install();
    }

    @Before
    public void resetState() {
        ShadowMoonBridge.resetCapturedEvents();
        EasyTierController.setEnforceMainThreadGuardForTest(true);
    }

    private static NvConnection createDummyConnection(Context ctx) {
        StreamConfiguration streamCfg = new StreamConfiguration.Builder()
                .setApp(new NvApp("Desktop", "desktop-uuid", 1, false))
                .setResolution(1280, 720)
                .setRefreshRate(60)
                .setBitrate(10000)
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
    public void testLocked13ArgPointerJni4ArgHandoverAnd4ArgLtrConfirmInHostSo() throws Exception {
        assertTrue("Prebuilt host x86_64 libeasytier_android_jni.so must load cleanly",
                VibeQuicNativeBridge.isNativeLoaded());

        Method sendPtr = VibeQuicNativeBridge.class.getDeclaredMethod(
                "nativeSendPointerKeyAndWheel",
                long.class, int.class, int.class, int.class, int.class, int.class,
                int.class, int.class, int.class, boolean.class, boolean.class, int.class, int.class);
        assertTrue(Modifier.isNative(sendPtr.getModifiers()));
        assertEquals(int.class, sendPtr.getReturnType());

        Method handover = VibeQuicNativeBridge.class.getDeclaredMethod(
                "nativeNotifyPathHandover",
                long.class, long.class, int.class, String.class);
        assertTrue(Modifier.isNative(handover.getModifiers()));
        assertEquals(int.class, handover.getReturnType());

        Method confirmLtr = VibeQuicNativeBridge.class.getDeclaredMethod(
                "nativeConfirmHardwareLtrDecoded",
                long.class, int.class, int.class, int.class);
        assertTrue(Modifier.isNative(confirmLtr.getModifiers()));
        assertEquals(int.class, confirmLtr.getReturnType());

        // Live invocation into Rust JNI exports with both 0L and non-zero clientHandle > 0L (traversing full 13-arg stack frame)
        for (long h : new long[]{0L, 0x7FFF_0099L}) {
            assertTrue(VibeQuicNativeBridge.nativeSendPointerKeyAndWheel(
                    h, 0, 7, 120, -45, VibeProtocolConstants.POINTER_MODE_ABSOLUTE_NORM,
                    120, -120, 1, true, true, 3,
                    VibeQuicNativeBridge.packEdgeVkCode(WindowsVkConstants.VK_RETURN, true)) < 0);
            assertTrue(VibeQuicNativeBridge.nativeNotifyPathHandover(h, 1001L, 1, "10.144.144.1:48443") < 0);
            assertTrue(VibeQuicNativeBridge.nativeConfirmHardwareLtrDecoded(h, 0, 2, 900) < 0);
        }
    }

    @Test
    public void testEarlyExitNullGuardsDisplayListenerCleanupAndStaticGameInstanceElimination() {
        // 1. Raw static Game.instance field must not exist; CAS clearActiveSession prevents recreate() clobbering
        try {
            Game.class.getDeclaredField("instance");
            fail("Raw static Game.instance must be removed in favor of AtomicReference");
        } catch (NoSuchFieldException expected) {
            // expected
        }

        Game oldGame = new Game();
        Game newGame = new Game();
        Game.setActiveSession(oldGame);
        assertSame(oldGame, Game.getActiveSession());
        Game.setActiveSession(newGame);
        Game.clearActiveSession(oldGame); // Old activity onDestroy after recreate() must NOT clear newGame
        assertSame(newGame, Game.getActiveSession());
        Game.clearActiveSession(newGame);

        // 2. Early-exit state (conn == null, keyboardTranslator == null) must never NPE on key/touch/mouse entry points
        Game earlyExitGame = new Game();
        assertFalse(earlyExitGame.keyboardInputController.handleKeyDown(
                new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK)));
        assertFalse(earlyExitGame.keyboardInputController.handleKeyUp(
                new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK)));
        earlyExitGame.keyboardInputController.handleEvdevKeyboardEvent(true, (short) KeyEvent.KEYCODE_ESCAPE);

        long now = SystemClock.uptimeMillis();
        MotionEvent touchDown = MotionEvent.obtain(now, now, MotionEvent.ACTION_DOWN, 50f, 60f, 0);
        assertFalse(earlyExitGame.touchPointerController.handleMotionEvent(null, touchDown));
        touchDown.recycle();
        earlyExitGame.touchPointerController.handleEvdevOrVirtualMouseButton(1, true);
        earlyExitGame.touchPointerController.toggleMouseLocalCursor();
        earlyExitGame.touchPointerController.selectMouseMode(ApplicationProvider.getApplicationContext());
        earlyExitGame.touchPointerController.refreshVirtualMouse();

        // 3. MediaCodecDecoderRenderer.cleanup() unregisters DisplayListener; dynamic DisplayId resolution works
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        VibeVsyncFramePacer pacer = VibeVsyncFramePacer.fromContext(activity, Display.DEFAULT_DISPLAY, 6000);
        assertEquals(Display.DEFAULT_DISPLAY, pacer.getObservedDisplayId());
        assertTrue(pacer.isDisplayListenerAttached());

        MediaCodecHelper.initialize(activity, "Adreno");
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(
                activity, prefs, e -> {}, 0, false, false, false, "Adreno", text -> {});
        assertTrue(renderer.getVsyncFramePacer().isDisplayListenerAttached());
        renderer.cleanup();
        assertFalse("decoderRenderer.cleanup() must unregister DisplayListener on early exit",
                renderer.getVsyncFramePacer().isDisplayListenerAttached());
        pacer.release();
        assertFalse(pacer.isDisplayListenerAttached());

        // 4. KeyBoardController & KeyBoardLayoutController preserve in-memory prefConfig without re-reading disk
        prefs.enableKeyboardSquare = !prefs.enableKeyboardSquare;
        boolean mutatedSquare = prefs.enableKeyboardSquare;
        NvConnection conn = createDummyConnection(activity);
        KeyBoardController kb = new KeyBoardController(
                conn, new FrameLayout(activity), activity, prefs, null);
        kb.show();
        assertEquals("KeyBoardController.show() must preserve in-memory prefConfig without disk overwrite",
                mutatedSquare, kb.isSquareButtons());

        KeyBoardLayoutController layoutCtrl = new KeyBoardLayoutController(
                new FrameLayout(activity), activity, prefs, null);
        assertSame(prefs, layoutCtrl.getPrefConfig());
    }

    @Test
    public void testVspPairedIdentityLookupAndZeroHandleHardwareMicrophoneGate() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        prefs.enableVspQuicTransport = true;
        prefs.enableVspDuplexMic = true;

        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(activity);
        String validPubHex = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
        idMgr.pinHostPublicKey("10.144.144.1:48443", validPubHex, 0x7);
        idMgr.pinHostPublicKey("uuid-host-01", validPubHex, 0x7);

        VibeEd25519IdentityManager.PinnedHostRecord matchedByEndpoint =
                idMgr.findPinnedHostForSession("10.144.144.1", 47989, null);
        assertNotNull(matchedByEndpoint);
        assertEquals(validPubHex, matchedByEndpoint.serverPubKeyHex);
        assertEquals("10.144.144.1:48443",
                VibeEd25519IdentityManager.resolveVspServerEndpoint("10.144.144.1", 47989, matchedByEndpoint));

        VibeEd25519IdentityManager.PinnedHostRecord matchedByUuid =
                idMgr.findPinnedHostForSession("192.168.1.20", 47989, "uuid-host-01");
        assertNotNull(matchedByUuid);
        assertEquals(validPubHex, matchedByUuid.serverPubKeyHex);

        // Hardware AudioRecord gate: when activeClientHandle == 0L, starting mic MUST be rejected immediately
        VibeDuplexMicController micCtrl = new VibeDuplexMicController(activity);
        assertEquals(0L, micCtrl.getActiveClientHandle());
        assertFalse("VibeDuplexMicController.start() must return false when activeClientHandle == 0L",
                micCtrl.start());
        assertFalse(micCtrl.isRunning());

        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        assertEquals(0L, coord.getActiveVspClientHandle());
        assertFalse("VibeSessionCoordinator.toggleDuplexMic must refuse hardware mic capture when handle == 0L",
                coord.toggleDuplexMic(false));
        assertFalse(coord.isDuplexMicActive());

        for (Thread t : Thread.getAllStackTraces().keySet()) {
            assertFalse("No Vsp-DuplexMic thread may run when activeClientHandle == 0L",
                    "Vsp-DuplexMic".equals(t.getName()) && t.isAlive());
        }
        coord.destroy();
    }

    @Test
    public void testScreenOff500msRecoveryTimeoutTakeoverAndSurfaceDetachContracts() throws Exception {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        MediaCodecHelper.initialize(activity, "Adreno");
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(
                activity, prefs, e -> {}, 0, false, false, false, "Adreno", text -> {});

        // 1. Pre-start detachSurfaceForBackground() must pre-create 16x16 placeholderSurface -> renderTarget != null
        renderer.detachSurfaceForBackground();
        Surface placeholder = renderer.getRenderTargetForTest();
        assertNotNull("detachSurfaceForBackground before rendererThread start must pre-assign 16x16 placeholderSurface",
                placeholder);
        assertTrue(placeholder.isValid());

        // 2. Screen-off 500ms quiescence timeout auto-fills CR_FLAG_CHOREOGRAPHER when VSync is halted
        renderer.getRenderLoopForTest().setForceChoreographerActiveForTest(true);
        MediaCodecRecoveryCoordinator recovery = renderer.getRecoveryCoordinatorForTest();
        recovery.scheduleReset();
        assertTrue(recovery.isRecoveryPending());

        CountDownLatch workerEnteredBarrier = new CountDownLatch(1);
        AtomicBoolean inputRecovered = new AtomicBoolean(false);
        AtomicLong elapsedMs = new AtomicLong(0L);

        Thread inputSimThread = new Thread(() -> {
            long t0Ns = System.nanoTime();
            workerEnteredBarrier.countDown();
            // Flag 0x1 (INPUT) | 0x2 (RENDER) without 0x4 (CHOREOGRAPHER, simulating halted screen-off VSync)
            boolean didRecover = recovery.doCodecRecoveryIfRequired(0x1 | 0x2);
            elapsedMs.set((System.nanoTime() - t0Ns) / 1_000_000L);
            inputRecovered.set(didRecover);
        }, "Test-ScreenOffRecovery");
        inputSimThread.start();
        assertTrue(workerEnteredBarrier.await(1, TimeUnit.SECONDS));
        inputSimThread.join(2500L);

        assertFalse("Screen-off recovery thread must NOT deadlock waiting for Choreographer",
                inputSimThread.isAlive());
        assertTrue("500ms timeout must auto-fill CR_FLAG_CHOREOGRAPHER and complete recovery",
                inputRecovered.get());
        assertFalse(recovery.isRecoveryPending());
        assertTrue("Timeout takeover should trigger after ~500ms barrier window (elapsed=" + elapsedMs.get() + "ms)",
                elapsedMs.get() >= 450L && elapsedMs.get() < 2000L);

        renderer.getRenderLoopForTest().setForceChoreographerActiveForTest(false);
        renderer.cleanup();
    }

    @Test
    public void testNetworkHandoverOnLostResetsCommittedHandleAndEasyTierMainThreadGuard() throws Exception {
        Context ctx = ApplicationProvider.getApplicationContext();
        AtomicInteger handoverCallbacks = new AtomicInteger(0);
        CountDownLatch handoverCallbackLatch = new CountDownLatch(1);
        NetworkHandoverCoordinator handover = new NetworkHandoverCoordinator(
                ctx,
                () -> 0L,
                () -> "10.144.144.1:48443",
                () -> {
                    handoverCallbacks.incrementAndGet();
                    handoverCallbackLatch.countDown();
                });

        handover.seedInitialNetworkHandle(501L);
        handover.start();
        assertEquals(501L, handover.getCommittedNetworkHandle());
        assertEquals(0, handover.getHandoverEpoch());

        // Unrelated network lost does NOT clear active 501L handle
        handover.onNetworkHandleLost(999L);
        assertEquals(501L, handover.getCommittedNetworkHandle());

        // Active network 501L lost resets committedNetworkHandle to 0L
        handover.onNetworkHandleLost(501L);
        assertEquals(0L, handover.getCommittedNetworkHandle());

        // Re-acquiring 501L after onLost now triggers an actual path handover epoch increment
        handover.onNetworkHandleAvailable(501L);
        assertTrue("Post-handover completion callback must fire after debounce + route refresh",
                handoverCallbackLatch.await(1, TimeUnit.SECONDS));
        assertEquals(501L, handover.getCommittedNetworkHandle());
        assertEquals(1, handover.getHandoverEpoch());
        assertEquals(1, handoverCallbacks.get());
        handover.stop();

        // EasyTierController UI main-thread prohibition guard
        EasyTierController et = EasyTierController.getInstance(ctx);
        try {
            et.reconcileBlocking(false);
            fail("reconcileBlocking on UI main thread must throw IllegalStateException");
        } catch (IllegalStateException expected) {
            assertTrue(expected.getMessage().contains("reconcileBlocking"));
        }

        try {
            et.queryNetworkSnapshotForDiagnostics();
            fail("queryNetworkSnapshotForDiagnostics on UI main thread must throw IllegalStateException");
        } catch (IllegalStateException expected) {
            assertTrue(expected.getMessage().contains("queryNetworkSnapshotForDiagnostics"));
        }

        AtomicReference<Throwable> bgError = new AtomicReference<>();
        Thread worker = new Thread(() -> {
            try {
                assertNotNull(et.queryNetworkSnapshotForDiagnostics());
            } catch (Throwable t) {
                bgError.set(t);
            }
        }, "Test-EasyTierDiagWorker");
        worker.start();
        worker.join(2000L);
        if (bgError.get() != null) {
            throw new AssertionError("Worker thread call must succeed", bgError.get());
        }
    }

    @Test
    public void testImeCursorBreak15sIdleNullByteFilterAnd10KbPasteBackoffZeroLoss() throws Exception {
        AtomicLong fakeClockMs = new AtomicLong(1_000L);
        ByteArrayOutputStream wireOut = new ByteArrayOutputStream();
        List<Short> tappedVks = new ArrayList<>();

        ImeCommitRouter router = new ImeCommitRouter(
                null,
                (utf8, off, len) -> wireOut.write(utf8, off, len),
                (vk, flags) -> tappedVks.add(vk),
                fakeClockMs::get);

        assertTrue(router.commitText("A\0😀\0中"));
        assertEquals("A😀中", new String(wireOut.toByteArray(), StandardCharsets.UTF_8));
        assertEquals(3, router.getMirrorCodePointCount());

        fakeClockMs.addAndGet(14_999L);
        assertEquals(3, router.getMirrorCodePointCount());

        fakeClockMs.addAndGet(15_001L);
        assertEquals(0, router.getMirrorCodePointCount());

        assertTrue(router.commitText("🚀测试"));
        assertEquals(3, router.getMirrorCodePointCount());
        assertTrue(ImeCommitRouter.isCursorBreakingKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_LEFT)));
        assertTrue(ImeCommitRouter.isCursorBreakingKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_MOVE_HOME)));
        assertTrue(ImeCommitRouter.isCursorBreakingKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_NUMPAD_ENTER)));
        assertTrue(ImeCommitRouter.isCursorBreakingVk(WindowsVkConstants.VK_END));
        router.invalidateMirrorOnCursorBreak();
        assertEquals(0, router.getMirrorCodePointCount());

        // 10KB paste (> 10,240 bytes) hitting simulated LBQ_BOUND_EXCEEDED every 900 bytes -> 8ms backoff zero loss
        ShadowMoonBridge.resetCapturedEvents();
        ShadowMoonBridge.setSimulatedUtf8MaxBytesPerCall(900);

        StringBuilder sb = new StringBuilder(12_000);
        String unit = "粘贴测试Line-🚀𰻞👨‍👩‍👧‍👦-0123456789\n";
        while (sb.toString().getBytes(StandardCharsets.UTF_8).length < 10_500) {
            sb.append(unit);
        }
        String expectedClean = sb.toString();
        String payloadWithNulls = "\0" + expectedClean.substring(0, 500) + "\0" + expectedClean.substring(500) + "\0";

        MoonBridge.sendUtf8Text(payloadWithNulls);
        assertTrue("10KB paste must complete draining via 8ms background backoff executor",
                MoonBridge.awaitPendingUtf8DrainForTest(3_000L));
        assertTrue("Simulated LBQ_BOUND_EXCEEDED must split 10KB paste across multiple 8ms backoff batches",
                ShadowMoonBridge.getUtf8NativeCallCount() >= 10);

        ByteArrayOutputStream reassembled = new ByteArrayOutputStream();
        for (byte[] chunk : ShadowMoonBridge.getCapturedUtf8Payloads()) {
            String decodedChunk = new String(chunk, StandardCharsets.UTF_8);
            assertArrayEquals("Batch boundary must never tear a multi-byte UTF-8 code point",
                    decodedChunk.getBytes(StandardCharsets.UTF_8), chunk);
            for (byte b : chunk) {
                assertFalse("Null byte \\0 must never reach the wire", b == 0);
            }
            reassembled.write(chunk);
        }
        assertEquals("10KB paste must deliver 100% of characters in exact FIFO order with zero loss",
                expectedClean, new String(reassembled.toByteArray(), StandardCharsets.UTF_8));
    }

    @Test
    public void testHistoricalTouchAndPenTrajectorySamplingSensitivityPoolAnd15Tap42dBFir() throws Exception {
        Game gameActivity = Robolectric.buildActivity(Game.class).get();
        Context ctx = ApplicationProvider.getApplicationContext();
        gameActivity.prefConfig = PreferenceConfiguration.readPreferences(ctx);
        gameActivity.prefConfig.enableTouchSensitivity = true;
        gameActivity.prefConfig.touchSensitivityGlobal = true;
        gameActivity.prefConfig.touchSensitivityX = 120;
        gameActivity.prefConfig.touchSensitivityY = 120;
        gameActivity.conn = createDummyConnection(ctx);
        gameActivity.keyboardTranslator = new KeyboardTranslator(gameActivity.prefConfig);

        StreamContainer container = new StreamContainer(ctx, null);
        container.layout(0, 0, 1000, 500);
        gameActivity.streamContainer = container;

        GameStylusAndTouchPacketSender sender = gameActivity.touchPointerController.getPacketSenderForTest();
        assertEquals(10, sender.getSensitivityPoolCapacity());

        Field poolField = GameStylusAndTouchPacketSender.class.getDeclaredField("sensitivityPool");
        poolField.setAccessible(true);
        SensitivityBean[] initialPool = ((SensitivityBean[]) poolField.get(sender)).clone();

        long t0 = 1_000L;
        MotionEvent.PointerProperties[] touchProps = new MotionEvent.PointerProperties[]{
                new MotionEvent.PointerProperties()
        };
        touchProps[0].id = 0;
        touchProps[0].toolType = MotionEvent.TOOL_TYPE_FINGER;

        MotionEvent.PointerCoords[] c0 = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        c0[0].x = 100f;
        c0[0].y = 100f;
        c0[0].pressure = 0.4f;
        MotionEvent moveTouch = MotionEvent.obtain(
                t0, t0, MotionEvent.ACTION_MOVE, 1, touchProps, c0,
                0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);

        MotionEvent.PointerCoords[] c1 = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        c1[0].x = 200f;
        c1[0].y = 150f;
        c1[0].pressure = 0.5f;
        moveTouch.addBatch(t0 + 4L, c1, 0);

        MotionEvent.PointerCoords[] c2 = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        c2[0].x = 300f;
        c2[0].y = 200f;
        c2[0].pressure = 0.6f;
        moveTouch.addBatch(t0 + 8L, c2, 0);

        MotionEvent.PointerCoords[] c3 = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        c3[0].x = 400f;
        c3[0].y = 250f;
        c3[0].pressure = 0.7f;
        moveTouch.addBatch(t0 + 12L, c3, 0);

        assertEquals(3, moveTouch.getHistorySize());
        ShadowMoonBridge.resetCapturedEvents();
        assertTrue(sender.trySendTouchEvent(container, moveTouch));
        moveTouch.recycle();

        List<float[]> touchPts = ShadowMoonBridge.getCapturedTouchPoints();
        assertEquals("ACTION_MOVE with 3 historical points must emit 3 historical + 1 current = 4 packets",
                4, touchPts.size());
        assertTrue(touchPts.get(0)[0] < touchPts.get(1)[0]
                && touchPts.get(1)[0] < touchPts.get(2)[0]
                && touchPts.get(2)[0] < touchPts.get(3)[0]);

        MotionEvent.PointerProperties[] penProps = new MotionEvent.PointerProperties[]{
                new MotionEvent.PointerProperties()
        };
        penProps[0].id = 0;
        penProps[0].toolType = MotionEvent.TOOL_TYPE_STYLUS;
        MotionEvent movePen = MotionEvent.obtain(
                t0, t0, MotionEvent.ACTION_MOVE, 1, penProps, c0,
                0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_STYLUS, 0);
        movePen.addBatch(t0 + 4L, c1, 0);
        movePen.addBatch(t0 + 8L, c2, 0);
        assertEquals(2, movePen.getHistorySize());
        ShadowMoonBridge.resetCapturedEvents();
        assertTrue(sender.trySendPenEvent(container, movePen));
        movePen.recycle();
        assertEquals("Stylus ACTION_MOVE with 2 historical points must emit 2 + 1 = 3 pen packets",
                3, ShadowMoonBridge.getCapturedPenPoints().size());

        sender.clearSensitivityState();
        for (int pid = 0; pid < 30; pid++) {
            if (pid >= 10) {
                assertEquals("When all 10 active slots are occupied, 11th+ pointer must degrade to pass-through (null)",
                        null, sender.acquireSensitivityBean(pid));
                sender.releaseSensitivityBean(pid - 10);
            }
            SensitivityBean acquired = sender.acquireSensitivityBean(pid);
            boolean fromFixedPool = false;
            for (SensitivityBean preallocated : initialPool) {
                if (preallocated == acquired) {
                    fromFixedPool = true;
                    break;
                }
            }
            assertTrue("SensitivityBean must always come from fixed preallocated SensitivityBean[10] pool",
                    fromFixedPool);
        }

        // 2. 47-Tap Blackman-Harris Q15 symmetric anti-aliasing FIR (> 55 dB stopband attenuation across 8..24 kHz)
        assertEquals(47, VibeDuplexMicController.FIR_TAP_COUNT);
        short[] taps = VibeDuplexMicController.getFirQ15TapsCopy();
        assertEquals(47, taps.length);
        int tapSum = 0;
        for (short tap : taps) {
            tapSum += tap;
        }
        assertEquals("47-Tap Q15 FIR taps must sum to exact unity DC gain (32768)", 32768, tapSum);

        double dcDb = VibeDuplexMicController.evaluateFirMagnitudeDb(0.0);
        assertEquals("DC gain must be unity (0.0 dB)", 0.0, dcDb, 0.02);

        double pass3kHzDb = VibeDuplexMicController.evaluateFirMagnitudeDb(3_000.0);
        assertTrue("Voice passband at 3 kHz must remain clean (actual=" + pass3kHzDb + " dB)",
                pass3kHzDb > -1.0);

        for (double stopFreqHz : new double[]{8_000.0, 10_000.0, 12_000.0, 16_000.0, 20_000.0, 23_900.0}) {
            double stopDb = VibeDuplexMicController.evaluateFirMagnitudeDb(stopFreqHz);
            assertTrue("47-Tap FIR stopband at " + stopFreqHz + " Hz must attenuate > 55 dB (actual=" + stopDb + " dB)",
                    stopDb <= -55.0);
        }

        // Time-domain verification on a full-scale 16 kHz alias-band sine wave at 48 kHz sample rate
        short[] pcmTone = new short[400];
        short[] history46 = new short[VibeDuplexMicController.FIR_HISTORY_LEN];
        final double amp = 28_000.0;
        for (int n = 0; n < pcmTone.length; n++) {
            pcmTone[n] = (short) Math.round(amp * Math.sin(2.0 * Math.PI * 16_000.0 * n / 48_000.0));
        }
        double maxSteadyOut = 0.0;
        for (int n = 0; n < pcmTone.length; n++) {
            short y = VibeDuplexMicController.filterFir47Sample(pcmTone, n, history46);
            if (n >= 64) {
                maxSteadyOut = Math.max(maxSteadyOut, Math.abs((int) y));
            }
        }
        double timeDomainAttenDb = 20.0 * Math.log10(amp / Math.max(1.0, maxSteadyOut));
        assertTrue("Time-domain 16 kHz tone attenuation must exceed 55 dB (actual=" + timeDomainAttenDb + " dB)",
                timeDomainAttenDb > 55.0);
    }

    @Test
    public void testStreamInputDrainComboKeysRecognizes0x0100ExtendedFlag() {
        Context ctx = ApplicationProvider.getApplicationContext();
        NvConnection conn = createDummyConnection(ctx);
        StreamInputDrainCoordinator drain = new StreamInputDrainCoordinator();

        short numpadEnter = KeyConfigHelper.parseVkKeyCode("VK_NUMPAD_ENTER");
        short mainEnter = KeyConfigHelper.parseVkKeyCode("VK_RETURN");
        assertEquals((short) 0x010D, numpadEnter);
        assertEquals((short) 0x000D, mainEnter);

        ShadowMoonBridge.resetCapturedEvents();
        drain.sendComboKeys(conn, Mockito.mock(Handler.class), new short[]{numpadEnter, mainEnter}, 50L);

        List<ShadowMoonBridge.CapturedKeyPacket> pkts = ShadowMoonBridge.getCapturedKeyPackets();
        assertEquals(2, pkts.size());
        assertEquals((short) 0x800D, pkts.get(0).keyMap);
        assertEquals(KeyboardPacket.KEY_DOWN, pkts.get(0).keyDirection);
        assertEquals("VK_NUMPAD_ENTER (0x010D) must automatically set SS_KBE_FLAG_EXTENDED",
                MoonBridge.SS_KBE_FLAG_EXTENDED, pkts.get(0).flags);

        assertEquals((short) 0x800D, pkts.get(1).keyMap);
        assertEquals("Main VK_RETURN (0x000D) must NOT set SS_KBE_FLAG_EXTENDED",
                (byte) 0, pkts.get(1).flags);
    }
}
