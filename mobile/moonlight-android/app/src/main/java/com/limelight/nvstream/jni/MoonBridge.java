package com.limelight.nvstream.jni;

import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.nvstream.NvConnectionListener;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;

import java.nio.ByteBuffer;

public class MoonBridge {
    /* See documentation in Limelight.h for information about these functions and constants */

    public static final AudioConfiguration AUDIO_CONFIGURATION_STEREO = new AudioConfiguration(2, 0x3);
    public static final AudioConfiguration AUDIO_CONFIGURATION_51_SURROUND = new AudioConfiguration(6, 0x3F);
    public static final AudioConfiguration AUDIO_CONFIGURATION_71_SURROUND = new AudioConfiguration(8, 0x63F);

    public static final int VIDEO_FORMAT_H264 = 0x0001;
    public static final int VIDEO_FORMAT_H265 = 0x0100;
    public static final int VIDEO_FORMAT_H265_MAIN10 = 0x0200;
    public static final int VIDEO_FORMAT_AV1_MAIN8 = 0x1000;
    public static final int VIDEO_FORMAT_AV1_MAIN10 = 0x2000;

    public static final int VIDEO_FORMAT_MASK_H264 = 0x000F;
    public static final int VIDEO_FORMAT_MASK_H265 = 0x0F00;
    public static final int VIDEO_FORMAT_MASK_AV1 = 0xF000;
    public static final int VIDEO_FORMAT_MASK_10BIT = 0xAA00;

    public static final int BUFFER_TYPE_PICDATA = 0;
    public static final int BUFFER_TYPE_SPS = 1;
    public static final int BUFFER_TYPE_PPS = 2;
    public static final int BUFFER_TYPE_VPS = 3;

    public static final int FRAME_TYPE_PFRAME = 0;
    public static final int FRAME_TYPE_IDR = 1;

    public static final int COLORSPACE_REC_601 = 0;
    public static final int COLORSPACE_REC_709 = 1;
    public static final int COLORSPACE_REC_2020 = 2;

    public static final int COLOR_RANGE_LIMITED = 0;
    public static final int COLOR_RANGE_FULL = 1;

    public static final int CAPABILITY_DIRECT_SUBMIT = 1;
    public static final int CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC = 2;
    public static final int CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC = 4;
    public static final int CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1 = 0x40;

    public static final int DR_OK = 0;
    public static final int DR_NEED_IDR = -1;

    public static final int CONN_STATUS_OKAY = 0;
    public static final int CONN_STATUS_POOR = 1;

    public static final int ML_ERROR_GRACEFUL_TERMINATION = 0;
    public static final int ML_ERROR_NO_VIDEO_TRAFFIC = -100;
    public static final int ML_ERROR_NO_VIDEO_FRAME = -101;
    public static final int ML_ERROR_UNEXPECTED_EARLY_TERMINATION = -102;
    public static final int ML_ERROR_PROTECTED_CONTENT = -103;
    public static final int ML_ERROR_FRAME_CONVERSION = -104;

    public static final int ML_PORT_INDEX_TCP_47984 = 0;
    public static final int ML_PORT_INDEX_TCP_47989 = 1;
    public static final int ML_PORT_INDEX_TCP_48010 = 2;
    public static final int ML_PORT_INDEX_UDP_47998 = 8;
    public static final int ML_PORT_INDEX_UDP_47999 = 9;
    public static final int ML_PORT_INDEX_UDP_48000 = 10;
    public static final int ML_PORT_INDEX_UDP_48010 = 11;

    public static final int ML_PORT_FLAG_ALL = 0xFFFFFFFF;
    public static final int ML_PORT_FLAG_TCP_47984 = 0x0001;
    public static final int ML_PORT_FLAG_TCP_47989 = 0x0002;
    public static final int ML_PORT_FLAG_TCP_48010 = 0x0004;
    public static final int ML_PORT_FLAG_UDP_47998 = 0x0100;
    public static final int ML_PORT_FLAG_UDP_47999 = 0x0200;
    public static final int ML_PORT_FLAG_UDP_48000 = 0x0400;
    public static final int ML_PORT_FLAG_UDP_48010 = 0x0800;

    public static final int ML_TEST_RESULT_INCONCLUSIVE = 0xFFFFFFFF;

    public static final byte SS_KBE_FLAG_NON_NORMALIZED = 0x01;
    public static final byte SS_KBE_FLAG_EXTENDED = 0x02;

    public static final int LI_ERR_UNSUPPORTED = -5501;

    public static final byte LI_TOUCH_EVENT_HOVER       = 0x00;
    public static final byte LI_TOUCH_EVENT_DOWN        = 0x01;
    public static final byte LI_TOUCH_EVENT_UP          = 0x02;
    public static final byte LI_TOUCH_EVENT_MOVE        = 0x03;
    public static final byte LI_TOUCH_EVENT_CANCEL      = 0x04;
    public static final byte LI_TOUCH_EVENT_BUTTON_ONLY = 0x05;
    public static final byte LI_TOUCH_EVENT_HOVER_LEAVE = 0x06;
    public static final byte LI_TOUCH_EVENT_CANCEL_ALL  = 0x07;

    public static final byte LI_TOOL_TYPE_UNKNOWN = 0x00;
    public static final byte LI_TOOL_TYPE_PEN = 0x01;
    public static final byte LI_TOOL_TYPE_ERASER = 0x02;

    public static final byte LI_PEN_BUTTON_PRIMARY = 0x01;
    public static final byte LI_PEN_BUTTON_SECONDARY = 0x02;
    public static final byte LI_PEN_BUTTON_TERTIARY = 0x04;

    public static final byte LI_TILT_UNKNOWN = (byte)0xFF;
    public static final short LI_ROT_UNKNOWN = (short)0xFFFF;

    public static final byte LI_CTYPE_UNKNOWN  = 0x00;
    public static final byte LI_CTYPE_XBOX     = 0x01;
    public static final byte LI_CTYPE_PS       = 0x02;
    public static final byte LI_CTYPE_NINTENDO = 0x03;

    public static final short LI_CCAP_ANALOG_TRIGGERS = 0x01;
    public static final short LI_CCAP_RUMBLE          = 0x02;
    public static final short LI_CCAP_TRIGGER_RUMBLE  = 0x04;
    public static final short LI_CCAP_TOUCHPAD        = 0x08;
    public static final short LI_CCAP_ACCEL           = 0x10;
    public static final short LI_CCAP_GYRO            = 0x20;
    public static final short LI_CCAP_BATTERY_STATE   = 0x40;
    public static final short LI_CCAP_RGB_LED         = 0x80;

    public static final byte LI_MOTION_TYPE_ACCEL = 0x01;
    public static final byte LI_MOTION_TYPE_GYRO  = 0x02;

    public static final byte LI_BATTERY_STATE_UNKNOWN      = 0x00;
    public static final byte LI_BATTERY_STATE_NOT_PRESENT  = 0x01;
    public static final byte LI_BATTERY_STATE_DISCHARGING  = 0x02;
    public static final byte LI_BATTERY_STATE_CHARGING     = 0x03;
    public static final byte LI_BATTERY_STATE_NOT_CHARGING = 0x04;
    public static final byte LI_BATTERY_STATE_FULL         = 0x05;

    public static final byte LI_BATTERY_PERCENTAGE_UNKNOWN = (byte)0xFF;

    public static final long UTF8_PASTE_BACKOFF_MS = 8L;
    public static final int MAX_ORDERED_CAUSAL_EVENTS = OrderedKeyTextQueue.MAX_ORDERED_CAUSAL_EVENTS;
    public static final int KEY_UP_EMERGENCY_SLACK = OrderedKeyTextQueue.KEY_UP_EMERGENCY_SLACK;
    public static final int MAX_ORDERED_UTF8_BACKLOG_BYTES = OrderedKeyTextQueue.MAX_ORDERED_UTF8_BACKLOG_BYTES;

    private static volatile AudioRenderer audioRenderer;
    private static volatile VideoDecoderRenderer videoRenderer;
    private static volatile NvConnectionListener connectionListener;

    static {
        System.loadLibrary("moonlight-core");
        init();
    }

    public static int CAPABILITY_SLICES_PER_FRAME(byte slices) {
        return slices << 24;
    }

    public static class AudioConfiguration {
        public final int channelCount;
        public final int channelMask;

        public AudioConfiguration(int channelCount, int channelMask) {
            this.channelCount = channelCount;
            this.channelMask = channelMask;
        }

        private AudioConfiguration(int audioConfiguration) {
            if ((audioConfiguration & 0xFF) != 0xCA) {
                throw new IllegalArgumentException("Audio configuration has invalid magic byte!");
            }
            this.channelCount = (audioConfiguration >> 8) & 0xFF;
            this.channelMask = (audioConfiguration >> 16) & 0xFFFF;
        }

        public int getSurroundAudioInfo() {
            return channelMask << 16 | channelCount;
        }

        @Override
        public boolean equals(Object obj) {
            if (obj instanceof AudioConfiguration) {
                AudioConfiguration that = (AudioConfiguration) obj;
                return this.toInt() == that.toInt();
            }
            return false;
        }

        @Override
        public int hashCode() {
            return toInt();
        }

        public int toInt() {
            return ((channelMask) << 16) | (channelCount << 8) | 0xCA;
        }
    }

    private static void logCallbackFailure(LogSubsystem subsystem, String callbackName, Throwable t) {
        LimeLog.errorRateLimited("jni_cb:" + callbackName, subsystem, "JNI_CALLBACK_EXCEPTION",
                "Exception in MoonBridge." + callbackName, t);
    }

    public static int bridgeDrSetup(int videoFormat, int width, int height, int redrawRate) {
        try {
            VideoDecoderRenderer renderer = videoRenderer;
            return renderer != null ? renderer.setup(videoFormat, width, height, redrawRate) : -1;
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.VIDEO, "bridgeDrSetup", t);
            return -1;
        }
    }

    public static void bridgeDrStart() {
        try {
            VideoDecoderRenderer renderer = videoRenderer;
            if (renderer != null) renderer.start();
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.VIDEO, "bridgeDrStart", t);
        }
    }

    public static void bridgeDrStop() {
        try {
            VideoDecoderRenderer renderer = videoRenderer;
            if (renderer != null) renderer.stop();
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.VIDEO, "bridgeDrStop", t);
        }
    }

    public static void bridgeDrCleanup() {
        try {
            VideoDecoderRenderer renderer = videoRenderer;
            if (renderer != null) renderer.cleanup();
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.VIDEO, "bridgeDrCleanup", t);
        }
    }

    public static int bridgeDrSubmitDecodeUnit(byte[] decodeUnitData, int decodeUnitLength, int decodeUnitType,
                                               int frameNumber, int frameType, char frameHostProcessingLatency,
                                               long receiveTimeMs, long enqueueTimeMs) {
        try {
            VideoDecoderRenderer renderer = videoRenderer;
            if (renderer != null) {
                return renderer.submitDecodeUnit(decodeUnitData, decodeUnitLength,
                        decodeUnitType, frameNumber, frameType, frameHostProcessingLatency, receiveTimeMs, enqueueTimeMs);
            }
            return DR_OK;
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.VIDEO, "bridgeDrSubmitDecodeUnit", t);
            return DR_NEED_IDR;
        }
    }

    public static int bridgeArInit(int audioConfiguration, int sampleRate, int samplesPerFrame, java.nio.ByteBuffer directPcmBuffer) {
        try {
            AudioRenderer renderer = audioRenderer;
            return renderer != null
                    ? renderer.setup(new AudioConfiguration(audioConfiguration), sampleRate, samplesPerFrame, directPcmBuffer)
                    : -1;
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.AUDIO, "bridgeArInit", t);
            return -1;
        }
    }

    public static void bridgeArStart() {
        try {
            AudioRenderer renderer = audioRenderer;
            if (renderer != null) renderer.start();
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.AUDIO, "bridgeArStart", t);
        }
    }

    public static void bridgeArStop() {
        try {
            AudioRenderer renderer = audioRenderer;
            if (renderer != null) renderer.stop();
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.AUDIO, "bridgeArStop", t);
        }
    }

    public static void bridgeArCleanup() {
        try {
            AudioRenderer renderer = audioRenderer;
            if (renderer != null) renderer.cleanup();
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.AUDIO, "bridgeArCleanup", t);
        }
    }

    public static void bridgeArPlaySample(int bytesDecoded, int pendingAudioDurationMs) {
        try {
            AudioRenderer renderer = audioRenderer;
            if (renderer != null) renderer.playDecodedAudio(bytesDecoded, pendingAudioDurationMs);
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.AUDIO, "bridgeArPlaySample", t);
        }
    }

    public static void bridgeClStageStarting(int stage) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.stageStarting(getStageName(stage));
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.NVSTREAM, "bridgeClStageStarting", t);
        }
    }

    public static void bridgeClStageComplete(int stage) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.stageComplete(getStageName(stage));
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.NVSTREAM, "bridgeClStageComplete", t);
        }
    }

    public static void bridgeClStageFailed(int stage, int errorCode) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.stageFailed(getStageName(stage), getPortFlagsFromStage(stage), errorCode);
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.NVSTREAM, "bridgeClStageFailed", t);
        }
    }

    public static void bridgeClConnectionStarted() {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.connectionStarted();
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.NVSTREAM, "bridgeClConnectionStarted", t);
        }
    }

    public static void bridgeClConnectionTerminated(int errorCode) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.connectionTerminated(errorCode);
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.NVSTREAM, "bridgeClConnectionTerminated", t);
        }
    }

    public static void bridgeClRumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.rumble(controllerNumber, lowFreqMotor, highFreqMotor);
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.INPUT, "bridgeClRumble", t);
        }
    }

    public static void bridgeClConnectionStatusUpdate(int connectionStatus) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.connectionStatusUpdate(connectionStatus);
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.NVSTREAM, "bridgeClConnectionStatusUpdate", t);
        }
    }

    public static void bridgeClSetHdrMode(boolean enabled, byte[] hdrMetadata) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.setHdrMode(enabled, hdrMetadata);
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.VIDEO, "bridgeClSetHdrMode", t);
        }
    }

    public static void bridgeClRumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.rumbleTriggers(controllerNumber, leftTrigger, rightTrigger);
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.INPUT, "bridgeClRumbleTriggers", t);
        }
    }

    public static void bridgeClSetMotionEventState(short controllerNumber, byte eventType, short sampleRateHz) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.setMotionEventState(controllerNumber, eventType, sampleRateHz);
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.INPUT, "bridgeClSetMotionEventState", t);
        }
    }

    public static void bridgeClSetControllerLED(short controllerNumber, byte r, byte g, byte b) {
        try {
            NvConnectionListener listener = connectionListener;
            if (listener != null) listener.setControllerLED(controllerNumber, r, g, b);
        } catch (Throwable t) {
            logCallbackFailure(LogSubsystem.INPUT, "bridgeClSetControllerLED", t);
        }
    }

    public static void setupBridge(VideoDecoderRenderer videoRenderer, AudioRenderer audioRenderer, NvConnectionListener connectionListener) {
        resetInputBackoffForSession();
        MoonBridge.videoRenderer = videoRenderer;
        MoonBridge.audioRenderer = audioRenderer;
        MoonBridge.connectionListener = connectionListener;
    }

    public static void cleanupBridge() {
        shutdownInputBackoffAndAwaitInFlight();
        MoonBridge.videoRenderer = null;
        MoonBridge.audioRenderer = null;
        MoonBridge.connectionListener = null;
    }

    public static void resetInputBackoffForSession() {
        OrderedKeyTextQueue.resetForSession();
    }

    public static void clearPendingUtf8Backoff() {
        OrderedKeyTextQueue.clearPending();
    }

    public static void shutdownInputBackoffAndAwaitInFlight() {
        OrderedKeyTextQueue.shutdownAndAwaitInFlight();
    }

    public static boolean isAcceptingInputForTest() {
        return OrderedKeyTextQueue.isAcceptingInput();
    }

    public static int getInFlightInputJniCountForTest() {
        return OrderedKeyTextQueue.getInFlightJniCount();
    }

    public static int getPendingCausalQueueSizeForTest() {
        return OrderedKeyTextQueue.getPendingQueueSize();
    }

    public static long getDroppedKeyDownCountForTest() {
        return OrderedKeyTextQueue.getDroppedKeyDownCount();
    }

    public static long getDroppedUtf8BytesCountForTest() {
        return OrderedKeyTextQueue.getDroppedUtf8BytesCount();
    }

    public static void setPostDrainKeySyncCallback(Runnable callback) {
        OrderedKeyTextQueue.setPostDrainKeySyncCallback(callback);
    }

    public static long getSuppressedOrphanKeyUpCountForTest() {
        return OrderedKeyTextQueue.getSuppressedOrphanKeyUpCount();
    }

    public static long getTriggeredPostDrainKeySyncCountForTest() {
        return OrderedKeyTextQueue.getTriggeredPostDrainKeySyncCount();
    }

    public static boolean awaitPendingUtf8DrainForTest(long timeoutMs) throws InterruptedException {
        return OrderedKeyTextQueue.awaitDrainForTest(timeoutMs);
    }

    public static int startConnection(String address, String appVersion, String gfeVersion,
                                      String rtspSessionUrl, int serverCodecModeSupport,
                                      int width, int height, int fps,
                                      int bitrate, int packetSize, int streamingRemotely,
                                      int audioConfiguration, int supportedVideoFormats,
                                      int clientRefreshRateX100,
                                      byte[] riAesKey, byte[] riAesIv,
                                      int videoCapabilities,
                                      int colorSpace, int colorRange) {
        resetInputBackoffForSession();
        return startConnectionNative(address, appVersion, gfeVersion, rtspSessionUrl,
                serverCodecModeSupport, width, height, fps, bitrate, packetSize,
                streamingRemotely, audioConfiguration, supportedVideoFormats,
                clientRefreshRateX100, riAesKey, riAesIv, videoCapabilities,
                colorSpace, colorRange);
    }

    public static native int startConnectionNative(String address, String appVersion, String gfeVersion,
                                                   String rtspSessionUrl, int serverCodecModeSupport,
                                                   int width, int height, int fps,
                                                   int bitrate, int packetSize, int streamingRemotely,
                                                   int audioConfiguration, int supportedVideoFormats,
                                                   int clientRefreshRateX100,
                                                   byte[] riAesKey, byte[] riAesIv,
                                                   int videoCapabilities,
                                                   int colorSpace, int colorRange);

    public static void stopConnection() {
        shutdownInputBackoffAndAwaitInFlight();
        stopConnectionNative();
    }

    public static native void stopConnectionNative();

    public static native void interruptConnection();

    public static void sendExecServerCmd(int cmdId) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return;
        try { sendExecServerCmdNative(cmdId); } finally { OrderedKeyTextQueue.exitDirectInputJni(); }
    }

    public static native void sendExecServerCmdNative(int cmdId);

    public static void sendMouseMove(short deltaX, short deltaY) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return;
        try { sendMouseMoveNative(deltaX, deltaY); } finally { OrderedKeyTextQueue.exitDirectInputJni(); }
    }

    public static native void sendMouseMoveNative(short deltaX, short deltaY);

    public static void sendMousePosition(short x, short y, short referenceWidth, short referenceHeight) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return;
        try {
            sendMousePositionNative(x, y, referenceWidth, referenceHeight);
        } finally {
            OrderedKeyTextQueue.exitDirectInputJni();
        }
    }

    public static native void sendMousePositionNative(short x, short y, short referenceWidth, short referenceHeight);

    public static void sendMouseMoveAsMousePosition(short deltaX, short deltaY, short referenceWidth, short referenceHeight) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return;
        try {
            sendMouseMoveAsMousePositionNative(deltaX, deltaY, referenceWidth, referenceHeight);
        } finally {
            OrderedKeyTextQueue.exitDirectInputJni();
        }
    }

    public static native void sendMouseMoveAsMousePositionNative(short deltaX, short deltaY, short referenceWidth, short referenceHeight);

    public static void sendMouseButton(byte buttonEvent, byte mouseButton) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return;
        try { sendMouseButtonNative(buttonEvent, mouseButton); } finally { OrderedKeyTextQueue.exitDirectInputJni(); }
    }

    public static native void sendMouseButtonNative(byte buttonEvent, byte mouseButton);

    public static void sendMultiControllerInput(short controllerNumber,
                                    short activeGamepadMask, int buttonFlags,
                                    byte leftTrigger, byte rightTrigger,
                                    short leftStickX, short leftStickY,
                                    short rightStickX, short rightStickY) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return;
        try {
            sendMultiControllerInputNative(controllerNumber, activeGamepadMask, buttonFlags,
                    leftTrigger, rightTrigger, leftStickX, leftStickY, rightStickX, rightStickY);
        } finally {
            OrderedKeyTextQueue.exitDirectInputJni();
        }
    }

    public static native void sendMultiControllerInputNative(short controllerNumber,
                                    short activeGamepadMask, int buttonFlags,
                                    byte leftTrigger, byte rightTrigger,
                                    short leftStickX, short leftStickY,
                                    short rightStickX, short rightStickY);

    public static int sendTouchEvent(byte eventType, int pointerId, float x, float y, float pressure,
                                     float contactAreaMajor, float contactAreaMinor, short rotation) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return -2;
        try {
            return sendTouchEventNative(eventType, pointerId, x, y, pressure,
                    contactAreaMajor, contactAreaMinor, rotation);
        } finally {
            OrderedKeyTextQueue.exitDirectInputJni();
        }
    }

    public static native int sendTouchEventNative(byte eventType, int pointerId, float x, float y, float pressure,
                                                  float contactAreaMajor, float contactAreaMinor, short rotation);

    public static int sendPenEvent(byte eventType, byte toolType, byte penButtons, float x, float y,
                                   float pressure, float contactAreaMajor, float contactAreaMinor,
                                   short rotation, byte tilt) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return -2;
        try {
            return sendPenEventNative(eventType, toolType, penButtons, x, y, pressure,
                    contactAreaMajor, contactAreaMinor, rotation, tilt);
        } finally {
            OrderedKeyTextQueue.exitDirectInputJni();
        }
    }

    public static native int sendPenEventNative(byte eventType, byte toolType, byte penButtons, float x, float y,
                                                float pressure, float contactAreaMajor, float contactAreaMinor,
                                                short rotation, byte tilt);

    public static int sendControllerArrivalEvent(byte controllerNumber, short activeGamepadMask, byte type, int supportedButtonFlags, short capabilities) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return -2;
        try {
            return sendControllerArrivalEventNative(controllerNumber, activeGamepadMask, type, supportedButtonFlags, capabilities);
        } finally {
            OrderedKeyTextQueue.exitDirectInputJni();
        }
    }

    public static native int sendControllerArrivalEventNative(byte controllerNumber, short activeGamepadMask, byte type, int supportedButtonFlags, short capabilities);

    public static int sendControllerTouchEvent(byte controllerNumber, byte eventType, int pointerId, float x, float y, float pressure) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return -2;
        try {
            return sendControllerTouchEventNative(controllerNumber, eventType, pointerId, x, y, pressure);
        } finally {
            OrderedKeyTextQueue.exitDirectInputJni();
        }
    }

    public static native int sendControllerTouchEventNative(byte controllerNumber, byte eventType, int pointerId, float x, float y, float pressure);

    public static int sendControllerMotionEvent(byte controllerNumber, byte motionType, float x, float y, float z) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return -2;
        try {
            return sendControllerMotionEventNative(controllerNumber, motionType, x, y, z);
        } finally {
            OrderedKeyTextQueue.exitDirectInputJni();
        }
    }

    public static native int sendControllerMotionEventNative(byte controllerNumber, byte motionType, float x, float y, float z);

    public static int sendControllerBatteryEvent(byte controllerNumber, byte batteryState, byte batteryPercentage) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return -2;
        try {
            return sendControllerBatteryEventNative(controllerNumber, batteryState, batteryPercentage);
        } finally {
            OrderedKeyTextQueue.exitDirectInputJni();
        }
    }

    public static native int sendControllerBatteryEventNative(byte controllerNumber, byte batteryState, byte batteryPercentage);

    public static void sendKeyboardInput(short keyMap, byte keyDirection, byte modifier, byte flags) {
        OrderedKeyTextQueue.dispatchKeyboard(keyMap, keyDirection, modifier, flags);
    }

    public static native int sendKeyboardInputNative(short keyMap, byte keyDirection, byte modifier, byte flags);

    public static void sendMouseHighResScroll(short scrollAmount) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return;
        try { sendMouseHighResScrollNative(scrollAmount); } finally { OrderedKeyTextQueue.exitDirectInputJni(); }
    }

    public static native void sendMouseHighResScrollNative(short scrollAmount);

    public static void sendMouseHighResHScroll(short scrollAmount) {
        if (!OrderedKeyTextQueue.tryEnterDirectInputJni()) return;
        try { sendMouseHighResHScrollNative(scrollAmount); } finally { OrderedKeyTextQueue.exitDirectInputJni(); }
    }

    public static native void sendMouseHighResHScrollNative(short scrollAmount);

    public static void sendUtf8Text(String text) {
        if (text == null || text.isEmpty()) {
            return;
        }
        byte[] utf8 = com.limelight.binding.input.ImeCommitRouter.encodeCleanUtf8(text);
        if (utf8.length > 0) {
            sendUtf8Bytes(utf8, 0, utf8.length);
        }
    }

    public static void sendUtf8Bytes(byte[] utf8, int offset, int length) {
        OrderedKeyTextQueue.dispatchUtf8Bytes(utf8, offset, length);
    }

    public static native int sendUtf8BytesNative(byte[] utf8, int offset, int length);

    public static native String getStageName(int stage);

    public static native String findExternalAddressIP4(String stunHostName, int stunPort);

    public static native int getPendingAudioDuration();

    public static native void requestIdrFrame();

    public static native void setAudioMutedNative(boolean muted);

    public static native void flushPendingAudioNative();

    public static native long vspOpusDecoderCreate(int sampleRate, int channels);

    public static native int vspOpusDecode(
            long decoderHandle, byte[] opusData, int opusLen,
            ByteBuffer pcmDirectOut, int maxSamplesPerChannel);

    public static native void vspOpusDecoderReset(long decoderHandle);

    public static native void vspOpusDecoderDestroy(long decoderHandle);

    public static native int getPendingVideoFrames();

    public static native int testClientConnectivity(String testServerHostName, int referencePort, int testFlags);

    public static native int getPortFlagsFromStage(int stage);

    public static native int getPortFlagsFromTerminationErrorCode(int errorCode);

    public static native String stringifyPortFlags(int portFlags, String separator);

    public static native long getEstimatedRttInfo();

    public static native String getLaunchUrlQueryParameters();

    public static native byte guessControllerType(int vendorId, int productId);

    public static native boolean guessControllerHasPaddles(int vendorId, int productId);

    public static native boolean guessControllerHasShareButton(int vendorId, int productId);

    public static native void init();
}
