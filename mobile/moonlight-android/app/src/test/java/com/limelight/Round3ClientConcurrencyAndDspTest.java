package com.limelight;

import android.app.Activity;
import android.content.Context;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.widget.FrameLayout;

import androidx.test.core.app.ApplicationProvider;

import com.google.gson.Gson;
import com.google.gson.annotations.SerializedName;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.MediaCodecRecoveryCoordinator;
import com.limelight.easytier.EasyTierTomlBuilder;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.profiles.SettingsProfile;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.ui.StreamContainer;
import com.limelight.vibe.VibeDuplexMicController;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeMediaCapCatalog;
import com.limelight.vibe.VibeSessionCoordinator;

import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.Modifier;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Collections;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.locks.ReentrantLock;
import java.util.stream.Collectors;
import java.util.stream.Stream;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

@Config(sdk = {33}, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class Round3ClientConcurrencyAndDspTest {

    @BeforeClass
    public static void installLogSuppressor() {
        TestLogSuppressor.install();
    }

    @Before
    public void resetState() {
        ShadowMoonBridge.resetCapturedEvents();
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        if (direct.exists()) {
            return direct;
        }
        return new File(moduleRelativePath);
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
    public void testOrderedKeyTextQueueCrossChannelCausalFifoAndStopConnectionMutexBarrier() throws Exception {
        ShadowMoonBridge.resetCapturedEvents();
        ShadowMoonBridge.setSimulatedUtf8MaxBytesPerCall(900);

        StringBuilder sb = new StringBuilder(11_000);
        String line = "因果序粘贴测试-🚀𰻞-0123456789ABCDEF\n";
        while (sb.toString().getBytes(StandardCharsets.UTF_8).length < 10_400) {
            sb.append(line);
        }
        final String fullPaste = sb.toString();

        MoonBridge.sendUtf8Text(fullPaste);
        assertTrue("10KB paste must leave remaining slices in OrderedKeyTextQueue",
                MoonBridge.getPendingCausalQueueSizeForTest() > 0);

        final short vkReturn = (short) 0x800D;
        MoonBridge.sendKeyboardInput(vkReturn, KeyboardPacket.KEY_DOWN, (byte) 0, (byte) 0);
        MoonBridge.sendKeyboardInput(vkReturn, KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
        MoonBridge.sendUtf8Text("<<AFTER_ENTER>>");

        assertTrue("OrderedKeyTextQueue must drain 10KB paste + keys + trailing text cleanly",
                MoonBridge.awaitPendingUtf8DrainForTest(3_500L));

        List<ShadowMoonBridge.CapturedWireTimelineEvent> timeline = ShadowMoonBridge.getCapturedWireTimeline();
        int firstKeyIndex = -1;
        int secondKeyIndex = -1;
        ByteArrayOutputStream beforeKeysUtf8 = new ByteArrayOutputStream();
        ByteArrayOutputStream afterKeysUtf8 = new ByteArrayOutputStream();

        for (int i = 0; i < timeline.size(); i++) {
            ShadowMoonBridge.CapturedWireTimelineEvent ev = timeline.get(i);
            if (ev.isKey) {
                if (firstKeyIndex < 0) {
                    firstKeyIndex = i;
                } else {
                    secondKeyIndex = i;
                }
            } else if (firstKeyIndex < 0) {
                beforeKeysUtf8.write(ev.utf8Bytes);
            } else {
                afterKeysUtf8.write(ev.utf8Bytes);
            }
        }

        assertTrue("Both VK_RETURN key events must be delivered", firstKeyIndex > 5 && secondKeyIndex == firstKeyIndex + 1);
        assertEquals("100% of 10KB paste bytes must arrive strictly BEFORE VK_RETURN",
                fullPaste, new String(beforeKeysUtf8.toByteArray(), StandardCharsets.UTF_8));
        assertEquals(KeyboardPacket.KEY_DOWN, timeline.get(firstKeyIndex).keyPacket.keyDirection);
        assertEquals(KeyboardPacket.KEY_UP, timeline.get(secondKeyIndex).keyPacket.keyDirection);
        assertEquals("Trailing text queued after VK_RETURN must arrive strictly AFTER VK_RETURN",
                "<<AFTER_ENTER>>", new String(afterKeysUtf8.toByteArray(), StandardCharsets.UTF_8));

        ShadowMoonBridge.resetCapturedEvents();
        ShadowMoonBridge.setSimulatedUtf8MaxBytesPerCall(400);

        CountDownLatch enteredJniLatch = new CountDownLatch(1);
        CountDownLatch allowJniExitLatch = new CountDownLatch(1);
        AtomicBoolean stopNativeSawCleanQuiescedState = new AtomicBoolean(false);
        AtomicBoolean stopNativeEnteredBeforeJniExited = new AtomicBoolean(false);
        AtomicBoolean jniStillInside = new AtomicBoolean(false);

        ShadowMoonBridge.setUtf8NativeCallHook(() -> {
            if (enteredJniLatch.getCount() > 0) {
                jniStillInside.set(true);
                enteredJniLatch.countDown();
                try {
                    allowJniExitLatch.await(2, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                } finally {
                    jniStillInside.set(false);
                }
            }
        });
        ShadowMoonBridge.setStopConnectionNativeHook(() -> {
            if (jniStillInside.get()) {
                stopNativeEnteredBeforeJniExited.set(true);
            }
            stopNativeSawCleanQuiescedState.set(
                    !MoonBridge.isAcceptingInputForTest()
                            && MoonBridge.getInFlightInputJniCountForTest() == 0
                            && MoonBridge.getPendingCausalQueueSizeForTest() == 0);
        });

        Thread senderThread = new Thread(() -> MoonBridge.sendUtf8Text(fullPaste), "Test-InFlightUtf8Sender");
        senderThread.start();
        assertTrue(enteredJniLatch.await(1, TimeUnit.SECONDS));

        Thread stopperThread = new Thread(MoonBridge::stopConnection, "Test-StopConnection");
        stopperThread.start();
        Thread.sleep(35L);
        assertEquals("stopConnectionNative() must NOT run while sendUtf8BytesNative is still in flight",
                0, ShadowMoonBridge.getStopConnectionNativeCallCount());

        allowJniExitLatch.countDown();
        senderThread.join(1500L);
        stopperThread.join(1500L);

        assertFalse("stopConnectionNative() must never race an in-flight input JNI call",
                stopNativeEnteredBeforeJniExited.get());
        assertTrue("stopConnectionNative() must observe acceptingInput=false, inFlight=0, queueSize=0",
                stopNativeSawCleanQuiescedState.get());
        assertEquals(1, ShadowMoonBridge.getStopConnectionNativeCallCount());

        int callsBeforePostStop = ShadowMoonBridge.getUtf8NativeCallCount();
        MoonBridge.sendUtf8Text("post-stop-ignored");
        MoonBridge.sendKeyboardInput(vkReturn, KeyboardPacket.KEY_DOWN, (byte) 0, (byte) 0);
        assertEquals("Post-stop inputs must be rejected before reaching JNI",
                callsBeforePostStop, ShadowMoonBridge.getUtf8NativeCallCount());
        assertTrue(ShadowMoonBridge.getCapturedKeyPackets().isEmpty());
    }

    @Test
    public void testMediaCodecGlobalLockTotalOrderAnd60msDetachTimeoutSafetyFallback() throws Exception {
        String rendererSrc = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/binding/video/MediaCodecDecoderRenderer.java").toPath()),
                StandardCharsets.UTF_8);
        String recoverySrc = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/binding/video/MediaCodecRecoveryCoordinator.java").toPath()),
                StandardCharsets.UTF_8);
        String loopSrc = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/binding/video/MediaCodecOutputRenderLoop.java").toPath()),
                StandardCharsets.UTF_8);

        int recSyncIdx = rendererSrc.indexOf("synchronized (recoveryCoordinator.getMonitor())");
        int relLockIdx = rendererSrc.indexOf("outputSurfaceReleaseLock.lock()");
        assertTrue("executePendingSurfaceSwapOnRenderThread must lock codecRecoveryMonitor BEFORE outputSurfaceReleaseLock",
                recSyncIdx >= 0 && relLockIdx > recSyncIdx);
        assertTrue("MediaCodecRecoveryCoordinator.executeQuiescedRecoveryLocked must nest outputSurfaceReleaseLock",
                recoverySrc.contains("r.outputSurfaceReleaseLock.lock()"));
        int loopRecSync = loopSrc.indexOf("synchronized (r.getCodecRecoveryMonitor())");
        int loopRelLock = loopSrc.indexOf("r.outputSurfaceReleaseLock.lock()", loopRecSync);
        assertTrue("MediaCodecOutputRenderLoop surface swap must lock codecRecoveryMonitor BEFORE outputSurfaceReleaseLock",
                loopRecSync >= 0 && loopRelLock > loopRecSync);

        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        MediaCodecHelper.initialize(activity, "Adreno");
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(
                activity, prefs, e -> {}, 0, false, false, false, "Adreno", text -> {});

        final Object monitor1 = renderer.getCodecRecoveryMonitorForTest();
        final ReentrantLock lock2 = renderer.getOutputSurfaceReleaseLockForTest();
        final Object lock3 = renderer.getSurfaceSwitchLockForTest();
        MediaCodecRecoveryCoordinator recovery = renderer.getRecoveryCoordinatorForTest();

        AtomicBoolean lockOrderError = new AtomicBoolean(false);
        Thread contenderA = new Thread(() -> {
            for (int i = 0; i < 60; i++) {
                synchronized (monitor1) {
                    lock2.lock();
                    try {
                        synchronized (lock3) {
                            if (!lock2.isHeldByCurrentThread()) {
                                lockOrderError.set(true);
                            }
                        }
                    } finally {
                        lock2.unlock();
                    }
                }
            }
        }, "Test-LockOrderA");
        Thread contenderB = new Thread(() -> {
            for (int i = 0; i < 30; i++) {
                recovery.scheduleFlushForTest();
                recovery.doCodecRecoveryIfRequired(0x1 | 0x2 | 0x4);
            }
        }, "Test-LockOrderB");
        contenderA.start();
        contenderB.start();
        contenderA.join(2_000L);
        contenderB.join(2_000L);
        assertFalse("Total-ordered MediaCodec locks must never deadlock", contenderA.isAlive() || contenderB.isAlive());
        assertFalse(lockOrderError.get());

        renderer.configureDetachTimeoutSimulationForTest(60L, true);
        long t0 = System.nanoTime();
        renderer.detachSurfaceForBackground();
        long elapsedMs = (System.nanoTime() - t0) / 1_000_000L;

        assertTrue("detachSurfaceForBackground timeout must bound wait near 60ms (actual=" + elapsedMs + "ms)",
                elapsedMs >= 45L && elapsedMs < 1_000L);
        assertTrue("Timeout fallback must enforce backgroundSuspended = true",
                renderer.isBackgroundSuspendedForTest());
        assertTrue("Timeout fallback must enforce recreateCodecOnResume = true",
                renderer.isRecreateCodecOnResumeForTest());
        assertNull("Timeout fallback must clear pendingTargetSurface to null",
                renderer.getPendingTargetSurfaceForTest());
        assertNull("Timeout fallback must clear renderTarget so destroyed Surface is never reused",
                renderer.getRenderTargetForTest());

        renderer.configureDetachTimeoutSimulationForTest(60L, false);
        renderer.cleanup();
    }

    @Test
    public void testProguardGsonSerializedNameAnnotationsAndSettingsProfileNoArgConstructor() throws Exception {
        String proguard = new String(Files.readAllBytes(
                resolveModuleFile("proguard-rules.pro").toPath()), StandardCharsets.UTF_8);
        assertTrue(proguard.contains("-keepattributes Signature,InnerClasses,EnclosingMethod,*Annotation*"));
        assertTrue(proguard.contains("@com.google.gson.annotations.SerializedName <fields>;"));
        assertTrue(proguard.contains("com.limelight.easytier.EasyTierTomlBuilder$PeerPipeConfigPayload"));
        assertTrue(proguard.contains("com.limelight.profiles.SettingsProfile"));
        assertTrue(proguard.contains("com.limelight.vibe.VibeMediaCapCatalog"));
        assertTrue(proguard.contains("com.limelight.vibe.VibeMediaCapCatalog$*"));

        Constructor<SettingsProfile> noArg = SettingsProfile.class.getDeclaredConstructor();
        assertTrue(Modifier.isPublic(noArg.getModifiers()));
        assertNotNull(noArg.newInstance());

        Gson gson = new Gson();
        UUID id = UUID.randomUUID();
        SettingsProfile original = new SettingsProfile(
                id, "4K-120Hz-HDR", 1700000000L, 1700001234L, Collections.singletonMap("fps", 120.0));
        SettingsProfile restored = gson.fromJson(gson.toJson(original), SettingsProfile.class);
        assertEquals(id, restored.getUuid());
        assertEquals("4K-120Hz-HDR", restored.getName());
        assertEquals(1700001234L, restored.getModifiedUtc());

        Class<?>[] dtoClasses = new Class<?>[]{
                EasyTierTomlBuilder.PeerPipeConfigPayload.class,
                SettingsProfile.class,
                VibeMediaCapCatalog.VideoProfileEntry.class,
                VibeMediaCapCatalog.CatalogSnapshot.class
        };
        for (Class<?> dto : dtoClasses) {
            int checkedFields = 0;
            for (Field f : dto.getDeclaredFields()) {
                int mod = f.getModifiers();
                if (Modifier.isStatic(mod) || Modifier.isTransient(mod) || f.isSynthetic()) {
                    continue;
                }
                SerializedName ann = f.getAnnotation(SerializedName.class);
                assertNotNull("DTO field " + dto.getName() + "." + f.getName()
                        + " MUST carry @SerializedName against R8 field stripping", ann);
                assertFalse(ann.value().trim().isEmpty());
                checkedFields++;
            }
            assertTrue("DTO class must have serialized fields: " + dto.getName(), checkedFields > 0);
        }
    }

    @Test
    public void test164Byte15TapFirZeroSampleLossZeroPitchShiftAndAtomicPackedAecReference() throws Exception {
        assertEquals(480, VibeDuplexMicController.SAMPLES_PER_10MS_FRAME);
        assertEquals(160, VibeDuplexMicController.COMPACT_SPEECH_PAYLOAD_SAMPLES);
        assertEquals("4-byte header + 160 decimated 16kHz mu-law samples = 164 bytes",
                164, VibeDuplexMicController.COMPACT_SPEECH_FRAME_BYTES);

        for (Field f : VibeDuplexMicController.class.getDeclaredFields()) {
            assertFalse("Redundant DirectByteBuffer directEnvelopeScratch must be removed",
                    "directEnvelopeScratch".equals(f.getName()));
        }

        final int numFrames = 25;
        final double freqHz = 1_000.0;
        final double amp = 22_000.0;
        short[] firHistory46 = new short[VibeDuplexMicController.FIR_HISTORY_LEN];
        short[] frame480 = new short[VibeDuplexMicController.SAMPLES_PER_10MS_FRAME];
        byte[] packet164 = new byte[VibeDuplexMicController.COMPACT_SPEECH_FRAME_BYTES];
        short[] decoded16k = new short[numFrames * VibeDuplexMicController.COMPACT_SPEECH_PAYLOAD_SAMPLES];

        for (int f = 0; f < numFrames; f++) {
            int baseSample = f * 480;
            for (int n = 0; n < 480; n++) {
                double phase = (2.0 * Math.PI * freqHz * (baseSample + n)) / 48_000.0;
                frame480[n] = (short) Math.round(amp * Math.sin(phase));
            }
            VibeDuplexMicController.packFilteredSpeechEnvelopeZeroAlloc(frame480, 480, firHistory46, packet164);
            assertEquals('V', (char) (packet164[0] & 0xFF));
            assertEquals('M', (char) (packet164[1] & 0xFF));
            int headerSamples = (packet164[2] & 0xFF) | ((packet164[3] & 0xFF) << 8);
            assertEquals(480, headerSamples);

            for (int i = 0; i < 160; i++) {
                decoded16k[f * 160 + i] = VibeDuplexMicController.muLawToLinear16(packet164[4 + i]);
            }
        }

        for (int k = 0; k < VibeDuplexMicController.FIR_HISTORY_LEN; k++) {
            assertEquals(frame480[480 - VibeDuplexMicController.FIR_HISTORY_LEN + k], firHistory46[k]);
        }

        final int startIdx = 32;
        final int totalLen = decoded16k.length;
        double mag1000 = computeGoertzelMagnitude(decoded16k, startIdx, totalLen, 1_000.0, 16_000.0);
        double mag1025 = computeGoertzelMagnitude(decoded16k, startIdx, totalLen, 1_025.64, 16_000.0);
        double ratioDb = 20.0 * Math.log10(mag1000 / Math.max(1.0, mag1025));
        assertTrue("164-byte 3:1 decimation must preserve exact 1000.0 Hz pitch without 2.56% shift (ratio="
                + ratioDb + " dB)", ratioDb > 22.0);

        int maxBoundaryDelta = 0;
        for (int f = 1; f < numFrames; f++) {
            int boundary = f * 160;
            int delta = Math.abs((int) decoded16k[boundary] - (int) decoded16k[boundary - 1]);
            maxBoundaryDelta = Math.max(maxBoundaryDelta, delta);
        }
        assertTrue("Frame boundary step must remain smooth without 100Hz phase-jump click (maxDelta="
                + maxBoundaryDelta + ")", maxBoundaryDelta < 11_500);

        Context ctx = ApplicationProvider.getApplicationContext();
        AndroidAudioRenderer audioRenderer = new AndroidAudioRenderer(ctx, false);
        AtomicBoolean tornRead = new AtomicBoolean(false);
        Thread writer = new Thread(() -> {
            for (int seq = 1; seq <= 4000; seq++) {
                int lat = 12_000 + (seq * 7) % 40_000;
                audioRenderer.publishPackedAecReferenceForTest(seq, lat);
            }
        }, "Test-AecRefWriter");
        Thread reader = new Thread(() -> {
            for (int i = 0; i < 4000; i++) {
                long packed = audioRenderer.getPackedAecReference();
                int seq = AndroidAudioRenderer.unpackPlayedAudioSeq(packed);
                int lat = AndroidAudioRenderer.unpackEstimatedLatencyUs(packed);
                if (seq > 0) {
                    int expectedLat = 12_000 + (seq * 7) % 40_000;
                    if (lat != expectedLat) {
                        tornRead.set(true);
                    }
                }
            }
        }, "Test-AecRefReader");
        writer.start();
        reader.start();
        writer.join(2_000L);
        reader.join(2_000L);
        assertFalse("Single AtomicLong packedAecReference must never tear (playedSeq, latencyUs)", tornRead.get());
        audioRenderer.cleanup();
    }

    private static double computeGoertzelMagnitude(short[] samples, int from, int to, double targetHz, double fsHz) {
        double re = 0.0;
        double im = 0.0;
        int nCount = to - from;
        for (int i = from; i < to; i++) {
            double angle = (2.0 * Math.PI * targetHz * (i - from)) / fsHz;
            re += samples[i] * Math.cos(angle);
            im -= samples[i] * Math.sin(angle);
        }
        return Math.hypot(re, im) / Math.max(1, nCount);
    }

    @Test
    public void testVibeSessionIdentityHandleDeferredReleaseAndSinglePrimaryLaunchGuard() throws Exception {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        prefs.enableVspQuicTransport = true;

        String hostPubHex = "b1c2d3e4f5061728394a5b6c7d8e9f00b1c2d3e4f5061728394a5b6c7d8e9f00";
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(activity);
        idMgr.pinHostPublicKey("10.144.144.9:48443", hostPubHex, 0x7);

        // 1. When NvConnection is primary (skipDuplicateAppLaunch = true), tryAutoConnectPairedHostAsync
        //    connects in NV_PRIMARY_SIDECAR_ENHANCEMENT mode passing SIDECAR_ATTACH_APP_ID (0) to bind
        //    a real non-zero VSP QUIC handle WITHOUT firing a duplicate app launch on the host!
        VibeSessionCoordinator primaryGuardCoord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        CountDownLatch sidecarBound = new CountDownLatch(1);
        AtomicInteger capturedLaunchAppId = new AtomicInteger(-1);
        primaryGuardCoord.setConnectHooksForTest(
                (serverAddr, identityHandle, pinnedHex, appId, w, h, fpsX100, bitrate, catalogJson) -> {
                    capturedLaunchAppId.set(appId);
                    sidecarBound.countDown();
                    return 909L;
                },
                null);
        assertTrue("Hybrid NvConnection + VSP sidecar mode must connect VSP QUIC enhancement handle",
                primaryGuardCoord.tryAutoConnectPairedHostAsync("10.144.144.9", 47989, null, 101, true));
        assertTrue(sidecarBound.await(1, TimeUnit.SECONDS));
        for (int spin = 0; spin < 40 && primaryGuardCoord.getActiveVspClientHandle() == 0L; spin++) {
            Thread.sleep(10L);
        }
        assertEquals("10.144.144.9:48443", primaryGuardCoord.getActiveServerEndpoint());
        assertEquals(VibeSessionCoordinator.SessionAttachMode.NV_PRIMARY_SIDECAR_ENHANCEMENT,
                primaryGuardCoord.getLastSessionAttachMode());
        assertEquals("Sidecar attach MUST pass SIDECAR_ATTACH_APP_ID (0) to suppress duplicate host /launch",
                VibeSessionCoordinator.SIDECAR_ATTACH_APP_ID, capturedLaunchAppId.get());
        assertEquals(909L, primaryGuardCoord.getActiveVspClientHandle());
        primaryGuardCoord.destroy();

        // 2. Concurrent in-flight connectAndLaunchSession + destroy() MUST defer releaseNativeHandle()
        //    until inFlightConnects drops to 0 in finally!
        VibeSessionCoordinator coord = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        CountDownLatch handshakeEntered = new CountDownLatch(1);
        CountDownLatch releaseHandshake = new CountDownLatch(1);
        AtomicInteger identityReleaseCount = new AtomicInteger(0);

        coord.setConnectHooksForTest(
                (serverAddr, identityHandle, pinnedHex, appId, w, h, fpsX100, bitrate, catalogJson) -> {
                    handshakeEntered.countDown();
                    try {
                        releaseHandshake.await(2, TimeUnit.SECONDS);
                    } catch (InterruptedException e) {
                        Thread.currentThread().interrupt();
                    }
                    return 777L;
                },
                identityReleaseCount::incrementAndGet);

        Thread connectThread = new Thread(() ->
                coord.connectAndLaunchSession("10.144.144.9:48443", hostPubHex, 101, null),
                "Test-InFlightVspHandshake");
        connectThread.start();
        assertTrue(handshakeEntered.await(1, TimeUnit.SECONDS));
        assertEquals(1, coord.getInFlightConnectsForTest());

        coord.destroy();
        assertEquals("destroy() during active handshake must NOT free identityHandle prematurely",
                0, identityReleaseCount.get());
        assertTrue("pendingIdentityRelease must be armed while inFlightConnects > 0",
                coord.isPendingIdentityReleaseForTest());

        releaseHandshake.countDown();
        connectThread.join(1_500L);
        assertEquals(0, coord.getInFlightConnectsForTest());
        assertFalse(coord.isPendingIdentityReleaseForTest());
        assertEquals("Deferred identityHandle release must fire exactly once when inFlightConnects hits 0",
                1, identityReleaseCount.get());
        assertEquals("Late handshake completion after destroy() must not bind stale client handle",
                0L, coord.getActiveVspClientHandle());
    }

    @Test
    public void testStylusSlotReclamation11thPointerPassThroughContainerSpaceLeftHalfResetAndHoverHistory() {
        Game game = Robolectric.buildActivity(Game.class).get();
        Context ctx = ApplicationProvider.getApplicationContext();
        game.prefConfig = PreferenceConfiguration.readPreferences(ctx);
        game.prefConfig.enableTouchSensitivity = true;
        game.prefConfig.touchSensitivityGlobal = false;
        game.prefConfig.touchSensitivityX = 200;
        game.prefConfig.touchSensitivityY = 200;
        game.conn = createDummyConnection(ctx);
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);

        FrameLayout outerTouchView = new FrameLayout(ctx);
        outerTouchView.layout(0, 0, 1400, 600);
        StreamContainer container = new StreamContainer(ctx, null);
        container.layout(200, 0, 1200, 500);
        container.setX(200f);
        container.setY(0f);
        game.streamContainer = container;

        GameStylusAndTouchPacketSender sender = game.touchPointerController.getPacketSenderForTest();

        long t0 = SystemClock.uptimeMillis();
        MotionEvent.PointerProperties[] penProps = new MotionEvent.PointerProperties[]{new MotionEvent.PointerProperties()};
        penProps[0].id = 5;
        penProps[0].toolType = MotionEvent.TOOL_TYPE_STYLUS;
        MotionEvent.PointerCoords[] penCoords = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        penCoords[0].x = 900f;
        penCoords[0].y = 250f;
        penCoords[0].pressure = 0.5f;

        MotionEvent penMove = MotionEvent.obtain(
                t0, t0, MotionEvent.ACTION_MOVE, 1, penProps, penCoords,
                0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_STYLUS, 0);
        assertTrue(sender.trySendPenEvent(outerTouchView, penMove));
        penMove.recycle();
        assertNotNull("Right-half stylus move in container space must allocate sensitivity slot",
                sender.findPooledSensitivityBean(5));

        MotionEvent penUp = MotionEvent.obtain(
                t0, t0 + 10L, MotionEvent.ACTION_UP, 1, penProps, penCoords,
                0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_STYLUS, 0);
        assertTrue(sender.trySendPenEvent(outerTouchView, penUp));
        penUp.recycle();
        assertNull("Stylus ACTION_UP must reclaim sensitivity slot", sender.findPooledSensitivityBean(5));

        MotionEvent.PointerProperties[] fingerProps = new MotionEvent.PointerProperties[]{new MotionEvent.PointerProperties()};
        fingerProps[0].id = 3;
        fingerProps[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords[] fc = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};

        fc[0].x = 900f;
        fc[0].y = 200f;
        MotionEvent mRight1 = MotionEvent.obtain(t0, t0, MotionEvent.ACTION_MOVE, 1, fingerProps, fc, 0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        sender.trySendTouchEvent(outerTouchView, mRight1);
        mRight1.recycle();
        assertNotNull(sender.findPooledSensitivityBean(3));

        fc[0].x = 600f;
        MotionEvent mLeft = MotionEvent.obtain(t0, t0 + 5L, MotionEvent.ACTION_MOVE, 1, fingerProps, fc, 0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        sender.trySendTouchEvent(outerTouchView, mLeft);
        mLeft.recycle();
        assertNull("Crossing into left half of streamContainer must release stale right-half anchor",
                sender.findPooledSensitivityBean(3));

        ShadowMoonBridge.resetCapturedEvents();
        fc[0].x = 800f;
        MotionEvent mRightReenter = MotionEvent.obtain(t0, t0 + 10L, MotionEvent.ACTION_MOVE, 1, fingerProps, fc, 0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        sender.trySendTouchEvent(outerTouchView, mRightReenter);
        mRightReenter.recycle();
        assertEquals("Re-entering right half must start at exact 0.60 container coordinate without stale jump",
                0.60f, ShadowMoonBridge.getCapturedTouchPoints().get(0)[0], 0.001f);
        sender.clearSensitivityState();

        game.prefConfig.touchSensitivityGlobal = true;
        SensitivityBean[] activeTen = new SensitivityBean[10];
        for (int pid = 0; pid < 10; pid++) {
            activeTen[pid] = sender.acquireSensitivityBean(pid);
            assertNotNull(activeTen[pid]);
            activeTen[pid].setLastAbsoluteX(500f + pid);
        }
        assertNull("11th concurrent pointer must return null instead of evicting slot 0",
                sender.acquireSensitivityBean(10));
        for (int pid = 0; pid < 10; pid++) {
            assertSame(activeTen[pid], sender.findPooledSensitivityBean(pid));
            assertEquals("Active finger anchor must not be clobbered by 11th pointer",
                    500f + pid, activeTen[pid].getLastAbsoluteX(), 0.001f);
        }

        ShadowMoonBridge.resetCapturedEvents();
        fingerProps[0].id = 10;
        fc[0].x = 350f;
        fc[0].y = 250f;
        MotionEvent eleventhMove = MotionEvent.obtain(t0, t0 + 15L, MotionEvent.ACTION_MOVE, 1, fingerProps, fc, 0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        assertTrue(sender.trySendTouchEvent(container, eleventhMove));
        eleventhMove.recycle();
        assertEquals(0.35f, ShadowMoonBridge.getCapturedTouchPoints().get(0)[0], 0.001f);
        assertEquals("Finger 0 anchor must still be 500f after 11th finger pass-through move",
                500f, sender.findPooledSensitivityBean(0).getLastAbsoluteX(), 0.001f);
        sender.clearSensitivityState();

        ShadowMoonBridge.resetCapturedEvents();
        game.prefConfig.enableTouchSensitivity = false;
        penCoords[0].x = 100f;
        penCoords[0].y = 100f;
        MotionEvent hoverMove = MotionEvent.obtain(
                t0, t0 + 20L, MotionEvent.ACTION_HOVER_MOVE, 1, penProps, penCoords,
                0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_STYLUS, 0);
        MotionEvent.PointerCoords[] hc1 = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        hc1[0].x = 250f;
        hc1[0].y = 180f;
        hoverMove.addBatch(t0 + 24L, hc1, 0);
        MotionEvent.PointerCoords[] hc2 = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        hc2[0].x = 400f;
        hc2[0].y = 260f;
        hoverMove.addBatch(t0 + 28L, hc2, 0);

        assertEquals(2, hoverMove.getHistorySize());
        assertTrue(sender.trySendPenEvent(container, hoverMove));
        hoverMove.recycle();

        List<float[]> hoverPts = ShadowMoonBridge.getCapturedPenPoints();
        assertEquals("ACTION_HOVER_MOVE with 2 historical samples must emit 2 + 1 = 3 hover packets",
                3, hoverPts.size());
        assertEquals(0.10f, hoverPts.get(0)[0], 0.001f);
        assertEquals(0.25f, hoverPts.get(1)[0], 0.001f);
        assertEquals(0.40f, hoverPts.get(2)[0], 0.001f);
    }

    @Test
    public void testAllProductionJavaFilesUnder800LinesAndVolatileGameCrossThreadFields() throws Exception {
        for (String fieldName : new String[]{"connected", "connecting", "displayedFailureDialog", "surfaceCreated"}) {
            Field f = Game.class.getDeclaredField(fieldName);
            assertTrue("Cross-thread Game." + fieldName + " MUST be declared volatile",
                    Modifier.isVolatile(f.getModifiers()));
        }

        File mainJavaRoot = resolveModuleFile("src/main/java");
        assertTrue(mainJavaRoot.isDirectory());

        List<Path> allJavaFiles;
        try (Stream<Path> walk = Files.walk(mainJavaRoot.toPath())) {
            allJavaFiles = walk.filter(p -> p.toString().endsWith(".java")).collect(Collectors.toList());
        }
        assertTrue("Expected > 230 production Java files", allJavaFiles.size() >= 230);

        for (Path p : allJavaFiles) {
            long lines = Files.lines(p, StandardCharsets.UTF_8).count();
            String name = p.getFileName().toString();
            if ("Game.java".equals(name) || "MediaCodecDecoderRenderer.java".equals(name)) {
                assertTrue(name + " must be strictly < 760 lines (actual=" + lines + ")", lines < 760L);
            }
            assertTrue("Production file " + p + " must stay in < 800-line comfort zone (actual=" + lines + ")",
                    lines < 800L);
        }
    }
}
