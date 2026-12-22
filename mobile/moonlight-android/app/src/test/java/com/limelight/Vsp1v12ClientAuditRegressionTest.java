package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import android.app.Activity;
import android.content.Context;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Handler;
import android.os.Looper;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.widget.EditText;
import android.widget.TextView;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.capture.NullCaptureProvider;
import com.limelight.binding.input.evdev.EvdevListener;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.ui.StreamContainer;
import com.limelight.vibe.NetworkHandoverCoordinator;
import com.limelight.vibe.VibeDuplexMicController;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeLocalCursorOverlayView;
import com.limelight.vibe.VibeManualPinPairingGuard;
import com.limelight.vibe.VibeObservabilityController;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeTouchPacketEncoder;
import com.limelight.vibe.VibeVideoReceiveLoop;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.ShadowMediaCodecList;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import java.util.stream.Stream;

/**
 * VSP/1 v1.2 VV Remote Android client comprehensive audit &amp; hardening regression suite:
 * <ol>
 *   <li>Unified cross-repo SSOT {@code CURSOR_KIND_*} ({@code 1..11}) direct rendering, 45°/135°
 *       diagonal resize vector strokes, raw RGBA decode, and zero-payload LRU cache hits.</li>
 *   <li>Signed {@code long} {@code NETWORK_HINT_CELLULAR_OR_METERED = 1L << 63} ({@code Long.MIN_VALUE})
 *       negative handle propagation and capability transitions.</li>
 *   <li>{@code CONNECT_ERR_SECURITY_PIN_REJECTED = -403L} fail-closed session teardown.</li>
 *   <li>{@code [P1-2 & P1-3]} 47-Tap Type-I Q15 FIR ({@code > 55 dB} across {@code 8..24 kHz},
 *       continuous {@code firHistory46}, partial-tail {@code (clampedValid + 2) / 3} + {@code 0x00}
 *       zero-padding) + explicit {@code MIC_FLAG_CODEC_G711_VM = 0x10} eliminating {@code 0x56 0x4D}
 *       Opus collision.</li>
 *   <li>{@code [P1-4]} Client Short-PIN ({@code < 16} chars, unpinned {@code fp}) Non-Retry Iron Rule
 *       with immediate {@code char[]} and {@code Editable} memory zeroization.</li>
 *   <li>{@code [P1-5]} {@code OrderedKeyTextQueue} orphan-{@code KEY_UP} suppression at {@code >= 2048}
 *       + {@code >= 2432} dropped-{@code KEY_UP} post-drain {@code FRAME_INPUT_KEY_SYNC (0x1A)} recovery.</li>
 *   <li>{@code [P2-1 & P2-2]} Strictly 8-byte-aligned {@code 16 B + 48 B * N} {@code vsp.touch.v1}
 *       batch layout with {@code contact_major_norm} &amp; {@code contact_minor_norm}.</li>
 *   <li>Saturating {@code u16} ({@code <= 65535 µs}) decode-duration clamp and {@code < 800} line
 *       production file ceiling verification.</li>
 * </ol>
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class Vsp1v12ClientAuditRegressionTest {

    private static final String VALID_PUB_HEX =
            "11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff";

    private static void registerHardwareAvcDecoderForRobolectric() {
        MediaFormat avcFmt = new MediaFormat();
        avcFmt.setString(MediaFormat.KEY_MIME, MediaFormat.MIMETYPE_VIDEO_AVC);
        MediaCodecInfo.CodecProfileLevel avcHigh = new MediaCodecInfo.CodecProfileLevel();
        avcHigh.profile = MediaCodecInfo.CodecProfileLevel.AVCProfileHigh;
        avcHigh.level = MediaCodecInfo.CodecProfileLevel.AVCLevel51;
        MediaCodecInfo hwAvc = MediaCodecInfoBuilder.newBuilder()
                .setName("c2.qti.avc.decoder")
                .setIsEncoder(false)
                .setIsHardwareAccelerated(true)
                .setIsVendor(true)
                .setCapabilities(
                        MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder()
                                .setMediaFormat(avcFmt)
                                .setProfileLevels(new MediaCodecInfo.CodecProfileLevel[]{avcHigh})
                                .setColorFormats(new int[]{
                                        MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface,
                                        MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible})
                                .build())
                .build();
        ShadowMediaCodecList.addCodec(hwAvc);
    }

    @Before
    public void setUp() {
        ShadowMoonBridge.resetCapturedEvents();
        ShadowMoonBridge.setKeyboardReturnCodeOverride(null);
        MoonBridge.setPostDrainKeySyncCallback(null);
        MoonBridge.resetInputBackoffForSession();
        ShadowMediaCodecList.reset();
        registerHardwareAvcDecoderForRobolectric();
        VibeQuicNativeBridge.setForceNativeUnavailableForTest(false);
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(null);
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(null);
        VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest(null);
        VibeQuicNativeBridge.setUplinkMicInterceptorForTest(null);
        VibeQuicNativeBridge.setKeyAllUpSyncInterceptorForTest(null);
        VibeQuicNativeBridge.setE2eDiagnosticPollInterceptorForTest(null);
    }

    @After
    public void tearDown() {
        ShadowMoonBridge.setKeyboardReturnCodeOverride(null);
        MoonBridge.setPostDrainKeySyncCallback(null);
        MoonBridge.resetInputBackoffForSession();
        ShadowMediaCodecList.reset();
        VibeQuicNativeBridge.setForceNativeUnavailableForTest(false);
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(null);
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(null);
        VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest(null);
        VibeQuicNativeBridge.setUplinkMicInterceptorForTest(null);
        VibeQuicNativeBridge.setKeyAllUpSyncInterceptorForTest(null);
        VibeQuicNativeBridge.setE2eDiagnosticPollInterceptorForTest(null);
    }

    @Test
    public void testUnifiedSsotCursorKind1To11DiagonalVectorPathsAndRgbaCacheHit() {
        for (int kind = VibeProtocolConstants.CURSOR_KIND_ARROW;
                kind <= VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA;
                kind++) {
            assertEquals(kind, VibeLocalCursorOverlayView.normalizeWireCursorKind(kind, true));
        }
        assertEquals(7, VibeProtocolConstants.CURSOR_KIND_RESIZE_NWSE);
        assertEquals(8, VibeProtocolConstants.CURSOR_KIND_RESIZE_NESW);
        assertEquals(9, VibeProtocolConstants.CURSOR_KIND_WAIT);
        assertEquals(10, VibeProtocolConstants.CURSOR_KIND_HIDDEN);
        assertEquals(11, VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA);
        assertEquals(VibeProtocolConstants.CURSOR_KIND_HIDDEN,
                VibeLocalCursorOverlayView.normalizeWireCursorKind(VibeProtocolConstants.CURSOR_KIND_ARROW, false));

        Context ctx = ApplicationProvider.getApplicationContext();
        VibeLocalCursorOverlayView cursor = new VibeLocalCursorOverlayView(ctx);
        cursor.measure(
                android.view.View.MeasureSpec.makeMeasureSpec(48, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(48, android.view.View.MeasureSpec.EXACTLY));
        cursor.layout(0, 0, 48, 48);
        cursor.setUserEnabled(true);
        cursor.updatePointerPosition(100f, 120f);

        for (int wireKind : new int[]{
                VibeProtocolConstants.CURSOR_KIND_RESIZE_NWSE,
                VibeProtocolConstants.CURSOR_KIND_RESIZE_NESW,
                VibeProtocolConstants.CURSOR_KIND_WAIT
        }) {
            cursor.applyWireCursorShapeMessage(0, 0L, true, wireKind, 0, 0, 0, 0, null);
            assertEquals(wireKind, cursor.getCurrentCursorKind());
            assertEquals(12f * ctx.getResources().getDisplayMetrics().density, cursor.getHotspotX(), 0.01f);
            assertEquals(12f * ctx.getResources().getDisplayMetrics().density, cursor.getHotspotY(), 0.01f);
            Bitmap target = Bitmap.createBitmap(48, 48, Bitmap.Config.ARGB_8888);
            cursor.draw(new Canvas(target));
            boolean drewNonEmpty = false;
            for (int y = 0; y < 48 && !drewNonEmpty; y++) {
                for (int x = 0; x < 48; x++) {
                    if (Color.alpha(target.getPixel(x, y)) != 0) {
                        drewNonEmpty = true;
                        break;
                    }
                }
            }
            assertTrue("Expected visible vector strokes for wire cursor kind=" + wireKind, drewNonEmpty);
        }

        byte[] rgba2x2 = new byte[]{
                (byte) 0xEB, (byte) 0x40, (byte) 0x34, (byte) 0xFF,
                (byte) 0x10, (byte) 0x80, (byte) 0xF0, (byte) 0xCC,
                (byte) 0x00, (byte) 0xFF, (byte) 0x20, (byte) 0x80,
                (byte) 0xFF, (byte) 0xFF, (byte) 0xFF, (byte) 0xFF
        };
        Bitmap decoded = VibeLocalCursorOverlayView.decodeRgbaBytesToBitmap(2, 2, rgba2x2);
        assertNotNull(decoded);
        assertEquals(0xFFEB4034, decoded.getPixel(0, 0));
        assertEquals(0xCC1080F0, decoded.getPixel(1, 0));

        long customHash = 0xCAFE_BABE_1234L;
        cursor.applyWireCursorShapeMessage(
                0, customHash, true, VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA,
                2, 2, 1, 1, rgba2x2);
        assertEquals(VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA, cursor.getCurrentCursorKind());
        assertEquals(16, cursor.getCachedCursorBytes());

        cursor.applyWireCursorShapeMessage(
                0, 0L, true, VibeProtocolConstants.CURSOR_KIND_IBEAM, 0, 0, 0, 0, null);
        assertEquals(VibeProtocolConstants.CURSOR_KIND_IBEAM, cursor.getCurrentCursorKind());

        cursor.applyWireCursorShapeMessage(
                0, customHash, true, VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA,
                2, 2, 1, 1, new byte[0]);
        assertEquals(VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA, cursor.getCurrentCursorKind());

        cursor.applyWireCursorShapeMessage(
                0, 0L, true, VibeProtocolConstants.CURSOR_KIND_HIDDEN, 0, 0, 0, 0, null);
        assertEquals(VibeProtocolConstants.CURSOR_KIND_HIDDEN, cursor.getCurrentCursorKind());
    }

    @Test
    public void testNegativeBit63NetworkHandleCapabilityTransitionsAndNativeBridgeGuards() throws Exception {
        ScheduledExecutorService exec = Executors.newSingleThreadScheduledExecutor();
        try {
            AtomicLong observedHandoverNetHandle = new AtomicLong(0L);
            AtomicInteger handoverCount = new AtomicInteger(0);

            NetworkHandoverCoordinator handover = new NetworkHandoverCoordinator(
                    15L,
                    () -> 77L,
                    () -> "198.51.100.10:47999",
                    new NetworkHandoverCoordinator.HandoverBackend() {
                        @Override public int refreshEasyTierRoutes(String[] dnsServers) { return 0; }
                        @Override
                        public int notifyVspPathHandover(long vspHandle, long netHandle, int epoch, String addr) {
                            observedHandoverNetHandle.set(netHandle);
                            handoverCount.incrementAndGet();
                            return 0;
                        }
                        @Override public void onHandoverCompleted(long netHandle, int epoch) {}
                    },
                    exec);

            handover.start();
            handover.seedInitialNetworkHandle(500L, false);
            assertEquals(500L, handover.getCommittedNetworkHandle());

            handover.onNetworkCandidateObserved(500L, new String[]{"1.1.1.1"}, true);
            Thread.sleep(70L);
            assertEquals(1, handoverCount.get());
            assertTrue(observedHandoverNetHandle.get() < 0L);
            assertEquals(500L | VibeQuicNativeBridge.NETWORK_HINT_CELLULAR_OR_METERED,
                    observedHandoverNetHandle.get());

            long negativeCellularHandle = 888L | VibeQuicNativeBridge.NETWORK_HINT_CELLULAR_OR_METERED;
            assertTrue(negativeCellularHandle < 0L);
            handover.onNetworkHandleAvailable(negativeCellularHandle);
            Thread.sleep(70L);
            assertEquals(2, handoverCount.get());
            assertEquals(negativeCellularHandle, observedHandoverNetHandle.get());
            assertEquals(888L, handover.getCommittedNetworkHandle());

            handover.onNetworkCandidateObserved(888L, null, false);
            Thread.sleep(70L);
            assertEquals(3, handoverCount.get());
            assertEquals(888L, observedHandoverNetHandle.get());
            assertTrue(observedHandoverNetHandle.get() > 0L);

            handover.onNetworkHandleLost(negativeCellularHandle);
            assertEquals(0L, handover.getCommittedNetworkHandle());
            handover.stop();
        } finally {
            exec.shutdownNow();
        }

        assertEquals(-1, VibeQuicNativeBridge.notifyPathHandover(
                0L, 42L | VibeQuicNativeBridge.NETWORK_HINT_CELLULAR_OR_METERED, 1, "127.0.0.1:47999"));
        assertEquals(-1, VibeQuicNativeBridge.notifyPathHandover(
                VibeQuicNativeBridge.CONNECT_ERR_SECURITY_PIN_REJECTED, 42L, 1, "127.0.0.1:47999"));
        assertEquals(-1, VibeQuicNativeBridge.sendPointerKeyAndWheel(
                VibeQuicNativeBridge.CONNECT_ERR_SECURITY_PIN_REJECTED,
                0, 1, 0, 0, 0, 0, 0, 0, false, false, 0, 0));
        assertEquals(-1, VibeQuicNativeBridge.sendTouchFrame(
                VibeQuicNativeBridge.CONNECT_ERR_SECURITY_PIN_REJECTED, 0, 1, 1000L, 1, new byte[64]));
        assertEquals(-1, VibeQuicNativeBridge.popVideoFrame(
                VibeQuicNativeBridge.CONNECT_ERR_SECURITY_PIN_REJECTED, new byte[64], new int[4]));

        VibeQuicNativeBridge.setForceNativeUnavailableForTest(true);
        assertEquals(VibeQuicNativeBridge.ERR_SYMBOL_UNAVAILABLE,
                VibeQuicNativeBridge.notifyPathHandover(
                        99L, 42L | VibeQuicNativeBridge.NETWORK_HINT_CELLULAR_OR_METERED, 2, "127.0.0.1:47999"));
    }

    @Test
    public void testSecurityPinRejectedMinus403ImmediateSessionTeardownAndNegativeHandleQuarantine() throws Exception {
        String pcUuid = UUID.randomUUID().toString();
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(activity);
        game.prefConfig.enableVspQuicTransport = true;

        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(activity);
        idMgr.pinVerifiedEnrollmentUri(
                "vsp://pair?host=192.168.50.25%3A47999&fp=" + VALID_PUB_HEX + "&token=0123456789abcdef0123456789abcdef",
                0xFF);

        VibeSessionCoordinator vsp = new VibeSessionCoordinator(activity, game.prefConfig, 1920, 1080);
        game.vibeSessionCoordinator = vsp;

        vsp.bindActiveTransportHandle(VibeQuicNativeBridge.CONNECT_ERR_SECURITY_PIN_REJECTED, null);
        assertEquals(0L, vsp.getActiveClientHandle());
        assertFalse(vsp.getDuplexMicController().isRunning());

        CountDownLatch tornDownLatch = new CountDownLatch(1);
        vsp.setOnSecurityPinRejectedListener(() -> game.runOnUiThread(() -> {
            game.explicitExitRequested = true;
            game.teardownStreamSession(true);
            tornDownLatch.countDown();
        }));
        vsp.setConnectHooksForTest(
                (sa, idh, ed, app, w, h, fps, br, cat) -> VibeQuicNativeBridge.CONNECT_ERR_SECURITY_PIN_REJECTED,
                null);
        assertTrue(vsp.tryAutoConnectPairedHostAsync("192.168.50.25", 47989, pcUuid, 88, true));
        for (int i = 0; i < 40 && tornDownLatch.getCount() > 0; i++) {
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            Thread.sleep(15L);
        }
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        assertTrue(tornDownLatch.await(1, TimeUnit.SECONDS));
        assertTrue(vsp.isSecurityPinMismatchAborted());
        assertTrue(game.explicitExitRequested);
        assertTrue(game.sessionTornDown);
        assertTrue(game.isFinishing());
        idMgr.removePinnedHost("192.168.50.25:47999");
        vsp.destroy();
    }

    @Test
    public void testStandaloneVideoReceiveLoopLtrConfirmationObservabilityHudAndStandalonePointerDrain() {
        List<String> confirmedLtrs = new ArrayList<>();
        VibeVideoReceiveLoop loop = new VibeVideoReceiveLoop(
                (handle, trackId, ltrSlot, frameId) -> {
                    confirmedLtrs.add(trackId + ":" + ltrSlot + ":" + frameId);
                    return 0;
                });

        final byte[] bigIdrPayload = new byte[4096];
        bigIdrPayload[0] = 0x00;
        bigIdrPayload[3] = 0x01;
        bigIdrPayload[4] = 0x65;
        AtomicInteger popStep = new AtomicInteger(0);
        VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest((handle, outBuf, outMeta4) -> {
            int step = popStep.getAndIncrement();
            if (step == 0 || step == 1) {
                if (outBuf.length < bigIdrPayload.length) {
                    outMeta4[0] = bigIdrPayload.length;
                    return VibeQuicNativeBridge.VIBE_ERR_ENOSPC;
                }
                System.arraycopy(bigIdrPayload, 0, outBuf, 0, bigIdrPayload.length);
                outMeta4[0] = 0;
                outMeta4[1] = 101;
                outMeta4[2] = VibeQuicNativeBridge.VIDEO_FLAG_KEYFRAME | VibeQuicNativeBridge.VIDEO_FLAG_LTR_MARK;
                outMeta4[3] = 2;
                return bigIdrPayload.length;
            } else if (step == 2) {
                outMeta4[0] = 0;
                outMeta4[1] = 102;
                outMeta4[2] = VibeQuicNativeBridge.VIDEO_FLAG_LTR_MARK;
                outMeta4[3] = 1;
                return 64;
            }
            return 0;
        });

        VibeQuicNativeBridge.AdaptiveVideoFrameBuffer smallBuf =
                new VibeQuicNativeBridge.AdaptiveVideoFrameBuffer(1024);
        int[] meta4 = new int[4];
        int drained = loop.drainAvailableFramesOnce(
                321L,
                (trackId, frameId, flags, ltrSlot, payload, len) ->
                        frameId == 101 ? MoonBridge.DR_OK : MoonBridge.DR_NEED_IDR,
                smallBuf, meta4, 4);
        assertEquals(2, drained);
        assertEquals(4096, smallBuf.capacity());
        assertEquals(1, confirmedLtrs.size());
        assertEquals("0:2:101", confirmedLtrs.get(0));

        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(activity);
        game.prefConfig.enablePerfOverlay = true;
        game.prefConfig.enablePerfOverlayLite = false;
        game.isHidingOverlays = false;
        game.streamBackgrounded = false;
        game.timerHandler = new Handler(Looper.getMainLooper());
        game.performanceOverlayBig = new TextView(activity);
        game.performanceOverlayLite = new TextView(activity);
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);

        NullCaptureProvider captureProvider = new NullCaptureProvider();
        captureProvider.enableCapture();
        game.inputCaptureProvider = captureProvider;
        game.grabbedInput = true;
        game.connected = true;

        game.conn = null;
        game.vibeSessionCoordinator = new VibeSessionCoordinator(activity, game.prefConfig, 1920, 1080);
        game.vibeSessionCoordinator.bindActiveTransportHandle(909L, null);
        assertTrue(game.hasActiveInputTransport());

        List<String> pointerDispatches = new ArrayList<>();
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(
                (h, track, seq, x, y, mode, wV, wH, btns, hasEdge, down, gen, vk) -> {
                    pointerDispatches.add(x + "," + y + ",w=" + wV + "/" + wH + ",b=" + btns + ",vk=" + vk);
                    return 0;
                });

        game.mouseMove(12, -5);
        game.mouseVScroll((byte) 2);
        game.mouseHScroll((byte) -1);
        game.mouseButtonEvent(EvdevListener.BUTTON_LEFT, true);
        assertEquals(1, game.vibeSessionCoordinator.getLastButtonFlags());

        game.drainAllActiveInputs(true);
        assertEquals(0, game.vibeSessionCoordinator.getLastButtonFlags());
        assertEquals(5, pointerDispatches.size());
        assertTrue(pointerDispatches.get(3).contains("b=1"));
        assertTrue(pointerDispatches.get(4).contains("b=0"));

        game.vibeSessionCoordinator.getObservabilityController().setWireTimestampsEnabled(true, 1);
        game.vibeSessionCoordinator.getObservabilityController().setDiagnosticJsonOverrideForTest(
                "{\"wire_observability_active\":true,\"capture_us\":800,\"encode_queue_us\":200,"
                        + "\"encode_dur_us\":1800,\"pacer_hold_us\":100,\"corrected_one_way_net_us\":2500,"
                        + "\"clock_offset_us\":0,\"client_decode_queue_us\":300,\"client_decode_dur_us\":1700,"
                        + "\"total_e2e_us\":7400,\"dominant_bottleneck\":\"Network\"}");

        game.onPerfUpdate("Video stream: 1920x1080 120.00 FPS (Codec: c2.qti.hevc.decoder)");
        Shadows.shadowOf(Looper.getMainLooper()).idle();

        String hudText = game.performanceOverlayBig.getText().toString();
        assertTrue("Expected VSP E2E diagnostic line in HUD, got: " + hudText,
                hudText.contains("E2E 7.4ms") && hudText.contains("Network"));

        game.prefConfig.enableVspDuplexMic = true;
        game.onRequestPermissionsResult(
                VibeSessionCoordinator.REQ_RECORD_AUDIO_PERMISSION,
                new String[]{android.Manifest.permission.RECORD_AUDIO},
                new int[]{PackageManager.PERMISSION_DENIED});
        assertFalse(game.prefConfig.enableVspDuplexMic);

        game.connecting = true;
        game.lifecycleHelper.stopConnectionAsync();
        game.vibeSessionCoordinator.destroy();
    }

    @Test
    public void testP12AndP13Fir47Stopband55dBContinuousHistoryPartialTailAndMicFlagCodecG711Vm() {
        // 1. [P1-2] 47-Tap Type-I Q15 FIR: sum == 32768, > 55 dB attenuation across ENTIRE 8.0..24.0 kHz band
        assertEquals(47, VibeDuplexMicController.FIR_TAPS);
        assertEquals(46, VibeDuplexMicController.FIR_HISTORY_LEN);
        short[] taps = VibeDuplexMicController.getFirQ15TapsCopy();
        int sum = 0;
        for (int i = 0; i < taps.length; i++) {
            assertEquals("Type-I FIR must be strictly symmetric", taps[i], taps[46 - i]);
            sum += taps[i];
        }
        assertEquals(32768, sum);
        assertEquals(0.0, VibeDuplexMicController.evaluateFirMagnitudeDb(0.0), 1e-4);
        for (int hz = 8_000; hz <= 24_000; hz += 100) {
            double db = VibeDuplexMicController.evaluateFirMagnitudeDb(hz);
            assertTrue("Stopband at " + hz + " Hz must attenuate > 55 dB (got " + db + " dB)", db <= -55.0);
        }

        // 2. Continuous firHistory46 across consecutive 480-sample 10 ms frames + notifyVadSilenceGap() reset
        Context ctx = ApplicationProvider.getApplicationContext();
        VibeDuplexMicController mic = new VibeDuplexMicController(ctx);
        short[] frameA = new short[480];
        short[] frameB = new short[480];
        for (int i = 0; i < 480; i++) {
            frameA[i] = (short) (20_000 * Math.sin(2.0 * Math.PI * 1_000.0 * i / 48_000.0));
            frameB[i] = (short) (20_000 * Math.sin(2.0 * Math.PI * 1_000.0 * (480 + i) / 48_000.0));
        }
        byte[] envBContinuous = new byte[164];
        mic.ingestCapturedPcmSamples(frameA, 0, 480, (pcm, enc) -> {});
        short[] savedHistory = mic.getFirHistorySnapshotForTest();
        for (int k = 0; k < 46; k++) {
            assertEquals(frameA[480 - 46 + k], savedHistory[k]);
        }
        mic.ingestCapturedPcmSamples(frameB, 0, 480,
                (pcm, enc) -> System.arraycopy(enc, 0, envBContinuous, 0, 164));

        // Compare first sample of frameB against a single contiguous 960-sample signal at n = 480:
        short[] joined960 = new short[960];
        System.arraycopy(frameA, 0, joined960, 0, 480);
        System.arraycopy(frameB, 0, joined960, 480, 480);
        short expectedAt480 = VibeDuplexMicController.filterFir47Sample(joined960, 480, new short[46]);
        assertEquals(VibeDuplexMicController.linear16ToMuLaw(expectedAt480), envBContinuous[4]);

        mic.notifyVadSilenceGap();
        for (short s : mic.getFirHistorySnapshotForTest()) {
            assertEquals(0, s);
        }

        // 3. Partial-tail rule: validSamples = 7 -> valid16k = (7 + 2) / 3 = 3 samples, [7..164] zero-padded (0x00)
        assertEquals(0, VibeDuplexMicController.computeValidDecimatedSamples(0));
        assertEquals(1, VibeDuplexMicController.computeValidDecimatedSamples(1));
        assertEquals(3, VibeDuplexMicController.computeValidDecimatedSamples(7));
        assertEquals(160, VibeDuplexMicController.computeValidDecimatedSamples(480));
        short[] tailPcm = new short[480];
        Arrays.fill(tailPcm, (short) 12_000);
        byte[] tail164 = new byte[164];
        Arrays.fill(tail164, (byte) 0x7F);
        VibeDuplexMicController.packFilteredSpeechEnvelopeZeroAlloc(tailPcm, 7, new short[46], tail164);
        assertEquals((byte) 'V', tail164[0]);
        assertEquals((byte) 'M', tail164[1]);
        assertEquals(7, (tail164[2] & 0xFF) | ((tail164[3] & 0xFF) << 8));
        for (int padIdx = 4 + 3; padIdx < 164; padIdx++) {
            assertEquals("Tail byte at " + padIdx + " must be 0x00 zero-padded", (byte) 0x00, tail164[padIdx]);
        }

        // 4. [P1-3] Explicit MIC_FLAG_CODEC_G711_VM (0x10) on "VM" 164B vs 0 on 0x56 0x4D-prefixed Opus frame
        mic.setSessionBindingQuietly(555L, null);
        List<Integer> capturedFlags = new ArrayList<>();
        VibeQuicNativeBridge.setUplinkMicInterceptorForTest(
                (handle, seq, flags, refSeq, echoDelayUs, payload) -> {
                    capturedFlags.add(flags);
                    return 0;
                });
        assertEquals(0, mic.sendAssembledG711VmFrame(tail164));
        byte[] collidingOpus = new byte[164];
        collidingOpus[0] = (byte) 0x56; // 'V'
        collidingOpus[1] = (byte) 0x4D; // 'M'
        assertEquals(0, mic.sendOpusUplinkFrame(collidingOpus, true, true, false));
        assertEquals(2, capturedFlags.size());
        assertTrue((capturedFlags.get(0) & VibeProtocolConstants.MIC_FLAG_CODEC_G711_VM) != 0);
        assertEquals("Real Opus frame starting with 0x56 0x4D MUST NOT carry MIC_FLAG_CODEC_G711_VM",
                0, capturedFlags.get(1) & VibeProtocolConstants.MIC_FLAG_CODEC_G711_VM);
        assertTrue((capturedFlags.get(1) & VibeProtocolConstants.MIC_FLAG_OPUS_INBAND_FEC) != 0);
    }

    @Test
    public void testP14UnpinnedShortPinFailureZeroAutoRetryAndImmediateMemoryAndEditTextScrub() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(activity);
        AtomicInteger networkPairAttempts = new AtomicInteger(0);
        idMgr.setPairTransportOverrideForTest((addr, idHandle, uuid, secret) -> {
            networkPairAttempts.incrementAndGet();
            throw new IllegalStateException("Simulated PAKE MAC failure / MITM timeout");
        });

        // Attach PIN via EditText (short 4-digit PIN, unpinned server fp == null)
        EditText pinEditText = new EditText(activity);
        pinEditText.setText("4829");
        char[] rawCallerCopy = new char[]{'4', '8', '2', '9'};
        VibeManualPinPairingGuard.ShortPinCredential credFromChars =
                VibeManualPinPairingGuard.ShortPinCredential.fromCharArray(rawCallerCopy);
        assertEquals("Caller char[] must be zero-wiped immediately upon wrap", '\0', rawCallerCopy[0]);
        credFromChars.scrubNow();

        VibeManualPinPairingGuard.ShortPinCredential uiCred =
                VibeManualPinPairingGuard.ShortPinCredential.captureAndClearEditText(pinEditText);
        try {
            idMgr.pairWithManualPinOnce("192.168.1.77:47999", null, uiCred, 0xFF);
            fail("Unpinned short-PIN failure must propagate immediately without silent fallback");
        } catch (IllegalStateException expected) {
            // Expected single-attempt failure
        }

        // Verify: (a) exactly 1 network attempt, (b) char[] zeroed in memory, (c) EditText Editable cleared,
        // (d) endpoint marked awaiting fresh user input, (e) reusing same credential throws with ZERO 2nd network call!
        assertEquals(1, networkPairAttempts.get());
        assertTrue(uiCred.isScrubbed());
        assertTrue(uiCred.isAllZeroedInMemoryForTest());
        assertEquals("", pinEditText.getText().toString());
        assertTrue(idMgr.getManualPinPairingGuard().requiresFreshUserPinInput("192.168.1.77:47999"));

        try {
            idMgr.pairWithManualPinOnce("192.168.1.77:47999", null, uiCred, 0xFF);
            fail("Automatic/repeat retry with failed unpinned short PIN MUST be forbidden");
        } catch (IllegalStateException expected) {
            // Forbidden retry blocked before transport
        }
        assertEquals("Zero second network PAKE attempt allowed on scrubbed short PIN", 1, networkPairAttempts.get());
    }

    @Test
    public void testP15OrderedKeyTextQueueOrphanKeyUpSuppressionAnd2432CeilingPostDrainKeySync() throws Exception {
        AtomicBoolean holdQueue = new AtomicBoolean(true);
        ShadowMoonBridge.setKeyboardReturnCodeOverride(() -> holdQueue.get() ? 1 : 0);

        AtomicInteger postDrainKeySyncCalls = new AtomicInteger(0);
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        VibeSessionCoordinator vsp = new VibeSessionCoordinator(
                activity, PreferenceConfiguration.readPreferences(activity), 1920, 1080);
        vsp.bindActiveTransportHandle(7070L, null);
        VibeQuicNativeBridge.setKeyAllUpSyncInterceptorForTest((handle, trackId, syncSeq) -> {
            assertEquals(7070L, handle);
            postDrainKeySyncCalls.incrementAndGet();
            return 0;
        });
        MoonBridge.setPostDrainKeySyncCallback(vsp::sendKeyAllUpSync);

        // 1. Fill all 2,048 causal slots with distinct accepted KEY_DOWN events (0x8100 .. 0x88FF)
        for (int i = 0; i < 2048; i++) {
            MoonBridge.sendKeyboardInput((short) (0x8100 + i), KeyboardPacket.KEY_DOWN, (byte) 0, (byte) 0);
        }
        assertEquals(2048, MoonBridge.getPendingCausalQueueSizeForTest());

        // 2. Send 50 unpressed KEY_DOWN + KEY_UP pairs (0x9000 .. 0x9031) while size == 2048:
        //    KEY_DOWN is dropped, and matching orphan KEY_UP MUST be suppressed (0 slack slots consumed!)
        for (int k = 0; k < 50; k++) {
            short orphanKey = (short) (0x9000 + k);
            MoonBridge.sendKeyboardInput(orphanKey, KeyboardPacket.KEY_DOWN, (byte) 0, (byte) 0);
            MoonBridge.sendKeyboardInput(orphanKey, KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
        }
        assertEquals(50L, MoonBridge.getDroppedKeyDownCountForTest());
        assertEquals("Orphan KEY_UPs for dropped unpressed KEY_DOWNs must be suppressed",
                50L, MoonBridge.getSuppressedOrphanKeyUpCountForTest());
        assertEquals("Orphan KEY_UPs must consume ZERO slots of the 2048..2432 emergency KEY_UP slack",
                2048, MoonBridge.getPendingCausalQueueSizeForTest());

        // 3. Now push 385 real KEY_UP releases for keys that WERE pressed down (0x8100 .. 0x8280):
        //    first 384 fill 2048..2432; the 385th hits >= 2432 ceiling and arms post-drain KEY_SYNC (0x1A)!
        for (int i = 0; i < 385; i++) {
            MoonBridge.sendKeyboardInput((short) (0x8100 + i), KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
        }
        assertEquals(2432, MoonBridge.getPendingCausalQueueSizeForTest());
        assertEquals(0, postDrainKeySyncCalls.get());

        // 4. Release native backoff and await drain -> FRAME_INPUT_KEY_SYNC (0x1A) fires automatically!
        holdQueue.set(false);
        assertTrue(MoonBridge.awaitPendingUtf8DrainForTest(4_000L));
        assertEquals(1L, MoonBridge.getTriggeredPostDrainKeySyncCountForTest());
        assertEquals("Post-drain FRAME_INPUT_KEY_SYNC (0x1A) callback must fire once queue drains",
                1, postDrainKeySyncCalls.get());
        vsp.destroy();
    }

    @Test
    public void testP21AndP22Aligned16Plus48NTouchBatchHeaderAndNormalizedContactAxes() {
        assertEquals(16, VibeTouchPacketEncoder.HEADER_BYTES);
        assertEquals(48, VibeTouchPacketEncoder.CONTACT_BYTES);
        assertEquals(32, VibeTouchPacketEncoder.MAX_CONTACTS_PER_FRAME);

        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        Context ctx = ApplicationProvider.getApplicationContext();
        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(ctx);
        game.prefConfig.enableTouchSensitivity = false;
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);

        // 300x400 stream surface -> hypot(300, 400) == 500.0 px exact!
        StreamContainer container = new StreamContainer(ctx, null);
        container.init(game, game.prefConfig);
        container.layout(0, 0, 300, 400);
        container.getSurfaceView().layout(0, 0, 300, 400);
        game.streamContainer = container;

        VibeSessionCoordinator vsp = new VibeSessionCoordinator(activity, game.prefConfig, 300, 400);
        vsp.bindActiveTransportHandle(6161L, null);
        game.vibeSessionCoordinator = vsp;

        List<byte[]> batches = new ArrayList<>();
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest((h, trackId, seq, tsUs, count, batch) -> {
            assertEquals(0, batch.length % 8);
            assertEquals(16 + 48 * count, batch.length);
            batches.add(Arrays.copyOf(batch, batch.length));
            return 0;
        });

        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[]{new MotionEvent.PointerProperties()};
        props[0].id = 5;
        props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        coords[0].x = 150f;
        coords[0].y = 100f;
        coords[0].pressure = 0.8f;
        coords[0].touchMajor = 50f; // 50 / 500 == 0.10f
        coords[0].touchMinor = 25f; // 25 / 500 == 0.05f
        MotionEvent down = MotionEvent.obtain(
                500L, 525L, MotionEvent.ACTION_DOWN, 1, props, coords,
                0, 0, 1f, 1f, 1, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        assertTrue(game.touchPointerController.getPacketSenderForTest().trySendTouchEvent(container, down));
        down.recycle();

        assertEquals(1, batches.size());
        byte[] b = batches.get(0);
        assertEquals(64, b.length);
        assertEquals(525_000L, VibeTouchPacketEncoder.readLongLe(b, 0));
        assertEquals(1, VibeTouchPacketEncoder.readIntLe(b, 8));
        assertEquals(0, b[12] & 0xFF);
        assertEquals(1, b[13] & 0xFF);
        assertEquals(0, (b[14] & 0xFF) | ((b[15] & 0xFF) << 8));

        int c0 = VibeTouchPacketEncoder.HEADER_BYTES; // 16
        assertEquals(5, VibeTouchPacketEncoder.readIntLe(b, c0));
        assertEquals(VibeTouchPacketEncoder.TOOL_FINGER, VibeTouchPacketEncoder.readIntLe(b, c0 + 4));
        assertEquals(VibeTouchPacketEncoder.PHASE_DOWN, VibeTouchPacketEncoder.readIntLe(b, c0 + 8));
        assertEquals(0.50f, VibeTouchPacketEncoder.readFloatLe(b, c0 + 12), 1e-4f);
        assertEquals(0.25f, VibeTouchPacketEncoder.readFloatLe(b, c0 + 16), 1e-4f);
        assertEquals(0.80f, VibeTouchPacketEncoder.readFloatLe(b, c0 + 20), 1e-4f);
        assertEquals(0.10f, VibeTouchPacketEncoder.readFloatLe(b, c0 + 40), 1e-4f);
        assertEquals(0.05f, VibeTouchPacketEncoder.readFloatLe(b, c0 + 44), 1e-4f);
        vsp.destroy();
    }

    @Test
    public void testAddendumSaturatingU16DecodeTimeClampAndStrictUnder800LineProductionCeiling() throws Exception {
        // 1. Saturating u16 clamp (<= 65535 us) on clientDecodeQueueUs and clientDecodeDurUs
        assertEquals(0, VibeProtocolConstants.clampU16DecodeTimeUs(-500L));
        assertEquals(18_450, VibeProtocolConstants.clampU16DecodeTimeUs(18_450L));
        assertEquals(65_535, VibeProtocolConstants.clampU16DecodeTimeUs(65_536L));
        assertEquals(65_535, VibeProtocolConstants.clampU16DecodeTimeUs(120_000L));

        AtomicInteger observedQueueUs = new AtomicInteger(-1);
        AtomicInteger observedDurUs = new AtomicInteger(-1);
        VibeQuicNativeBridge.setE2eDiagnosticPollInterceptorForTest((h, qUs, dUs, budgetUs) -> {
            observedQueueUs.set(qUs);
            observedDurUs.set(dUs);
            return "{\"wire_observability_active\":true,\"total_e2e_us\":70000,\"dominant_bottleneck\":\"ClientDecoderBacklog\"}";
        });
        VibeObservabilityController obs = new VibeObservabilityController(true);
        obs.attachSession(88L);
        assertNotNull(obs.pollDiagnosticReport(-25, 92_340, 16_666));
        assertEquals(0, observedQueueUs.get());
        assertEquals("Software decode / Surface stall > 65.5 ms must saturate to 65535 without u16 wrap",
                65_535, observedDurUs.get());

        // 2. Verify EVERY production .java file under app/src/main/java is strictly < 800 lines (and < 765)
        File moduleDir = new File("src/main/java").exists() ? new File(".") : new File("app");
        Path prodJavaRoot = new File(moduleDir, "src/main/java").toPath();
        assertTrue("Production source directory must exist: " + prodJavaRoot, Files.isDirectory(prodJavaRoot));
        try (Stream<Path> walk = Files.walk(prodJavaRoot)) {
            walk.filter(p -> p.toString().endsWith(".java")).forEach(p -> {
                try {
                    long lines = Files.readAllLines(p, StandardCharsets.UTF_8).size();
                    assertTrue("Production file exceeds 800-line hard limit (" + lines + " lines): " + p,
                            lines < 800L);
                } catch (Exception e) {
                    throw new RuntimeException(e);
                }
            });
        }
    }
}
