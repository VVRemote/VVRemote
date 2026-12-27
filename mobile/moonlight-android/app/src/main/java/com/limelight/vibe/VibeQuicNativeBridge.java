package com.limelight.vibe;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.easytier.jni.EasyTierJNI;
import com.limelight.LimeLog;

/**
 * JNI bridge to the Rust {@code vibe-quic-core} VSP/1 v1.2 single-port QUIC engine compiled into
 * {@code libeasytier_android_jni.so} (16 KiB ELF {@code PT_LOAD}-aligned). Enforces fail-closed
 * Ed25519 mTLS / anti-self-loopback sentinels ({@code -403L} / {@code -409L}), mid-stream privacy
 * curtain &amp; persistent privacy screen controls, opaque 64-bit {@code networkHandle} handover,
 * {@code 0xE0/0xE1} scancode packing, and saturating {@code u16} decode telemetry.
 */
public final class VibeQuicNativeBridge {

    public static final String PROP_HOST_JNI_PATH = EasyTierJNI.PROP_HOST_JNI_PATH;

    public static final int RECONFIGURE_REASON_ROTATION_RESIZE = VibeProtocolConstants.RECONFIGURE_REASON_ROTATION_RESIZE;
    public static final int RECONFIGURE_REASON_REFRESH_RATE_SWITCH = VibeProtocolConstants.RECONFIGURE_REASON_REFRESH_RATE_SWITCH;
    public static final int RECONFIGURE_REASON_USER_BITRATE = VibeProtocolConstants.RECONFIGURE_REASON_USER_BITRATE;
    public static final int RECONFIGURE_REASON_HDR_TOGGLE = VibeProtocolConstants.RECONFIGURE_REASON_HDR_TOGGLE;
    public static final int RECONFIGURE_REASON_CHROMA_CODING_MODE = VibeProtocolConstants.RECONFIGURE_REASON_CHROMA_CODING_MODE;

    public static final int RECONFIG_TIER_PARAM_ONLY_PFRAME = VibeProtocolConstants.RECONFIG_TIER_PARAM_ONLY_PFRAME;
    public static final int RECONFIG_TIER_ADAPTIVE_CSD_IDR = VibeProtocolConstants.RECONFIG_TIER_ADAPTIVE_CSD_IDR;
    public static final int RECONFIG_TIER_SURFACE_CODEC_REINIT = VibeProtocolConstants.RECONFIG_TIER_SURFACE_CODEC_REINIT;

    public static final int POINTER_MODE_CUMULATIVE_REL = VibeProtocolConstants.POINTER_MODE_CUMULATIVE_REL;
    public static final int POINTER_MODE_ABSOLUTE = VibeProtocolConstants.POINTER_MODE_ABSOLUTE;
    public static final int POINTER_MODE_ABSOLUTE_NORM = VibeProtocolConstants.POINTER_MODE_ABSOLUTE_NORM;
    public static final int POINTER_HAS_WHEEL_RX_RY = VibeProtocolConstants.POINTER_HAS_WHEEL_RX_RY;

    public static final int VIDEO_FLAG_KEYFRAME = VibeProtocolConstants.VIDEO_FLAG_KEYFRAME;
    public static final int VIDEO_FLAG_END_OF_FRAME = VibeProtocolConstants.VIDEO_FLAG_END_OF_FRAME;
    public static final int VIDEO_FLAG_PARITY_SHARD = VibeProtocolConstants.VIDEO_FLAG_PARITY_SHARD;
    public static final int VIDEO_FLAG_LTR_MARK = VibeProtocolConstants.VIDEO_FLAG_LTR_MARK;
    public static final int VIDEO_FLAG_LTR_REPAIR = VibeProtocolConstants.VIDEO_FLAG_LTR_REPAIR;
    public static final int VIDEO_FLAG_INTRA_REFRESH = VibeProtocolConstants.VIDEO_FLAG_INTRA_REFRESH;
    public static final int VIDEO_FLAG_HAS_SIDEBAND_EXT = VibeProtocolConstants.VIDEO_FLAG_HAS_SIDEBAND_EXT;
    public static final int VIDEO_FLAG_DESKTOP_IDLE_WAKE = VibeProtocolConstants.VIDEO_FLAG_DESKTOP_IDLE_WAKE;

    public static final int MIC_FLAG_CLIENT_HW_AEC_ACTIVE = VibeProtocolConstants.MIC_FLAG_CLIENT_HW_AEC_ACTIVE;
    public static final int MIC_FLAG_VAD_SPEECH = VibeProtocolConstants.MIC_FLAG_VAD_SPEECH;
    public static final int MIC_FLAG_OPUS_INBAND_FEC = VibeProtocolConstants.MIC_FLAG_OPUS_INBAND_FEC;
    public static final int MIC_FLAG_STEREO = VibeProtocolConstants.MIC_FLAG_STEREO;
    public static final int MIC_FLAG_CODEC_G711_VM = VibeProtocolConstants.MIC_FLAG_CODEC_G711_VM;

    public static final int TOUCH_BATCH_HEADER_BYTES = VibeProtocolConstants.TOUCH_BATCH_HEADER_BYTES;
    public static final int TOUCH_CONTACT_STRIDE_BYTES = VibeProtocolConstants.TOUCH_CONTACT_BYTES;
    public static final int MAX_U16_DECODE_TIME_US = VibeProtocolConstants.MAX_U16_DECODE_TIME_US;
    public static final int VIDEO_PULL_META_LEN = 4;
    public static final int VIDEO_META_IDX_TRACK_ID = 0;
    public static final int VIDEO_META_IDX_FRAME_ID = 1;
    public static final int VIDEO_META_IDX_FLAGS = 2;
    public static final int VIDEO_META_IDX_LTR_SLOT = 3;
    public static final int VIDEO_META_IDX_REQUIRED_BYTES = 0;
    public static final int VIBE_ERR_EINVAL = VibeProtocolConstants.VIBE_ERR_EINVAL;
    public static final int VIBE_ERR_ENOSPC = VibeProtocolConstants.VIBE_ERR_ENOSPC;
    public static final int DEFAULT_ADAPTIVE_VIDEO_FRAME_BYTES = 256 * 1024;
    public static final int MAX_ADAPTIVE_VIDEO_FRAME_BYTES = 16 * 1024 * 1024;
    public static final int ERR_SYMBOL_UNAVAILABLE = VibeProtocolConstants.ERR_SYMBOL_UNAVAILABLE;
    public static final long CONNECT_ERR_SECURITY_PIN_REJECTED = VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED;
    public static final long CONNECT_ERR_SELF_LOOPBACK = VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK;
    public static final long NETWORK_HINT_CELLULAR_OR_METERED = VibeProtocolConstants.NETWORK_HINT_CELLULAR_OR_METERED;
    public static final int NOTICE_SET_PRIVACY_CURTAIN = VibeProtocolConstants.NOTICE_SET_PRIVACY_CURTAIN;
    public static final int KEY_EDGE_VK_MASK = VibeProtocolConstants.KEY_EDGE_VK_MASK;
    public static final int KEY_EDGE_EXTENDED_E0 = VibeProtocolConstants.KEY_EDGE_EXTENDED_E0;
    public static final int KEY_EDGE_PAUSE_E1 = VibeProtocolConstants.KEY_EDGE_PAUSE_E1;
    public static final int LEGACY_MOONLIGHT_KEY_PREFIX = VibeProtocolConstants.LEGACY_MOONLIGHT_KEY_PREFIX;
    public static final int KEY_EDGE_CLEAN_HIGH_MASK = VibeProtocolConstants.KEY_EDGE_CLEAN_HIGH_MASK;
    public static final int KEY_EDGE_PS2_EXTENDED_E0 = VibeProtocolConstants.KEY_EDGE_PS2_EXTENDED_E0;
    public static final int KEY_EDGE_PS2_PAUSE_E1 = VibeProtocolConstants.KEY_EDGE_PS2_PAUSE_E1;

    public interface TouchFrameInterceptor {
        int onSendTouchFrame(long clientHandle, int trackId, int frameSeq,
                long clientTsUs, int contactCount, @NonNull byte[] packedBatch16Plus48N);
    }

    public interface PointerKeyWheelInterceptor {
        int onSendPointerKeyAndWheel(long clientHandle, int trackId, int seq, int xOrDx, int yOrDy,
                int pointerModeFlags, int wheelV120, int wheelH120, int buttonFlags,
                boolean hasEdge, boolean edgeIsDown, int edgeGen, int edgeVkCode);
    }

    public interface PopVideoFrameInterceptor {
        int onPopVideoFrame(long clientHandle, @NonNull byte[] outPayloadBuf, @NonNull int[] outMeta4);
    }

    public interface UplinkMicInterceptor {
        int onSendUplinkMic(long clientHandle, int micSeq, int micFlags,
                int renderRefAudioSeq, int acousticEchoDelayUs, @NonNull byte[] payloadBytes);
    }

    public interface MicUplinkActiveInterceptor { boolean isMicUplinkActive(long clientHandle); }

    public interface KeyAllUpSyncInterceptor { int onSendKeyAllUpSync(long clientHandle, int trackId, int syncSeq); }
    public interface E2eDiagnosticPollInterceptor {
        @Nullable String onPollE2eDiagnostic(long clientHandle, int clampedDecodeQueueUs, int clampedDecodeDurUs, int targetFrameBudgetUs);
    }
    public interface HostPrivacyCurtainInterceptor { int onSetHostPrivacyCurtain(long clientHandle, boolean enabled); }
    public interface HostPrivacyScreenInterceptor { int onSetHostPrivacyScreen(long clientHandle, boolean enabled, boolean restoreCurtain); }
    public interface HostAudioOutputModeInterceptor { int onSetHostAudioOutputMode(long clientHandle, int mode); }
    public interface DirectStunProbeInterceptor { int onProbeDirectStunEndpoint(@NonNull String targetEndpoint, int physicalIfIndex, int timeoutMs); }
    public interface HostEndpointIdentityInterceptor { @Nullable String onProbeHostEndpointIdentity(@NonNull String targetEndpoint, int physicalIfIndex, int timeoutMs); }
    public interface CloseSessionInterceptor { void onCloseSession(long clientHandle); }
    public interface DropSessionAbruptInterceptor { void onDropSessionAbrupt(long clientHandle); }

    /** Grow-on-demand access-unit pull buffer bounded at {@value #MAX_ADAPTIVE_VIDEO_FRAME_BYTES} B. */
    public static final class AdaptiveVideoFrameBuffer {
        @NonNull
        private byte[] buffer;

        public AdaptiveVideoFrameBuffer() { this(DEFAULT_ADAPTIVE_VIDEO_FRAME_BYTES); }

        public AdaptiveVideoFrameBuffer(int initialCapacityBytes) {
            int cap = Math.max(1024, Math.min(MAX_ADAPTIVE_VIDEO_FRAME_BYTES, initialCapacityBytes));
            this.buffer = new byte[cap];
        }

        @NonNull public byte[] data() { return buffer; }
        public int capacity() { return buffer.length; }

        boolean expandToFit(int requiredBytes) {
            if (requiredBytes <= 0 || requiredBytes > MAX_ADAPTIVE_VIDEO_FRAME_BYTES) return false;
            if (requiredBytes > buffer.length) buffer = new byte[requiredBytes];
            return true;
        }
    }

    private static final Object LOAD_LOCK = new Object();
    private static volatile boolean sLoadAttempted = false;
    private static volatile boolean sNativeAvailable = false;
    private static volatile boolean sForceUnavailableForTest = false;
    private static volatile String sLastLoadError = null;
    @Nullable private static volatile TouchFrameInterceptor sTouchFrameInterceptorForTest = null;
    @Nullable private static volatile PointerKeyWheelInterceptor sPointerKeyWheelInterceptorForTest = null;
    @Nullable private static volatile PopVideoFrameInterceptor sPopVideoFrameInterceptorForTest = null;
    @Nullable private static volatile UplinkMicInterceptor sUplinkMicInterceptorForTest = null;
    @Nullable private static volatile MicUplinkActiveInterceptor sMicUplinkActiveInterceptorForTest = null;
    @Nullable private static volatile KeyAllUpSyncInterceptor sKeyAllUpSyncInterceptorForTest = null;
    @Nullable private static volatile E2eDiagnosticPollInterceptor sE2eDiagnosticPollInterceptorForTest = null;
    @Nullable private static volatile HostPrivacyCurtainInterceptor sHostPrivacyCurtainInterceptorForTest = null;
    @Nullable private static volatile HostPrivacyScreenInterceptor sHostPrivacyScreenInterceptorForTest = null;
    @Nullable private static volatile HostAudioOutputModeInterceptor sHostAudioOutputModeInterceptorForTest = null;
    @Nullable private static volatile DirectStunProbeInterceptor sDirectStunProbeInterceptorForTest = null;
    @Nullable private static volatile HostEndpointIdentityInterceptor sHostEndpointIdentityInterceptorForTest = null;
    @Nullable private static volatile CloseSessionInterceptor sCloseSessionInterceptorForTest = null;
    @Nullable private static volatile DropSessionAbruptInterceptor sDropSessionAbruptInterceptorForTest = null;

    static {
        ensureLoaded();
    }

    private VibeQuicNativeBridge() {
    }

    /**
     * Packs an 8-bit Windows Virtual-Key and its {@code 0xE0}/{@code 0xE1} scancode prefix flags
     * into the 16-bit {@code InputEdgeEvent.vk_code} wire representation ({@code dgram_input.rs}
     * and {@code Vibepollo/src/vsp_host_input_mapping.h}): {@code VK_PAUSE = 0x13} promotes to
     * {@code 0x0213}, and {@code VK_RSHIFT = 0xA1} (PS/2 Set-1 {@code 0x36}) strips {@code 0xE0}.
     */
    public static int packEdgeVkCode(int vkCode, boolean extendedE0) {
        boolean pauseE1 = com.limelight.utils.WindowsVkConstants.hasValidPauseE1HighBits(vkCode);
        int baseVk = vkCode & KEY_EDGE_VK_MASK;
        if (pauseE1 && baseVk == 0) baseVk = VibeProtocolConstants.VK_PAUSE;
        if (baseVk == 0) return 0;
        if (pauseE1 || baseVk == VibeProtocolConstants.VK_PAUSE) return baseVk | KEY_EDGE_PAUSE_E1;
        if (com.limelight.utils.WindowsVkConstants.neverCarriesExtendedE0(baseVk)) return baseVk;
        boolean extE0 = extendedE0 || com.limelight.utils.WindowsVkConstants.hasValidExtendedE0HighBits(vkCode);
        return extE0 ? (baseVk | KEY_EDGE_EXTENDED_E0) : baseVk;
    }

    public static void setForceNativeUnavailableForTest(boolean forceUnavailable) {
        synchronized (LOAD_LOCK) {
            sForceUnavailableForTest = forceUnavailable;
            if (forceUnavailable) sLastLoadError = "Forced unavailable by unit test hook";
        }
    }

    public static void setTouchFrameInterceptorForTest(@Nullable TouchFrameInterceptor i) { sTouchFrameInterceptorForTest = i; }
    public static void setPointerKeyWheelInterceptorForTest(@Nullable PointerKeyWheelInterceptor i) { sPointerKeyWheelInterceptorForTest = i; }
    public static void setPopVideoFrameInterceptorForTest(@Nullable PopVideoFrameInterceptor i) { sPopVideoFrameInterceptorForTest = i; }
    public static void setUplinkMicInterceptorForTest(@Nullable UplinkMicInterceptor i) { sUplinkMicInterceptorForTest = i; }
    public static void setMicUplinkActiveInterceptorForTest(@Nullable MicUplinkActiveInterceptor i) { sMicUplinkActiveInterceptorForTest = i; }
    public static void setKeyAllUpSyncInterceptorForTest(@Nullable KeyAllUpSyncInterceptor i) { sKeyAllUpSyncInterceptorForTest = i; }
    public static void setE2eDiagnosticPollInterceptorForTest(@Nullable E2eDiagnosticPollInterceptor i) { sE2eDiagnosticPollInterceptorForTest = i; }
    public static void setHostPrivacyCurtainInterceptorForTest(@Nullable HostPrivacyCurtainInterceptor i) { sHostPrivacyCurtainInterceptorForTest = i; }
    public static void setHostPrivacyScreenInterceptorForTest(@Nullable HostPrivacyScreenInterceptor i) { sHostPrivacyScreenInterceptorForTest = i; }
    public static void setHostAudioOutputModeInterceptorForTest(@Nullable HostAudioOutputModeInterceptor i) { sHostAudioOutputModeInterceptorForTest = i; }
    public static void setDirectStunProbeInterceptorForTest(@Nullable DirectStunProbeInterceptor i) { sDirectStunProbeInterceptorForTest = i; }
    public static void setHostEndpointIdentityInterceptorForTest(@Nullable HostEndpointIdentityInterceptor i) { sHostEndpointIdentityInterceptorForTest = i; }
    public static void setCloseSessionInterceptorForTest(@Nullable CloseSessionInterceptor i) { sCloseSessionInterceptorForTest = i; }
    public static void setDropSessionAbruptInterceptorForTest(@Nullable DropSessionAbruptInterceptor i) { sDropSessionAbruptInterceptorForTest = i; }
    static boolean hasDirectStunProbeInterceptorForTest() { return sDirectStunProbeInterceptorForTest != null; }

    public static boolean isTouchFrameDispatchAvailable() {
        return sTouchFrameInterceptorForTest != null
                || isNativeLoaded();
    }

    /**
     * Closes an active VSP/1 session handle ({@code vibe_client_close} &rarr; {@code NOTICE_CLIENT_TEARDOWN}),
     * honoring any registered test interceptor.
     */
    public static void closeSession(long clientHandle, boolean skipUninterceptedNative) {
        if (clientHandle <= 0L) return;
        CloseSessionInterceptor interceptor = sCloseSessionInterceptorForTest;
        if (interceptor != null) { interceptor.onCloseSession(clientHandle); return; }
        if (!skipUninterceptedNative && isNativeLoaded()) {
            nativeCloseSession(clientHandle);
        }
    }

    /** Drops a dead/stalled VSP/1 handle without sending {@code NOTICE_CLIENT_TEARDOWN} for reconnect grace. */
    public static void dropSessionAbrupt(long clientHandle, boolean skipUninterceptedNative) {
        if (clientHandle <= 0L) return;
        DropSessionAbruptInterceptor interceptor = sDropSessionAbruptInterceptorForTest;
        if (interceptor != null) { interceptor.onDropSessionAbrupt(clientHandle); return; }
        if (!skipUninterceptedNative && isNativeLoaded()) {
            nativeDropSessionAbrupt(clientHandle);
        }
    }

    public static boolean ensureLoaded() {
        if (sForceUnavailableForTest) return false;
        if (sNativeAvailable) return true;
        if (sLoadAttempted) return false;
        synchronized (LOAD_LOCK) {
            if (sForceUnavailableForTest || sNativeAvailable) return !sForceUnavailableForTest && sNativeAvailable;
            if (sLoadAttempted) return false;
            try {
                EasyTierJNI.loadEmbeddedNativeLibrary("libeasytier_android_jni_vsp_");
                sNativeAvailable = true;
                sLastLoadError = null;
            } catch (UnsatisfiedLinkError | SecurityException e) {
                sNativeAvailable = false;
                sLastLoadError = e.getClass().getSimpleName() + ": " + e.getMessage();
                LimeLog.warning("VibeQuicNativeBridge: native library unavailable in current runtime: " + e.getMessage());
            } finally {
                sLoadAttempted = true;
            }
            return sNativeAvailable;
        }
    }

    public static boolean isNativeLoaded() { return !sForceUnavailableForTest && ensureLoaded(); }

    @Nullable
    public static String getLastLoadError() {
        if (!sForceUnavailableForTest) ensureLoaded();
        return sLastLoadError;
    }

    public static int unpackRefreshTier(int packedResult) { return packedResult < 0 ? 0 : ((packedResult >>> 24) & 0x7F); }
    public static int unpackMediaEpoch(int packedResult) { return packedResult < 0 ? -1 : (packedResult & 0x00FF_FFFF); }

    public static int setHostPrivacyCurtain(long clientHandle, boolean enabled) {
        if (clientHandle <= 0L) return -1;
        HostPrivacyCurtainInterceptor interceptor = sHostPrivacyCurtainInterceptorForTest;
        if (interceptor != null) return interceptor.onSetHostPrivacyCurtain(clientHandle, enabled);
        if (!isNativeLoaded()) return ERR_SYMBOL_UNAVAILABLE;
        return nativeSetHostPrivacyCurtain(clientHandle, enabled);
    }

    public static int setHostPrivacyScreen(long clientHandle, boolean enabled, boolean restoreCurtain) {
        if (clientHandle <= 0L) return -1;
        HostPrivacyScreenInterceptor interceptor = sHostPrivacyScreenInterceptorForTest;
        if (interceptor != null) return interceptor.onSetHostPrivacyScreen(clientHandle, enabled, restoreCurtain);
        if (!isNativeLoaded()) return ERR_SYMBOL_UNAVAILABLE;
        return nativeSetHostPrivacyScreen(clientHandle, enabled, restoreCurtain);
    }

    public static int setHostAudioOutputMode(long clientHandle, int mode) {
        if (clientHandle <= 0L || mode < 0 || mode > 2) return -1;
        HostAudioOutputModeInterceptor interceptor = sHostAudioOutputModeInterceptorForTest;
        if (interceptor != null) return interceptor.onSetHostAudioOutputMode(clientHandle, mode);
        if (!isNativeLoaded()) return ERR_SYMBOL_UNAVAILABLE;
        return nativeSetHostAudioOutputMode(clientHandle, mode);
    }

    public static int waitAudio(long clientHandle, int timeoutMs) {
        if (clientHandle <= 0L || !isNativeLoaded()) return ERR_SYMBOL_UNAVAILABLE;
        return nativeWaitAudio(clientHandle, timeoutMs);
    }

    public static int popAudioFrame(long clientHandle, @NonNull byte[] outOpusBuf, @NonNull int[] outMeta2) {
        if (clientHandle <= 0L || outOpusBuf.length == 0 || outMeta2.length < 2) return VIBE_ERR_EINVAL;
        if (!isNativeLoaded()) return ERR_SYMBOL_UNAVAILABLE;
        return nativePopAudioFrame(clientHandle, outOpusBuf, outMeta2);
    }

    public static int probeDirectStunEndpoint(
            @NonNull String targetEndpoint, int physicalIfIndex, int timeoutMs
    ) {
        return probeDirectStunEndpoint(targetEndpoint, physicalIfIndex, timeoutMs, null);
    }

    static int probeDirectStunEndpoint(
            @NonNull String targetEndpoint, int physicalIfIndex, int timeoutMs, @Nullable String serverKey
    ) {
        if (targetEndpoint.indexOf('#') >= 0 || VibeNetworkPolicy.isForbiddenPhysicalStunTarget(targetEndpoint)) {
            return -1;
        }
        String normalized = VibeNetworkPolicy.normalizeSocketEndpoint(
                targetEndpoint, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        if (normalized.isEmpty()) {
            return -1;
        }
        // Rust splits the pairing hint off before resolving the address. Append it
        // only after Java has validated the endpoint and its numeric port.
        if (serverKey != null) {
            if (!VibeEd25519IdentityManager.isValidHex64(serverKey)) return -1;
            normalized += "#ed25519=" + serverKey;
        }
        int clampedTimeout = VibeProtocolConstants.clampStunProbeTimeoutMs(timeoutMs);
        DirectStunProbeInterceptor interceptor = sDirectStunProbeInterceptorForTest;
        if (interceptor != null) {
            return interceptor.onProbeDirectStunEndpoint(normalized, physicalIfIndex, clampedTimeout);
        }
        if (!isNativeLoaded()) {
            return ERR_SYMBOL_UNAVAILABLE;
        }
        return nativeProbeDirectStunEndpoint(normalized, physicalIfIndex, clampedTimeout);
    }

    @Nullable
    public static String probeHostEndpointIdentity(
            @NonNull String targetEndpoint, int physicalIfIndex, int timeoutMs
    ) {
        if (VibeNetworkPolicy.isForbiddenPhysicalStunTarget(targetEndpoint)) return null;
        String normalized = VibeNetworkPolicy.normalizeSocketEndpoint(
                targetEndpoint, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        if (normalized.isEmpty()) return null;
        int clampedTimeout = VibeProtocolConstants.clampStunProbeTimeoutMs(timeoutMs);
        HostEndpointIdentityInterceptor idInt = sHostEndpointIdentityInterceptorForTest;
        if (idInt != null) return idInt.onProbeHostEndpointIdentity(normalized, physicalIfIndex, clampedTimeout);
        DirectStunProbeInterceptor stunInt = sDirectStunProbeInterceptorForTest;
        if (stunInt != null) {
            int rtt = stunInt.onProbeDirectStunEndpoint(normalized, physicalIfIndex, clampedTimeout);
            return rtt >= 0 ? (rtt + "|") : null;
        }
        if (!isNativeLoaded()) return null;
        return nativeProbeHostEndpointIdentity(normalized, physicalIfIndex, clampedTimeout);
    }

    public static int sendPointerKeyAndWheel(
            long clientHandle, int trackId, int seq, int xOrDx, int yOrDy, int pointerModeFlags,
            int wheelV120, int wheelH120, int buttonFlags, boolean hasEdge, boolean edgeIsDown,
            int edgeGen, int edgeVkCode
    ) {
        if (clientHandle <= 0L) {
            return -1;
        }
        PointerKeyWheelInterceptor interceptor = sPointerKeyWheelInterceptorForTest;
        if (interceptor != null) {
            return interceptor.onSendPointerKeyAndWheel(
                    clientHandle, trackId, seq, xOrDx, yOrDy, pointerModeFlags,
                    wheelV120, wheelH120, buttonFlags, hasEdge, edgeIsDown, edgeGen, edgeVkCode);
        }
        if (!isNativeLoaded()) {
            return ERR_SYMBOL_UNAVAILABLE;
        }
        return nativeSendPointerKeyAndWheel(
                    clientHandle, trackId, seq, xOrDx, yOrDy, pointerModeFlags,
                    wheelV120, wheelH120, buttonFlags, hasEdge, edgeIsDown, edgeGen, edgeVkCode);
    }

    public static int notifyPathHandover(
            long clientHandle, long networkHandle, int handoverEpoch, @NonNull String newServerAddr
    ) {
        if (clientHandle <= 0L) {
            return -1;
        }
        String canonicalAddr = newServerAddr.trim().isEmpty()
                ? ""
                : VibeNetworkPolicy.normalizeSocketEndpoint(
                        newServerAddr, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        if (!isNativeLoaded()) {
            return ERR_SYMBOL_UNAVAILABLE;
        }
        return nativeNotifyPathHandover(clientHandle, networkHandle, handoverEpoch, canonicalAddr);
    }

    public static int confirmHardwareLtrDecoded(
            long clientHandle, int trackId, int ltrSlot, int frameId
    ) {
        if (clientHandle <= 0L || !isNativeLoaded()) {
            return -1;
        }
        return nativeConfirmHardwareLtrDecoded(clientHandle, trackId, ltrSlot, frameId);
    }

    public static int sendTouchFrame(
            long clientHandle, int trackId, int frameSeq, long clientTsUs,
            int contactCount, @NonNull byte[] packedBatch16Plus48N
    ) {
        if (clientHandle <= 0L
                || contactCount <= 0
                || contactCount > VibeProtocolConstants.MAX_TOUCH_CONTACTS_PER_FRAME
                || packedBatch16Plus48N.length < TOUCH_BATCH_HEADER_BYTES + contactCount * TOUCH_CONTACT_STRIDE_BYTES) {
            return -1;
        }
        TouchFrameInterceptor interceptor = sTouchFrameInterceptorForTest;
        if (interceptor != null) {
            return interceptor.onSendTouchFrame(
                    clientHandle, trackId, frameSeq, clientTsUs, contactCount, packedBatch16Plus48N);
        }
        if (!isNativeLoaded()) {
            return ERR_SYMBOL_UNAVAILABLE;
        }
        return nativeSendTouchFrame(
                clientHandle, trackId, frameSeq, clientTsUs, contactCount, packedBatch16Plus48N);
    }

    public static boolean isMicUplinkActive(long clientHandle) {
        if (clientHandle <= 0L) return false;
        MicUplinkActiveInterceptor interceptor = sMicUplinkActiveInterceptorForTest;
        if (interceptor != null) return interceptor.isMicUplinkActive(clientHandle);
        if (!isNativeLoaded()) return false;
        return nativeIsMicUplinkActive(clientHandle) == 1;
    }

    public static int sendUplinkMicWithFlags(
            long clientHandle, int micSeq, int micFlags, int renderRefAudioSeq,
            int acousticEchoDelayUs, @NonNull byte[] payloadBytes
    ) {
        if (clientHandle <= 0L) {
            return -1;
        }
        UplinkMicInterceptor interceptor = sUplinkMicInterceptorForTest;
        if (interceptor != null) {
            return interceptor.onSendUplinkMic(
                    clientHandle, micSeq, micFlags, renderRefAudioSeq, acousticEchoDelayUs, payloadBytes);
        }
        if (!isNativeLoaded()) {
            return ERR_SYMBOL_UNAVAILABLE;
        }
        return nativeSendUplinkMicWithFlags(
                    clientHandle, micSeq, micFlags, renderRefAudioSeq, acousticEchoDelayUs, payloadBytes);
    }

    public static int sendKeyAllUpSync(long clientHandle, int trackId, int syncSeq) {
        if (clientHandle <= 0L) {
            return -1;
        }
        KeyAllUpSyncInterceptor interceptor = sKeyAllUpSyncInterceptorForTest;
        if (interceptor != null) {
            return interceptor.onSendKeyAllUpSync(clientHandle, trackId, syncSeq);
        }
        if (!isNativeLoaded()) {
            return ERR_SYMBOL_UNAVAILABLE;
        }
        return nativeSendKeyAllUpSync(clientHandle, trackId, syncSeq);
    }

    @Nullable
    public static String pollE2eDiagnosticJson(
            long clientHandle,
            int clientDecodeQueueUs,
            int clientDecodeDurUs,
            int targetFrameBudgetUs
    ) {
        int clampedQueueUs = VibeProtocolConstants.clampU16DecodeTimeUs(clientDecodeQueueUs);
        int clampedDurUs = VibeProtocolConstants.clampU16DecodeTimeUs(clientDecodeDurUs);
        int safeBudgetUs = Math.max(1_000, targetFrameBudgetUs);
        E2eDiagnosticPollInterceptor interceptor = sE2eDiagnosticPollInterceptorForTest;
        if (interceptor != null) {
            return interceptor.onPollE2eDiagnostic(clientHandle, clampedQueueUs, clampedDurUs, safeBudgetUs);
        }
        if (clientHandle <= 0L || !isNativeLoaded()) {
            return null;
        }
        return nativePollE2eDiagnosticJson(clientHandle, clampedQueueUs, clampedDurUs, safeBudgetUs);
    }

    public static int popVideoFrame(
            long clientHandle, @NonNull byte[] outPayloadBuf, @NonNull int[] outMeta4
    ) {
        if (clientHandle <= 0L || outMeta4.length < VIDEO_PULL_META_LEN) {
            return -1;
        }
        PopVideoFrameInterceptor interceptor = sPopVideoFrameInterceptorForTest;
        if (interceptor != null) {
            return interceptor.onPopVideoFrame(clientHandle, outPayloadBuf, outMeta4);
        }
        if (!isNativeLoaded()) {
            return ERR_SYMBOL_UNAVAILABLE;
        }
        return nativePopVideoFrame(clientHandle, outPayloadBuf, outMeta4);
    }

    public static int popVideoFrameAdaptive(
            long clientHandle, @NonNull AdaptiveVideoFrameBuffer frameBuffer, @NonNull int[] outMeta4
    ) {
        int rc = popVideoFrame(clientHandle, frameBuffer.data(), outMeta4);
        if (rc == VIBE_ERR_ENOSPC) {
            int requiredBytes = outMeta4[VIDEO_META_IDX_REQUIRED_BYTES];
            if (!frameBuffer.expandToFit(requiredBytes)) {
                return VIBE_ERR_ENOSPC;
            }
            rc = popVideoFrame(clientHandle, frameBuffer.data(), outMeta4);
        }
        return rc;
    }

    // ---- Ed25519 Zero-PIN Device Identity, Ristretto255 CPace PAKE & vsp://pair Enrollment ----

    @Nullable public static native String nativeLoadOrGenerateEd25519Identity(
            @NonNull String commonName, @NonNull String savedPkcs8Hex);

    public static native void nativeDestroyIdentity(long identityHandle);

    @Nullable public static native String nativePairWithServer(
            @NonNull String serverAddr, long identityHandle, @NonNull String deviceUuid, @NonNull String pin,
            long networkHandle);

    @Nullable public static native String nativePairWithEnrollmentUri(
            @NonNull String enrollmentUri, long identityHandle, @NonNull String deviceUuid, long networkHandle);

    // ---- Single-UDP-Port QUIC Session Lifecycle, Privacy Curtain, Direct STUN Probe & Relay Policy ----

    public static native long nativeConnectAndLaunchWithCatalog(
            @NonNull String serverAddr, long identityHandle, @NonNull String pinnedEd25519Hex,
            int appId, int width, int height, int fpsX100, int targetMaxBitrateKbps,
            @NonNull String clientCatalogJson);

    @Nullable public static native String nativeNetworkDebugJson(long clientHandle, boolean full);
    @Nullable public static native String nativeActiveRoute(long clientHandle);
    public static native int nativePrewarmMesh(@NonNull String endpoint, @NonNull String pinnedKey);
    @Nullable public static native String nativeQueryApps(
            @NonNull String endpoint, long identityHandle, @NonNull String pinnedServerHex);

    /** Physical width, height and FPS x 100 occupy bits 0–47. Bit 48 is the current privacy lock. */
    public static native long nativeHostDisplayMode(long clientHandle);

    /** High 32 bits are QUIC RTT in µs, low 32 bits are media jitter in µs.
     *  Returns -1 without a session, or 0xffffffff in the low bits before jitter is available. */
    public static native long nativeNetworkTiming(long clientHandle);
    /** High 32 bits missing, low 32 bits expected media datagrams. -1 for no sample. */
    public static native long nativeMediaLoss(long clientHandle);
    public static native int nativeStreamQuality(long clientHandle);
    /** PTS-matched decoder output, display submission, discard or frame callback. */
    public static native long nativeVideoStage(long clientHandle, int frame, int phase, int durationUs);
    /** Ask the live VSP peer to recover a locally broken decoder reference chain. */
    public static native int nativeRequestVideoRepair(long clientHandle);
    /** Bits 0..7 request experiments, 0x100 confirms an in-window video restart.
     *  The controller resolves global and per-device preferences before calling.
     *  Call off the main thread. Returns the accepted plan or a negative result. */
    public static native long nativeApplyExperiments(long clientHandle, int requests);
    /** Blocks until a cursor event or session close. Empty bytes denote a cached or system shape. */
    @Nullable public static native byte[] nativeWaitCursor(long clientHandle, int[] metadata);
    public static native int nativeSetCursorMode(long clientHandle, boolean local);
    /** Session flags, codec and logical size. Bits 48..55 hold host capabilities
     *  only when bit 56 is set. Missing capability data is distinct from zero. */
    public static native long nativePerformancePlan(long clientHandle);
    public static native int nativePatchPresented(long clientHandle, int base, int serial);
    /** Read (0), restore (-1), or set Windows DPI on the identified active output. */
    public static native long nativeDisplayScale(long clientHandle, int percent, int output);
    /** UTF-8, with null for failure or cancellation and an empty array for an acknowledgement. */
    public static native byte[] nativeClipboard(long clientHandle, int action, byte[] text);

    public static native int nativeReconfigureSessionEx(
            long clientHandle, int trackId, int width, int height, int fpsX100, int codec,
            boolean enableHdr10, int chromaSubsampling, int hostDpiScalePercent,
            int targetMaxBitrateKbps, int reason);

    public static native int nativeSetRelayPolicy(
            long clientHandle, boolean allowSingleSessionRelay, int relayMaxBitrateKbps);

    public static native int nativeSetHostPrivacyCurtain(long clientHandle, boolean enabled);

    public static native int nativeSetHostPrivacyScreen(
            long clientHandle, boolean enabled, boolean restoreCurtain);
    public static native int nativeSetHostAudioOutputMode(long clientHandle, int mode);

    public static native int nativeProbeDirectStunEndpoint(
            @NonNull String targetEndpoint, int physicalIfIndex, int timeoutMs);
    @Nullable public static native String nativeProbeHostEndpointIdentity(
            @NonNull String targetEndpoint, int physicalIfIndex, int timeoutMs);

    public static native int nativeNotifyPathHandover(
            long clientHandle, long networkHandle, int handoverEpoch, @NonNull String newServerAddr);

    public static native int nativeConfirmHardwareLtrDecoded(
            long clientHandle, int trackId, int ltrSlot, int frameId);

    public static native int nativeWaitVideo(long clientHandle, int timeoutMs);

    public static native int nativePopVideoFrame(
            long clientHandle, @NonNull byte[] outPayloadBuf, @NonNull int[] outMeta4);
    public static native int nativeWaitAudio(long clientHandle, int timeoutMs);
    public static native int nativePopAudioFrame(
            long clientHandle, @NonNull byte[] outPayloadBuf, @NonNull int[] outMeta2);

    // ---- Standalone Survivor-Bias-Free E2E Timing Probes ----

    public static native int nativeSetWireObservability(
            long clientHandle, boolean enableWireTimestamps, int sampleIntervalFrames);

    @Nullable public static native String nativePollE2eDiagnosticJson(
            long clientHandle, int clientDecodeQueueUs, int clientDecodeDurUs, int targetFrameBudgetUs);

    // ---- Full-Duplex Bidirectional Audio Mic Uplink (Opus / G.711 VM + Explicit Flags & AEC) ----

    public static native int nativeIsMicUplinkActive(long clientHandle);

    public static native int nativeSendUplinkMicWithFlags(
            long clientHandle, int micSeq, int micFlags,
            int renderRefAudioSeq, int acousticEchoDelayUs, @NonNull byte[] payloadBytes);

    // ---- Named Extension Sub-Channels & Loss-Proof Cumulative Input ----

    public static native int nativeSendImeUtf8Commit(long clientHandle, @NonNull String utf8Text);

    public static native int nativeSendControllerSnapshot(
            long clientHandle, int controller, int seq, int buttons, int lt, int rt,
            short lx, short ly, short rx, short ry);

    public static native int nativeSendPointerKeyAndWheel(
            long clientHandle, int trackId, int seq, int xOrDx, int yOrDy, int pointerModeFlags,
            int wheelV120, int wheelH120, int buttonFlags, boolean hasEdge,
            boolean edgeIsDown, int edgeGen, int edgeVkCode);

    public static native int nativeSendTouchFrame(
            long clientHandle, int trackId, int frameSeq, long clientTsUs,
            int contactCount, @NonNull byte[] packedBatch16Plus48N);

    public static native int nativeSendKeyAllUpSync(long clientHandle, int trackId, int syncSeq);

    public static native void nativeCloseSession(long clientHandle);

    public static native void nativeDropSessionAbrupt(long clientHandle);

    // ---- Bidirectional Resumable File & Folder Browser / Transfer (ALPN_VIBE_FILE & vsp.file.v1) ----

    public static native long nativeFileSessionConnect(
            @NonNull String serverAddr, long clientIdentityHandle, @NonNull String pinnedEd25519Hex);
    public static native void nativeFileSessionClose(long fileSessionHandle);
    @Nullable public static native String nativeFileListDirJson(
            long handle, boolean isStreamClient, @Nullable String path);
    @Nullable public static native String nativeFileWalkDirJson(
            long handle, boolean isStreamClient, @NonNull String spec);
    public static native int nativeFileMkdir(
            long handle, boolean isStreamClient, @Nullable String baseDir, @NonNull String relDir);
    @Nullable public static native String nativeFileTransferOpen(
            long handle, boolean isStreamClient, boolean isUpload,
            @NonNull String specJson, long expectedBytes, @Nullable String expectedFpHex);
    public static native long nativeFileTransferIo(
            long streamHandle, boolean isUpload, @NonNull byte[] buffer, int length);
    @Nullable public static native String nativeFileTransferEnd(
            long streamHandle, boolean commit, boolean deleteRemotePart);
    @Nullable public static native String nativePopHostFileOfferJson(long clientHandle);
}
