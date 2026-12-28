package com.limelight.shadows;

import com.limelight.nvstream.jni.MoonBridge;

import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.IntSupplier;

@Implements(value = com.limelight.nvstream.jni.MoonBridge.class, isInAndroidSdk = false)
public class ShadowMoonBridge {

    public static final class CapturedKeyPacket {
        public final short keyMap;
        public final byte keyDirection;
        public final byte modifier;
        public final byte flags;

        public CapturedKeyPacket(short keyMap, byte keyDirection, byte modifier, byte flags) {
            this.keyMap = keyMap;
            this.keyDirection = keyDirection;
            this.modifier = modifier;
            this.flags = flags;
        }
    }

    public static final class CapturedMouseButtonPacket {
        public final byte buttonEvent;
        public final byte mouseButton;

        public CapturedMouseButtonPacket(byte buttonEvent, byte mouseButton) {
            this.buttonEvent = buttonEvent;
            this.mouseButton = mouseButton;
        }
    }

    public static final class CapturedMousePositionPacket {
        public final short x;
        public final short y;
        public final short referenceWidth;
        public final short referenceHeight;

        public CapturedMousePositionPacket(short x, short y, short referenceWidth, short referenceHeight) {
            this.x = x;
            this.y = y;
            this.referenceWidth = referenceWidth;
            this.referenceHeight = referenceHeight;
        }
    }

    public static final class CapturedWireTimelineEvent {
        public final boolean isKey;
        public final byte[] utf8Bytes;
        public final CapturedKeyPacket keyPacket;

        private CapturedWireTimelineEvent(boolean isKey, byte[] utf8Bytes, CapturedKeyPacket keyPacket) {
            this.isKey = isKey;
            this.utf8Bytes = utf8Bytes;
            this.keyPacket = keyPacket;
        }

        static CapturedWireTimelineEvent utf8(byte[] bytes) {
            return new CapturedWireTimelineEvent(false, bytes, null);
        }

        static CapturedWireTimelineEvent key(CapturedKeyPacket pkt) {
            return new CapturedWireTimelineEvent(true, null, pkt);
        }

        public String decodeUtf8String() {
            return utf8Bytes != null ? new String(utf8Bytes, StandardCharsets.UTF_8) : "";
        }
    }

    private static final List<byte[]> SENT_UTF8_PAYLOADS = Collections.synchronizedList(new ArrayList<>());
    private static final List<CapturedKeyPacket> SENT_KEY_PACKETS = Collections.synchronizedList(new ArrayList<>());
    private static final List<CapturedWireTimelineEvent> SENT_WIRE_TIMELINE =
            Collections.synchronizedList(new ArrayList<>());
    private static final List<CapturedMouseButtonPacket> SENT_MOUSE_BUTTONS =
            Collections.synchronizedList(new ArrayList<>());
    private static final List<CapturedMousePositionPacket> SENT_MOUSE_POSITIONS =
            Collections.synchronizedList(new ArrayList<>());
    private static final List<Byte> SENT_TOUCH_EVENTS = Collections.synchronizedList(new ArrayList<>());
    private static final List<Byte> SENT_PEN_EVENTS = Collections.synchronizedList(new ArrayList<>());
    private static final List<float[]> SENT_TOUCH_POINTS = Collections.synchronizedList(new ArrayList<>());
    private static final List<float[]> SENT_PEN_POINTS = Collections.synchronizedList(new ArrayList<>());

    private static volatile int simulatedUtf8MaxBytesPerCall = Integer.MAX_VALUE;
    private static volatile IntSupplier keyboardReturnCodeOverride = null;
    private static volatile Runnable utf8NativeCallHook = null;
    private static volatile Runnable directInputNativeCallHook = null;
    private static volatile Runnable stopConnectionNativeHook = null;
    private static final AtomicInteger utf8NativeCallCount = new AtomicInteger(0);
    private static final AtomicInteger mouseMoveNativeCallCount = new AtomicInteger(0);
    private static final AtomicInteger idrRequestCallCount = new AtomicInteger(0);
    private static final AtomicInteger stopConnectionNativeCallCount = new AtomicInteger(0);

    @Implementation
    protected static void __staticInitializer__() {
        // Prevent System.loadLibrary("moonlight-core") during JVM Robolectric tests while preserving constants
        org.robolectric.util.ReflectionHelpers.setStaticField(
                MoonBridge.class, "AUDIO_CONFIGURATION_STEREO", new MoonBridge.AudioConfiguration(2, 0x3));
        org.robolectric.util.ReflectionHelpers.setStaticField(
                MoonBridge.class, "AUDIO_CONFIGURATION_51_SURROUND", new MoonBridge.AudioConfiguration(6, 0x3F));
        org.robolectric.util.ReflectionHelpers.setStaticField(
                MoonBridge.class, "AUDIO_CONFIGURATION_71_SURROUND", new MoonBridge.AudioConfiguration(8, 0x63F));
    }

    public static void resetCapturedEvents() {
        MoonBridge.resetInputBackoffForSession();
        simulatedUtf8MaxBytesPerCall = Integer.MAX_VALUE;
        keyboardReturnCodeOverride = null;
        utf8NativeCallHook = null;
        directInputNativeCallHook = null;
        stopConnectionNativeHook = null;
        utf8NativeCallCount.set(0);
        mouseMoveNativeCallCount.set(0);
        idrRequestCallCount.set(0);
        stopConnectionNativeCallCount.set(0);
        SENT_UTF8_PAYLOADS.clear();
        SENT_KEY_PACKETS.clear();
        SENT_WIRE_TIMELINE.clear();
        SENT_MOUSE_BUTTONS.clear();
        SENT_MOUSE_POSITIONS.clear();
        SENT_TOUCH_EVENTS.clear();
        SENT_PEN_EVENTS.clear();
        SENT_TOUCH_POINTS.clear();
        SENT_PEN_POINTS.clear();
    }

    @Implementation
    public static void setSimulatedUtf8MaxBytesPerCall(int maxBytesPerCall) {
        simulatedUtf8MaxBytesPerCall = maxBytesPerCall > 0 ? maxBytesPerCall : Integer.MAX_VALUE;
    }

    @Implementation
    public static long vspOpusDecoderCreate(int sampleRate, int channels) {
        return (sampleRate > 0 && (channels == 1 || channels == 2)) ? 1L : 0L;
    }

    @Implementation
    public static int vspOpusDecode(long handle, byte[] opus, int len, java.nio.ByteBuffer out, int maxSamples) {
        return (handle != 0L && out != null && maxSamples >= 960) ? 960 : -1;
    }

    @Implementation
    public static void vspOpusDecoderReset(long handle) {
    }

    @Implementation
    public static void vspOpusDecoderDestroy(long handle) {
    }

    public static void setKeyboardReturnCodeOverride(IntSupplier supplier) {
        keyboardReturnCodeOverride = supplier;
    }

    public static void setUtf8NativeCallHook(Runnable hook) {
        utf8NativeCallHook = hook;
    }

    public static void setDirectInputNativeCallHook(Runnable hook) {
        directInputNativeCallHook = hook;
    }

    public static void setStopConnectionNativeHook(Runnable hook) {
        stopConnectionNativeHook = hook;
    }

    public static int getUtf8NativeCallCount() {
        return utf8NativeCallCount.get();
    }

    public static int getMouseMoveNativeCallCount() {
        return mouseMoveNativeCallCount.get();
    }

    public static int getIdrRequestCallCount() {
        return idrRequestCallCount.get();
    }

    public static int getStopConnectionNativeCallCount() {
        return stopConnectionNativeCallCount.get();
    }

    public static List<byte[]> getCapturedUtf8Payloads() {
        synchronized (SENT_UTF8_PAYLOADS) {
            return new ArrayList<>(SENT_UTF8_PAYLOADS);
        }
    }

    public static List<CapturedKeyPacket> getCapturedKeyPackets() {
        synchronized (SENT_KEY_PACKETS) {
            return new ArrayList<>(SENT_KEY_PACKETS);
        }
    }

    public static List<CapturedWireTimelineEvent> getCapturedWireTimeline() {
        synchronized (SENT_WIRE_TIMELINE) {
            return new ArrayList<>(SENT_WIRE_TIMELINE);
        }
    }

    public static List<CapturedMouseButtonPacket> getCapturedMouseButtons() {
        synchronized (SENT_MOUSE_BUTTONS) {
            return new ArrayList<>(SENT_MOUSE_BUTTONS);
        }
    }

    public static List<CapturedMousePositionPacket> getCapturedMousePositions() {
        synchronized (SENT_MOUSE_POSITIONS) {
            return new ArrayList<>(SENT_MOUSE_POSITIONS);
        }
    }

    public static List<Byte> getCapturedTouchEventTypes() {
        synchronized (SENT_TOUCH_EVENTS) {
            return new ArrayList<>(SENT_TOUCH_EVENTS);
        }
    }

    public static List<Byte> getCapturedPenEventTypes() {
        synchronized (SENT_PEN_EVENTS) {
            return new ArrayList<>(SENT_PEN_EVENTS);
        }
    }

    public static List<float[]> getCapturedTouchPoints() {
        synchronized (SENT_TOUCH_POINTS) {
            return new ArrayList<>(SENT_TOUCH_POINTS);
        }
    }

    public static List<float[]> getCapturedPenPoints() {
        synchronized (SENT_PEN_POINTS) {
            return new ArrayList<>(SENT_PEN_POINTS);
        }
    }

    @Implementation
    public static int startConnectionNative(String address, String appVersion, String gfeVersion,
                                            String rtspSessionUrl, int serverCodecModeSupport,
                                            int width, int height, int fps,
                                            int bitrate, int packetSize, int streamingRemotely,
                                            int audioConfiguration, int supportedVideoFormats,
                                            int clientRefreshRateX100,
                                            byte[] riAesKey, byte[] riAesIv,
                                            int videoCapabilities,
                                            int colorSpace, int colorRange) {
        return 0;
    }

    @Implementation
    public static int sendUtf8BytesNative(byte[] utf8, int offset, int length) {
        if (utf8 == null || offset < 0 || length < 0 || offset + length > utf8.length) {
            return -1;
        }
        if (length == 0) {
            return 0;
        }
        utf8NativeCallCount.incrementAndGet();
        Runnable hook = utf8NativeCallHook;
        if (hook != null) {
            hook.run();
        }
        int cap = Math.min(length, simulatedUtf8MaxBytesPerCall);
        if (cap < length) {
            int trim = cap;
            while (trim > 0 && ((utf8[offset + trim - 1] & 0xC0) == 0x80)) {
                trim--;
            }
            if (trim > 0) {
                int lead = utf8[offset + trim - 1] & 0xFF;
                int expectedLen = 1;
                if ((lead & 0xE0) == 0xC0) expectedLen = 2;
                else if ((lead & 0xF0) == 0xE0) expectedLen = 3;
                else if ((lead & 0xF8) == 0xF0) expectedLen = 4;
                if (cap - (trim - 1) < expectedLen && trim > 1) {
                    cap = trim - 1;
                }
            }
        }
        byte[] slice = Arrays.copyOfRange(utf8, offset, offset + cap);
        SENT_UTF8_PAYLOADS.add(slice);
        SENT_WIRE_TIMELINE.add(CapturedWireTimelineEvent.utf8(slice));
        return cap;
    }

    @Implementation
    public static int sendKeyboardInputNative(short keyMap, byte keyDirection, byte modifier, byte flags) {
        IntSupplier override = keyboardReturnCodeOverride;
        if (override != null) {
            int rc = override.getAsInt();
            if (rc != 0) {
                return rc;
            }
        }
        CapturedKeyPacket pkt = new CapturedKeyPacket(keyMap, keyDirection, modifier, flags);
        SENT_KEY_PACKETS.add(pkt);
        SENT_WIRE_TIMELINE.add(CapturedWireTimelineEvent.key(pkt));
        return 0;
    }

    @Implementation
    public static void stopConnectionNative() {
        stopConnectionNativeCallCount.incrementAndGet();
        Runnable hook = stopConnectionNativeHook;
        if (hook != null) {
            hook.run();
        }
    }

    @Implementation
    public static void requestIdrFrame() {
        idrRequestCallCount.incrementAndGet();
    }

    @Implementation
    public static void sendMouseMoveNative(short deltaX, short deltaY) {
        mouseMoveNativeCallCount.incrementAndGet();
        Runnable hook = directInputNativeCallHook;
        if (hook != null) {
            hook.run();
        }
    }

    @Implementation
    public static void sendMousePositionNative(short x, short y, short referenceWidth, short referenceHeight) {
        SENT_MOUSE_POSITIONS.add(new CapturedMousePositionPacket(x, y, referenceWidth, referenceHeight));
        Runnable hook = directInputNativeCallHook;
        if (hook != null) {
            hook.run();
        }
    }

    @Implementation
    public static void sendMouseButtonNative(byte buttonEvent, byte mouseButton) {
        SENT_MOUSE_BUTTONS.add(new CapturedMouseButtonPacket(buttonEvent, mouseButton));
        Runnable hook = directInputNativeCallHook;
        if (hook != null) {
            hook.run();
        }
    }

    @Implementation
    public static int sendTouchEventNative(byte eventType, int pointerId, float x, float y, float pressure,
                                           float contactAreaMajor, float contactAreaMinor, short rotation) {
        SENT_TOUCH_EVENTS.add(eventType);
        SENT_TOUCH_POINTS.add(new float[]{x, y, pressure});
        Runnable hook = directInputNativeCallHook;
        if (hook != null) {
            hook.run();
        }
        return 0;
    }

    @Implementation
    public static int sendPenEventNative(byte eventType, byte toolType, byte penButtons, float x, float y,
                                         float pressure, float contactAreaMajor, float contactAreaMinor,
                                         short rotation, byte tilt) {
        SENT_PEN_EVENTS.add(eventType);
        SENT_PEN_POINTS.add(new float[]{x, y, pressure});
        Runnable hook = directInputNativeCallHook;
        if (hook != null) {
            hook.run();
        }
        return 0;
    }

    @Implementation
    public static void sendMultiControllerInputNative(short controllerNumber,
                                                      short activeGamepadMask, int buttonFlags,
                                                      byte leftTrigger, byte rightTrigger,
                                                      short leftStickX, short leftStickY,
                                                      short rightStickX, short rightStickY) {
        Runnable hook = directInputNativeCallHook;
        if (hook != null) {
            hook.run();
        }
    }

    @Implementation
    public static int CAPABILITY_SLICES_PER_FRAME(byte s) {
        return s << 24;
    }

    @Implementation
    public static int getPendingAudioDuration() {
        return 0;
    }

    @Implementation
    public static int testClientConnectivity(String testServerHostName, int referencePort, int testFlags) {
        return MoonBridge.ML_TEST_RESULT_INCONCLUSIVE;
    }

    @Implementation
    public static int getPortFlagsFromTerminationErrorCode(int errorCode) {
        return 0;
    }

    @Implementation
    public static String stringifyPortFlags(int portFlags, String separator) {
        if (portFlags == 0) {
            return "";
        }
        String sep = separator != null ? separator : "\n";
        StringBuilder sb = new StringBuilder();
        if ((portFlags & MoonBridge.ML_PORT_FLAG_TCP_47984) != 0) {
            sb.append("TCP 47984");
        }
        if ((portFlags & MoonBridge.ML_PORT_FLAG_TCP_47989) != 0) {
            if (sb.length() > 0) sb.append(sep);
            sb.append("TCP 47989");
        }
        if ((portFlags & MoonBridge.ML_PORT_FLAG_UDP_47998) != 0) {
            if (sb.length() > 0) sb.append(sep);
            sb.append("UDP 47998");
        }
        if ((portFlags & MoonBridge.ML_PORT_FLAG_UDP_47999) != 0) {
            if (sb.length() > 0) sb.append(sep);
            sb.append("UDP 47999");
        }
        if ((portFlags & MoonBridge.ML_PORT_FLAG_UDP_48000) != 0) {
            if (sb.length() > 0) sb.append(sep);
            sb.append("UDP 48000");
        }
        return sb.length() > 0 ? sb.toString() : ("0x" + Integer.toHexString(portFlags));
    }
}