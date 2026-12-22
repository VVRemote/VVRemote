package com.limelight;

import android.app.Activity;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.MediaCodecRecoveryCoordinator;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeDuplexMicController;
import com.limelight.vibe.VibeSessionCoordinator;

import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.ByteArrayOutputStream;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.stream.Collectors;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/**
 * Targeted stress & boundary tests for cross-FFI/JNI lock release, MediaCodec mid-rebuild
 * concurrent {@code prepareForStop()} race, and {@code OrderedKeyTextQueue} deterministic
 * UTF-8 codepoint-boundary truncation + lossless {@code KEY_UP} anti-stuck-key saturation.
 */
@Config(sdk = {33}, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class Round6ConcurrencyAndOverflowStressTest {

    @BeforeClass
    public static void installLogSuppressor() {
        TestLogSuppressor.install();
    }

    @Before
    public void resetState() {
        ShadowMoonBridge.resetCapturedEvents();
        MoonBridge.resetInputBackoffForSession();
    }

    @Test
    public void testMediaCodecMidRebuildConcurrentStopAbortsWithoutSpuriousHardwareInitOrCrash() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        MediaCodecHelper.initialize(activity, "Adreno");
        AtomicInteger fatalCrashes = new AtomicInteger(0);
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(
                activity, prefs, e -> fatalCrashes.incrementAndGet(), 0, false, false, false, "Adreno", text -> {});
        MediaCodecRecoveryCoordinator recovery = renderer.getRecoveryCoordinatorForTest();

        AtomicInteger releaseCalls = new AtomicInteger(0);
        AtomicInteger fullRebuildCalls = new AtomicInteger(0);

        recovery.setRecoveryOperationsForTest(new MediaCodecRecoveryCoordinator.RecoveryOperations() {
            @Override public boolean hasActiveCodecInstance() { return true; }
            @Override public boolean isStreamSetupInitialized() { return true; }
            @Override public boolean hasCachedConfiguredFormat() { return false; }
            @Override public boolean ensureValidTargetSurface() { return true; }
            @Override public void flushCodec() {}
            @Override public void stopAndConfigureWithCachedFormat() {}
            @Override public void resetAndConfigureWithCachedFormat() {}
            @Override
            public void releaseCodecInstance() {
                releaseCalls.incrementAndGet();
                renderer.prepareForStop();
            }
            @Override
            public int fullRebuildFreshCodec() {
                fullRebuildCalls.incrementAndGet();
                throw new IllegalStateException("Must never rebuild hardware MediaCodec after r.stopping == true");
            }
        });

        recovery.scheduleReset();
        recovery.doCodecRecoveryIfRequired(0x1 | 0x2 | 0x4);

        assertEquals(1, releaseCalls.get());
        assertEquals("prepareForStop() mid-recovery must abort fullRebuildFreshCodec()", 0, fullRebuildCalls.get());
        assertEquals("Stopping mid-recovery must never report a false fatal crash", 0, fatalCrashes.get());
        assertFalse(recovery.isRecoveryPending());

        recovery.setRecoveryOperationsForTest(null);
        renderer.cleanup();
    }

    @Test
    public void testVibeSessionCoordinatorAndDuplexMicReleaseLocksBeforeBlockingJoin() throws Exception {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        VibeSessionCoordinator coordinator = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        VibeDuplexMicController mic = coordinator.getDuplexMicController();

        CountDownLatch fakeAudioThreadStarted = new CountDownLatch(1);
        CountDownLatch allowFakeAudioThreadExit = new CountDownLatch(1);
        Thread slowAudioThread = new Thread(() -> {
            fakeAudioThreadStarted.countDown();
            try {
                Thread.sleep(220L);
            } catch (InterruptedException ignored) {
                try {
                    allowFakeAudioThreadExit.await(220L, TimeUnit.MILLISECONDS);
                } catch (InterruptedException ignored2) {
                }
            }
        }, "FakeInFlightAudioJni");
        slowAudioThread.start();
        assertTrue(fakeAudioThreadStarted.await(1, TimeUnit.SECONDS));

        Field runningField = VibeDuplexMicController.class.getDeclaredField("running");
        runningField.setAccessible(true);
        ((AtomicBoolean) runningField.get(mic)).set(true);
        Field threadField = VibeDuplexMicController.class.getDeclaredField("captureThread");
        threadField.setAccessible(true);
        threadField.set(mic, slowAudioThread);

        CountDownLatch stopEntered = new CountDownLatch(1);
        Thread stopper = new Thread(() -> {
            stopEntered.countDown();
            coordinator.bindActiveTransportHandle(0L, null);
        }, "SessionUnbindStopper");
        stopper.start();
        assertTrue(stopEntered.await(1, TimeUnit.SECONDS));
        Thread.sleep(25L);

        long t0 = System.nanoTime();
        int inFlight = coordinator.getInFlightConnectsForTest();
        long elapsedMs = (System.nanoTime() - t0) / 1_000_000L;
        assertEquals(0, inFlight);
        assertTrue("VibeSessionCoordinator.lifecycleLock was held across blocking audio Thread.join ("
                + elapsedMs + "ms)!", elapsedMs < 80L);

        allowFakeAudioThreadExit.countDown();
        stopper.join(1_000L);
        slowAudioThread.join(1_000L);
        coordinator.destroy();
    }

    @Test
    public void testOrderedKeyTextQueueUtf8CodePointBoundaryPrefixTruncationAndLosslessKeyUpUnderExtremeFlood() throws Exception {
        ShadowMoonBridge.resetCapturedEvents();
        MoonBridge.resetInputBackoffForSession();

        // Hold head key in queue (`LBQ_BOUND_EXCEEDED`: returns 1) so subsequent pastes & keys queue causally
        AtomicBoolean holdHeadKey = new AtomicBoolean(true);
        ShadowMoonBridge.setKeyboardReturnCodeOverride(() -> holdHeadKey.get() ? 1 : 0);

        MoonBridge.sendKeyboardInput((short) 0x8041, KeyboardPacket.KEY_DOWN, (byte) 0, (byte) 0);
        assertEquals(1, MoonBridge.getPendingCausalQueueSizeForTest());

        // Pre-queue 1 ASCII byte ("A") so remaining UTF-8 budget is `262,143` bytes (`262,143 % 4 == 3`),
        // forcing `truncateUtf8PrefixAtCodePointBoundary` to step back 3 bytes to `262,140` instead of slicing mid-"🚀"!
        MoonBridge.sendUtf8Text("A");
        StringBuilder hugeEmoji = new StringBuilder();
        final int rocketCount = 65_600; // 65,600 * 4 = 262,400 bytes (> 262,143 remaining budget)
        for (int i = 0; i < rocketCount; i++) {
            hugeEmoji.append("\uD83D\uDE80"); // 🚀 (4 bytes: F0 9F 9A 80)
        }
        MoonBridge.sendUtf8Text(hugeEmoji.toString());

        long droppedBytes = MoonBridge.getDroppedUtf8BytesCountForTest();
        assertEquals("Must truncate exactly at 4-byte UTF-8 codepoint boundary without mid-emoji split",
                260L, droppedBytes);

        // Flood queue past 2,048 events with KEY_DOWN, then send 180 distinct KEY_UP releases + duplicates
        for (int i = 0; i < MoonBridge.MAX_ORDERED_CAUSAL_EVENTS + 40; i++) {
            MoonBridge.sendKeyboardInput((short) (0x8100 + (i % 500)), KeyboardPacket.KEY_DOWN, (byte) 0, (byte) 0);
        }
        assertTrue("Excess KEY_DOWN past 2048 must be counted and dropped",
                MoonBridge.getDroppedKeyDownCountForTest() >= 40L);

        final int distinctReleases = 180;
        for (int k = 0; k < distinctReleases; k++) {
            short vk = (short) (0x8200 + k);
            MoonBridge.sendKeyboardInput(vk, KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
            MoonBridge.sendKeyboardInput(vk, KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
        }
        MoonBridge.sendKeyboardInput((short) 0x8041, KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);

        holdHeadKey.set(false);
        assertTrue(MoonBridge.awaitPendingUtf8DrainForTest(4_000L));

        ByteArrayOutputStream baos = new ByteArrayOutputStream();
        for (byte[] chunk : ShadowMoonBridge.getCapturedUtf8Payloads()) {
            baos.write(chunk);
        }
        byte[] deliveredUtf8 = baos.toByteArray();
        assertEquals(1 + 262_140, deliveredUtf8.length);
        String decoded = new String(deliveredUtf8, StandardCharsets.UTF_8);
        assertFalse("Truncated UTF-8 stream must contain ZERO U+FFFD replacement characters",
                decoded.contains("\uFFFD"));
        assertEquals('A', decoded.charAt(0));
        assertEquals(1 + (262_140 / 4) * 2, decoded.length());

        List<ShadowMoonBridge.CapturedKeyPacket> keyPkts = ShadowMoonBridge.getCapturedKeyPackets();
        Set<Short> deliveredUpKeys = keyPkts.stream()
                .filter(p -> p.keyDirection == KeyboardPacket.KEY_UP)
                .map(p -> p.keyMap)
                .collect(Collectors.toSet());
        assertTrue(deliveredUpKeys.contains((short) 0x8041));
        for (int k = 0; k < distinctReleases; k++) {
            assertTrue("Missing KEY_UP for key " + k + " (potential stuck key!)",
                    deliveredUpKeys.contains((short) (0x8200 + k)));
        }

        ShadowMoonBridge.setKeyboardReturnCodeOverride(null);
    }
}
