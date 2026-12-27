package com.limelight;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.content.Context;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.SurfaceView;
import android.view.View;
import android.widget.FrameLayout;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.binding.crypto.AndroidCryptoProvider;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.capture.NullCaptureProvider;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.ui.StreamContainer;
import com.limelight.utils.PanZoomHandler;
import com.limelight.utils.WindowsVkConstants;
import com.limelight.vibe.VibeDuplexMicController;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeTouchPacketEncoder;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.stream.Collectors;
import java.util.stream.Stream;

/**
 * Round-5 (5/5) deep-audit regression suite verifying:
 * <ul>
 *     <li>{@code [P0][R5-01]} Cross-repo SSOT {@code vsp.touch.v1} wire enums ({@code TOOL_* 1..3},
 *         {@code PHASE_* 1..8}) and {@link VibeTouchPacketEncoder#mapLiTouchEventToVspPhase(byte)};</li>
 *     <li>{@code [P0][R5-02]} Two-stage {@link PanZoomHandler} inverse coordinate transform across
 *         {@code innerSurface}, {@code streamContainer / null}, and sibling {@code backgroundTouchView}
 *         under {@code 1.0x} and {@code 2.0x} zoom/pan with {@code 0.0px} drift;</li>
 *     <li>{@code [P1][R5-03]} Null {@code videoDecoder} safety during foreground invalid-Surface
 *         suspended {@code FULL} recovery in render and input threads;</li>
 *     <li>{@code [P1][R5-04A/04B/05]} Sidecar dual-stack VSP-first keyboard + IME causal co-channel
 *         routing, focus-loss / drain 40B {@code PHASE_CANCEL_ALL (8)}, {@code view == null} stylus
 *         hover fallback, and {@link Game#hasActiveInputTransport()};</li>
 *     <li>{@code [P1][R5-06]} &amp; {@code [P2][R5-07/08]} {@code VIBE_ERR_ENOSPC = -28} single-resize
 *         adaptive video pull, mic odd-byte truncation + loop deduplication, and {@code < 800} line ceiling.</li>
 * </ul>
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
public class Round5TouchEnumAndPanZoomGeometryTest {

    private static File resolveModuleFile(String relativeToApp) {
        File cwd = new File(System.getProperty("user.dir", "."));
        File direct = new File(cwd, relativeToApp);
        if (direct.exists()) {
            return direct;
        }
        return new File(cwd, "app/" + relativeToApp);
    }

    private static NvConnection createDummyConnection(Context context) {
        StreamConfiguration streamConfig = new StreamConfiguration.Builder()
                .setApp(new NvApp("Desktop", "desktop-uuid", 1, false))
                .setResolution(1920, 1080)
                .setRefreshRate(60)
                .setBitrate(20_000)
                .build();
        return new NvConnection(
                context,
                new ComputerDetails.AddressTuple("10.144.144.1", 47989),
                47984,
                "round5-test-uid",
                streamConfig,
                new AndroidCryptoProvider(context),
                null);
    }

    @Before
    public void setUp() {
        ShadowMoonBridge.resetCapturedEvents();
        VibeQuicNativeBridge.setForceNativeUnavailableForTest(false);
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(null);
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(null);
        VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest(null);
    }

    @After
    public void tearDown() {
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(null);
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(null);
        VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest(null);
        VibeQuicNativeBridge.setForceNativeUnavailableForTest(false);
        ShadowMoonBridge.resetCapturedEvents();
    }

    @Test
    public void testR501CrossRepoSsotTouchEnumsAndDownMoveUpStylusWireEncoding() {
        // 1. Exact SSOT tool constants (1..3)
        assertEquals(1, VibeProtocolConstants.TOUCH_TOOL_FINGER);
        assertEquals(2, VibeProtocolConstants.TOUCH_TOOL_PEN_STYLUS);
        assertEquals(3, VibeProtocolConstants.TOUCH_TOOL_PEN_ERASER);

        assertEquals(1, VibeTouchPacketEncoder.mapMotionToolType(MotionEvent.TOOL_TYPE_FINGER));
        assertEquals(2, VibeTouchPacketEncoder.mapMotionToolType(MotionEvent.TOOL_TYPE_STYLUS));
        assertEquals(3, VibeTouchPacketEncoder.mapMotionToolType(MotionEvent.TOOL_TYPE_ERASER));

        // 2. Exact SSOT phase constants (1..8) and bijective LI_TOUCH_EVENT_* -> PHASE_* mapping
        assertEquals(1, VibeProtocolConstants.TOUCH_PHASE_DOWN);
        assertEquals(2, VibeProtocolConstants.TOUCH_PHASE_MOVE);
        assertEquals(3, VibeProtocolConstants.TOUCH_PHASE_UP);
        assertEquals(4, VibeProtocolConstants.TOUCH_PHASE_HOVER);
        assertEquals(5, VibeProtocolConstants.TOUCH_PHASE_CANCEL);
        assertEquals(6, VibeProtocolConstants.TOUCH_PHASE_BUTTON_ONLY);
        assertEquals(7, VibeProtocolConstants.TOUCH_PHASE_HOVER_LEAVE);
        assertEquals(8, VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL);

        assertEquals(1, VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(MoonBridge.LI_TOUCH_EVENT_DOWN));
        assertEquals(2, VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(MoonBridge.LI_TOUCH_EVENT_MOVE));
        assertEquals(3, VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(MoonBridge.LI_TOUCH_EVENT_UP));
        assertEquals(4, VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(MoonBridge.LI_TOUCH_EVENT_HOVER));
        assertEquals(5, VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(MoonBridge.LI_TOUCH_EVENT_CANCEL));
        assertEquals(6, VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(MoonBridge.LI_TOUCH_EVENT_BUTTON_ONLY));
        assertEquals(7, VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(MoonBridge.LI_TOUCH_EVENT_HOVER_LEAVE));
        assertEquals(8, VibeTouchPacketEncoder.mapLiTouchEventToVspPhase(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL));
        assertEquals(0, VibeTouchPacketEncoder.mapLiTouchEventToVspPhase((byte) -1));

        // 3. End-to-end GameStylusAndTouchPacketSender wire verification across DOWN -> MOVE -> UP & Eraser HOVER
        Context ctx = ApplicationProvider.getApplicationContext();
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(ctx);
        game.prefConfig.enableTouchSensitivity = false;
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);

        StreamContainer container = new StreamContainer(ctx, null);
        container.init(game, game.prefConfig);
        container.layout(0, 0, 1920, 1080);
        container.getSurfaceView().layout(0, 0, 1920, 1080);
        game.streamContainer = container;

        VibeSessionCoordinator vsp = new VibeSessionCoordinator(activity, game.prefConfig, 1920, 1080);
        vsp.bindActiveTransportHandle(7777L, null);
        game.vibeSessionCoordinator = vsp;

        List<byte[]> wireFrames = new ArrayList<>();
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(
                (handle, trackId, frameSeq, tsUs, count, packed) -> {
                    wireFrames.add(Arrays.copyOf(packed, VibeTouchPacketEncoder.batchByteLength(count)));
                    return 0;
                });

        GameStylusAndTouchPacketSender sender = game.touchPointerController.getPacketSenderForTest();
        int[] actions = new int[]{MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP};
        for (int idx = 0; idx < actions.length; idx++) {
            MotionEvent ev = MotionEvent.obtain(100L, 100L + idx * 10L, actions[idx], 960f, 540f, 0);
            ev.setSource(InputDevice.SOURCE_TOUCHSCREEN);
            assertTrue(sender.trySendTouchEvent(container, ev));
            ev.recycle();
        }
        assertEquals(3, wireFrames.size());
        int c0 = VibeTouchPacketEncoder.contactOffset(0);
        // Finger DOWN (tool=1, phase=1), MOVE (tool=1, phase=2), UP (tool=1, phase=3)
        assertEquals(VibeProtocolConstants.TOUCH_TOOL_FINGER, VibeTouchPacketEncoder.readIntLe(wireFrames.get(0), c0 + 4));
        assertEquals(VibeProtocolConstants.TOUCH_PHASE_DOWN, VibeTouchPacketEncoder.readIntLe(wireFrames.get(0), c0 + 8));
        assertEquals(VibeProtocolConstants.TOUCH_PHASE_MOVE, VibeTouchPacketEncoder.readIntLe(wireFrames.get(1), c0 + 8));
        assertEquals(VibeProtocolConstants.TOUCH_PHASE_UP, VibeTouchPacketEncoder.readIntLe(wireFrames.get(2), c0 + 8));

        // Eraser HOVER_MOVE -> tool=3 (TOOL_PEN_ERASER), phase=4 (PHASE_HOVER)
        MotionEvent.PointerProperties[] penProps = new MotionEvent.PointerProperties[]{new MotionEvent.PointerProperties()};
        penProps[0].id = 0;
        penProps[0].toolType = MotionEvent.TOOL_TYPE_ERASER;
        MotionEvent.PointerCoords[] penCoords = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        penCoords[0].x = 480f;
        penCoords[0].y = 270f;
        MotionEvent eraserHover = MotionEvent.obtain(
                200L, 210L, MotionEvent.ACTION_HOVER_MOVE, 1, penProps, penCoords,
                0, 0, 1f, 1f, 2, 0, InputDevice.SOURCE_STYLUS, 0);
        assertTrue(sender.trySendPenEvent(container, eraserHover));
        eraserHover.recycle();

        byte[] eraserWire = wireFrames.get(3);
        assertEquals(VibeProtocolConstants.TOUCH_TOOL_PEN_ERASER, VibeTouchPacketEncoder.readIntLe(eraserWire, c0 + 4));
        assertEquals(VibeProtocolConstants.TOUCH_PHASE_HOVER, VibeTouchPacketEncoder.readIntLe(eraserWire, c0 + 8));
        assertEquals(0.25f, VibeTouchPacketEncoder.readFloatLe(eraserWire, c0 + 12), 1e-4f);
        assertEquals(0.25f, VibeTouchPacketEncoder.readFloatLe(eraserWire, c0 + 16), 1e-4f);
        vsp.destroy();
    }

    @Test
    public void testR502TwoStagePanZoom1xAnd2xZeroDriftAcrossInnerSurfaceContainerAndSiblingViews() {
        Context ctx = ApplicationProvider.getApplicationContext();
        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(ctx);
        game.prefConfig.enableTouchSensitivity = false;
        game.conn = createDummyConnection(ctx);
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);

        // Simulate a 2400x1080 wide display hosting a centered 1920x1080 letterboxed StreamContainer
        // (left = 240, top = 0, pivot = (960, 540)) and a full-screen 2400x1080 backgroundTouchView.
        View backgroundTouchView = new View(ctx);
        backgroundTouchView.layout(0, 0, 2400, 1080);

        StreamContainer container = new StreamContainer(ctx, null);
        container.init(game, game.prefConfig);
        container.layout(240, 0, 240 + 1920, 1080);
        container.setPivotX(960f);
        container.setPivotY(540f);
        SurfaceView innerSurface = container.getSurfaceView();
        innerSurface.layout(0, 0, 1920, 1080);
        game.streamContainer = container;

        PanZoomHandler panZoom = new PanZoomHandler(ctx, game, innerSurface, container, game.prefConfig);
        GameStylusAndTouchPacketSender sender = game.touchPointerController.getPacketSenderForTest();
        float[] norm = new float[2];

        // Target remote pixel: (630, 420) on 1920x1080 -> exact normalized (0.328125, 0.3888889)
        final float targetStreamX = 630.0f;
        final float targetStreamY = 420.0f;
        final float expectedNormX = targetStreamX / 1920.0f;
        final float expectedNormY = targetStreamY / 1080.0f;

        // ---- Case A: 1.0x unzoomed ----
        panZoom.setInitialZoomAndPan(1.0f, 0.0f, 0.0f);
        sender.mapViewPointToStreamNormalized(innerSurface, targetStreamX, targetStreamY, norm);
        assertEquals(expectedNormX, norm[0], 1e-6f);
        assertEquals(expectedNormY, norm[1], 1e-6f);

        sender.mapViewPointToStreamNormalized(container, targetStreamX, targetStreamY, norm);
        assertEquals(expectedNormX, norm[0], 1e-6f);
        assertEquals(expectedNormY, norm[1], 1e-6f);

        sender.mapViewPointToStreamNormalized(backgroundTouchView, 240.0f + targetStreamX, targetStreamY, norm);
        assertEquals(expectedNormX, norm[0], 1e-6f);
        assertEquals(expectedNormY, norm[1], 1e-6f);

        // ---- Case B: 2.0x PanZoomHandler zoom & pan on innerSurface (pivot = (0, 0), scale = 2.0, pan = (-300, -150)) ----
        // Even if streamContainer itself hypothetically had a non-1 scale, Case 2 (touchedView == container || null)
        // MUST NOT divide by streamContainer.getScaleX(), while Case 3 (backgroundTouchView) inverts both stages!
        panZoom.setInitialZoomAndPan(2.0f, -300.0f, -150.0f);
        // Forward in container local space: cx = -300 + 630 * 2.0 = 960.0, cy = -150 + 420 * 2.0 = 690.0
        final float containerLocalX = -300.0f + targetStreamX * 2.0f; // 960.0f
        final float containerLocalY = -150.0f + targetStreamY * 2.0f; // 690.0f

        // 1) touchedView == innerSurface (Android ViewGroup already inverted to innerSurface local space)
        sender.mapViewPointToStreamNormalized(innerSurface, targetStreamX, targetStreamY, norm);
        assertEquals(expectedNormX, norm[0], 1e-6f);
        assertEquals(expectedNormY, norm[1], 1e-6f);

        // 2) touchedView == streamContainer or null (already in container space; inverts innerSurface 2x zoom/pan)
        container.setScaleX(1.5f); // verify Case 2 strictly ignores outer container scale!
        container.setScaleY(1.5f);
        sender.mapViewPointToStreamNormalized(container, containerLocalX, containerLocalY, norm);
        assertEquals(expectedNormX, norm[0], 1e-6f);
        assertEquals(expectedNormY, norm[1], 1e-6f);

        sender.mapViewPointToStreamNormalized(null, containerLocalX, containerLocalY, norm);
        assertEquals(expectedNormX, norm[0], 1e-6f);
        assertEquals(expectedNormY, norm[1], 1e-6f);

        // 3) touchedView == backgroundTouchView sibling: forward from container (cx=960, cy=690) with
        //    container left=240, top=0, pivot=(960, 540), scale=1.5 ->
        //    parentX = 240 + 960 + (960 - 960) * 1.5 = 1200.0,
        //    parentY = 0 + 540 + (690 - 540) * 1.5 = 765.0
        sender.mapViewPointToStreamNormalized(backgroundTouchView, 1200.0f, 765.0f, norm);
        assertEquals(expectedNormX, norm[0], 1e-6f);
        assertEquals(expectedNormY, norm[1], 1e-6f);

        // 4) Verify updateMousePosition under 2.0x zoom/pan lands at exact pixel (630, 420) with 0.0px drift!
        container.setScaleX(1.0f);
        container.setScaleY(1.0f);
        ShadowMoonBridge.resetCapturedEvents();
        MotionEvent hoverOnContainer = MotionEvent.obtain(
                300L, 300L, MotionEvent.ACTION_HOVER_MOVE, containerLocalX, containerLocalY, 0);
        game.touchPointerController.dispatchUpdateMousePositionForTest(container, hoverOnContainer);
        hoverOnContainer.recycle();

        MotionEvent hoverOnSibling = MotionEvent.obtain(
                305L, 305L, MotionEvent.ACTION_HOVER_MOVE, 240.0f + containerLocalX, containerLocalY, 0);
        game.touchPointerController.dispatchUpdateMousePositionForTest(backgroundTouchView, hoverOnSibling);
        hoverOnSibling.recycle();

        List<ShadowMoonBridge.CapturedMousePositionPacket> mousePackets =
                ShadowMoonBridge.getCapturedMousePositions();
        assertEquals(2, mousePackets.size());
        for (ShadowMoonBridge.CapturedMousePositionPacket pkt : mousePackets) {
            assertEquals(630, pkt.x);
            assertEquals(420, pkt.y);
            assertEquals(1920, pkt.referenceWidth);
            assertEquals(1080, pkt.referenceHeight);
        }
    }

    @Test
    public void testR503NullDecoderGuardDuringForegroundInvalidSurfaceSuspendedRecovery() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        MediaCodecHelper.initialize(activity, "Adreno");
        AtomicInteger fatalCrashes = new AtomicInteger(0);
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(
                activity, prefs, e -> fatalCrashes.incrementAndGet(), 0, false, false, false, "Adreno", text -> {});

        // Configure synthetic HEVC format state while videoDecoder remains null (foreground suspended FULL recovery)
        renderer.notifyDecoderConfiguredForTest(MoonBridge.VIDEO_FORMAT_H265);

        // Submit VPS + SPS + PPS + IDR PICDATA while videoDecoder == null and backgroundSuspended == false:
        // fetchNextInputBuffer MUST return false cleanly (returning DR_NEED_IDR) without throwing NPE!
        byte[] dummyVps = new byte[]{0x00, 0x00, 0x00, 0x01, 0x40, 0x01};
        byte[] dummySps = new byte[]{0x00, 0x00, 0x00, 0x01, 0x42, 0x01};
        byte[] dummyPps = new byte[]{0x00, 0x00, 0x00, 0x01, 0x44, 0x01};
        byte[] dummyIdr = new byte[]{0x00, 0x00, 0x00, 0x01, 0x26, 0x01};

        assertEquals(MoonBridge.DR_OK, renderer.submitDecodeUnit(
                dummyVps, dummyVps.length, MoonBridge.BUFFER_TYPE_VPS, 1, MoonBridge.FRAME_TYPE_IDR, (char) 0, 10L, 11L));
        assertEquals(MoonBridge.DR_OK, renderer.submitDecodeUnit(
                dummySps, dummySps.length, MoonBridge.BUFFER_TYPE_SPS, 1, MoonBridge.FRAME_TYPE_IDR, (char) 0, 10L, 11L));
        assertEquals(MoonBridge.DR_OK, renderer.submitDecodeUnit(
                dummyPps, dummyPps.length, MoonBridge.BUFFER_TYPE_PPS, 1, MoonBridge.FRAME_TYPE_IDR, (char) 0, 10L, 11L));
        assertEquals("Null videoDecoder must cleanly return DR_NEED_IDR instead of throwing NullPointerException",
                MoonBridge.DR_NEED_IDR,
                renderer.submitDecodeUnit(
                        dummyIdr, dummyIdr.length, MoonBridge.BUFFER_TYPE_PICDATA,
                        1, MoonBridge.FRAME_TYPE_IDR, (char) 0, 10L, 11L));

        // Choreographer doFrame while videoDecoder == null must also be 100% NPE-free
        renderer.doFrame(System.nanoTime());
        assertEquals(0, fatalCrashes.get());
        renderer.cleanup();
    }

    @Test
    public void testR504AndR505SidecarKeyboardVspCoChannelFocusCancelAllNullViewStylusAndTransportGate() {
        Context ctx = ApplicationProvider.getApplicationContext();
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(ctx);
        game.prefConfig.ignoreSynthEvents = false;
        game.prefConfig.enableCommitText = true;
        game.conn = createDummyConnection(ctx);
        game.keyboardTranslator = new KeyboardTranslator(game.prefConfig);
        game.grabbedInput = true;
        game.connected = true;

        NullCaptureProvider captureProvider = new NullCaptureProvider();
        captureProvider.enableCapture();
        game.inputCaptureProvider = captureProvider;

        StreamContainer container = new StreamContainer(ctx, null);
        container.init(game, game.prefConfig);
        container.layout(0, 0, 1920, 1080);
        container.getSurfaceView().layout(0, 0, 1920, 1080);
        game.streamContainer = container;

        VibeSessionCoordinator vsp = new VibeSessionCoordinator(activity, game.prefConfig, 1920, 1080);
        vsp.bindActiveTransportHandle(9191L, null);
        game.vibeSessionCoordinator = vsp;

        // 1. [R5-04A] Sidecar dual-stack keyboard edges route via VSP dispatchPointerKeyAndWheel
        //    and short-circuit legacy game.conn.sendKeyboardInput (zero double-send!)
        List<int[]> capturedVspEdges = new ArrayList<>();
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(
                (handle, trackId, seq, x, y, mode, wv, wh, buttons, hasEdge, isDown, edgeGen, edgeVk) -> {
                    if (hasEdge) {
                        capturedVspEdges.add(new int[]{isDown ? 1 : 0, edgeVk, buttons});
                    }
                    return 0;
                });

        // Hold VSP left mouse button (buttonFlags = 1) and press Enter + DeleteSurroundingText(1, 0) (Backspace)
        assertTrue(vsp.dispatchPointerKeyAndWheel(5, -2, 0, 0, 1, false, 0, false));
        KeyEvent enterDown = new KeyEvent(0, 0, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER, 0, 0, 1, 28);
        KeyEvent enterUp = new KeyEvent(0, 5, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ENTER, 0, 0, 1, 28);
        assertTrue(game.handleKeyDown(enterDown));
        assertTrue(game.handleKeyUp(enterUp));
        assertTrue(game.handleDeleteSurroundingText(1, 0));

        assertEquals("Active VSP keyboard routing must short-circuit legacy NvConnection keyboard channel",
                0, ShadowMoonBridge.getCapturedKeyPackets().size());
        assertEquals(4, capturedVspEdges.size());
        assertEquals(1, capturedVspEdges.get(0)[0]);
        assertEquals(WindowsVkConstants.VK_RETURN, capturedVspEdges.get(0)[1]);
        assertEquals("Keyboard edge must preserve held VSP mouse buttonFlags", 1, capturedVspEdges.get(0)[2]);
        assertEquals(0, capturedVspEdges.get(1)[0]);
        assertEquals(WindowsVkConstants.VK_RETURN, capturedVspEdges.get(1)[1]);
        assertEquals(1, capturedVspEdges.get(2)[0]);
        assertEquals(WindowsVkConstants.VK_BACK, capturedVspEdges.get(2)[1]);
        assertEquals(0, capturedVspEdges.get(3)[0]);
        assertEquals(WindowsVkConstants.VK_BACK, capturedVspEdges.get(3)[1]);

        // If VSP returns failure (-1), keyboard input falls back seamlessly to game.conn!
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(
                (handle, trackId, seq, x, y, mode, wv, wh, buttons, hasEdge, isDown, edgeGen, edgeVk) -> -1);
        assertTrue(game.handleKeyDown(enterDown));
        assertTrue(game.handleKeyUp(enterUp));
        assertEquals(2, ShadowMoonBridge.getCapturedKeyPackets().size());

        // 2. [R5-04B] Both onWindowFocusLostOrBackground() and drainAllActiveInputs emit 64B (16+48) PHASE_CANCEL_ALL (8)
        List<byte[]> cancelFrames = new ArrayList<>();
        VibeQuicNativeBridge.setTouchFrameInterceptorForTest(
                (handle, trackId, frameSeq, tsUs, count, packed) -> {
                    cancelFrames.add(Arrays.copyOf(packed, VibeTouchPacketEncoder.batchByteLength(count)));
                    return 0;
                });

        vsp.onWindowFocusLostOrBackground();
        game.drainAllActiveInputs(true);
        assertEquals(2, cancelFrames.size());
        int cOff = VibeTouchPacketEncoder.contactOffset(0);
        for (byte[] cf : cancelFrames) {
            assertEquals(64, cf.length);
            assertEquals(0, VibeTouchPacketEncoder.readIntLe(cf, cOff));
            assertEquals(VibeProtocolConstants.TOUCH_TOOL_FINGER, VibeTouchPacketEncoder.readIntLe(cf, cOff + 4));
            assertEquals(VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL, VibeTouchPacketEncoder.readIntLe(cf, cOff + 8));
        }

        // 3. [R5-05] Standalone VSP mode (game.conn == null, vspHandle != 0L) + view == null stylus hover!
        game.conn = null;
        assertTrue("hasActiveInputTransport() must be true when standalone VSP handle is non-zero",
                game.hasActiveInputTransport());
        cancelFrames.clear();

        MotionEvent.PointerProperties[] stylusProps = new MotionEvent.PointerProperties[]{new MotionEvent.PointerProperties()};
        stylusProps[0].id = 0;
        stylusProps[0].toolType = MotionEvent.TOOL_TYPE_STYLUS;
        MotionEvent.PointerCoords[] stylusCoords = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        stylusCoords[0].x = 960f;
        stylusCoords[0].y = 540f;
        MotionEvent stylusHoverNullView = MotionEvent.obtain(
                400L, 410L, MotionEvent.ACTION_HOVER_MOVE, 1, stylusProps, stylusCoords,
                0, 0, 1f, 1f, 3, 0, InputDevice.SOURCE_STYLUS, 0);
        assertTrue("handleMotionEvent(null, stylusEvent) must fallback to game.streamContainer and succeed",
                game.handleMotionEvent(null, stylusHoverNullView));
        stylusHoverNullView.recycle();

        assertEquals(1, cancelFrames.size());
        assertEquals(VibeProtocolConstants.TOUCH_TOOL_PEN_STYLUS, VibeTouchPacketEncoder.readIntLe(cancelFrames.get(0), cOff + 4));
        assertEquals(VibeProtocolConstants.TOUCH_PHASE_HOVER, VibeTouchPacketEncoder.readIntLe(cancelFrames.get(0), cOff + 8));
        assertEquals(0.5f, VibeTouchPacketEncoder.readFloatLe(cancelFrames.get(0), cOff + 12), 1e-4f);
        assertEquals(0.5f, VibeTouchPacketEncoder.readFloatLe(cancelFrames.get(0), cOff + 16), 1e-4f);

        vsp.destroy();
        assertFalse("hasActiveInputTransport() must return false once both conn and VSP are unbound",
                game.hasActiveInputTransport());
    }

    @Test
    public void testR506AdaptiveEnospcVideoPullR507MicOddByteGuardAnd800LineCeiling() throws Exception {
        // 1. [R5-06] VIBE_ERR_ENOSPC (-28) single-resize adaptive video frame reader & outMeta4 contract
        assertEquals(-28, VibeProtocolConstants.VIBE_ERR_ENOSPC);
        byte[] expectedAu = new byte[12_345];
        for (int i = 0; i < expectedAu.length; i++) {
            expectedAu[i] = (byte) ((i * 31 + 7) & 0xFF);
        }
        AtomicInteger popAttempts = new AtomicInteger(0);
        VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest((handle, outBuf, outMeta4) -> {
            popAttempts.incrementAndGet();
            if (outBuf.length < expectedAu.length) {
                outMeta4[VibeQuicNativeBridge.VIDEO_META_IDX_REQUIRED_BYTES] = expectedAu.length;
                return VibeProtocolConstants.VIBE_ERR_ENOSPC;
            }
            System.arraycopy(expectedAu, 0, outBuf, 0, expectedAu.length);
            outMeta4[VibeQuicNativeBridge.VIDEO_META_IDX_TRACK_ID] = 1;
            outMeta4[VibeQuicNativeBridge.VIDEO_META_IDX_FRAME_ID] = 4096;
            outMeta4[VibeQuicNativeBridge.VIDEO_META_IDX_FLAGS] = 0x03;
            outMeta4[VibeQuicNativeBridge.VIDEO_META_IDX_LTR_SLOT] = 2;
            return expectedAu.length;
        });

        VibeQuicNativeBridge.AdaptiveVideoFrameBuffer adaptiveBuf =
                new VibeQuicNativeBridge.AdaptiveVideoFrameBuffer(2048);
        int[] meta4 = new int[VibeQuicNativeBridge.VIDEO_PULL_META_LEN];
        int pulled = VibeQuicNativeBridge.popVideoFrameAdaptive(555L, adaptiveBuf, meta4);
        assertEquals(expectedAu.length, pulled);
        assertEquals("Adaptive pull must resize and retry in exact 2 calls", 2, popAttempts.get());
        assertEquals(expectedAu.length, adaptiveBuf.capacity());
        assertEquals(1, meta4[VibeQuicNativeBridge.VIDEO_META_IDX_TRACK_ID]);
        assertEquals(4096, meta4[VibeQuicNativeBridge.VIDEO_META_IDX_FRAME_ID]);
        assertEquals(0x03, meta4[VibeQuicNativeBridge.VIDEO_META_IDX_FLAGS]);
        assertEquals(2, meta4[VibeQuicNativeBridge.VIDEO_META_IDX_LTR_SLOT]);
        assertArrayEquals(expectedAu, Arrays.copyOf(adaptiveBuf.data(), pulled));

        // 2. [R5-07 & R5-08] Mic odd-byte sanitization, capture loop deduplication, and OrderedKeyTextQueue mask
        assertEquals(0, VibeDuplexMicController.sanitizeEvenPcmBytes(-5));
        assertEquals(0, VibeDuplexMicController.sanitizeEvenPcmBytes(0));
        assertEquals(0, VibeDuplexMicController.sanitizeEvenPcmBytes(1));
        assertEquals(958, VibeDuplexMicController.sanitizeEvenPcmBytes(959));
        assertEquals(960, VibeDuplexMicController.sanitizeEvenPcmBytes(960));

        String micSrc = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/vibe/VibeDuplexMicController.java").toPath()),
                StandardCharsets.UTF_8);
        int runLoopIdx = micSrc.indexOf("private void runCaptureLoop()");
        assertTrue(runLoopIdx > 0);
        assertTrue("runCaptureLoop must delegate directly to ingestCapturedPcmSamples",
                micSrc.indexOf("ingestCapturedPcmSamples(", runLoopIdx) > runLoopIdx);

        String queueSrc = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/nvstream/jni/OrderedKeyTextQueue.java").toPath()),
                StandardCharsets.UTF_8);
        assertTrue("OrderedKeyTextQueue.exitDirectInputJni must use explicit GATE_OPEN_BIT & READER_COUNT_MASK predicate",
                queueSrc.contains("(after & GATE_OPEN_BIT) == 0 && (after & READER_COUNT_MASK) == 0"));

        // 3. Enforce strict < 800-line ceiling across 100% of production .java files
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
