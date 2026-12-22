package com.limelight.vibe;

import android.view.InputDevice;
import android.view.MotionEvent;

import androidx.annotation.NonNull;

import com.limelight.nvstream.jni.MoonBridge;

/**
 * Zero-allocation, strictly 8-byte-aligned {@code 16 B + 48 B * N} Little-Endian batch encoder/decoder
 * for {@code vsp.touch.v1} ({@link VibeQuicNativeBridge#nativeSendTouchFrame}), synchronized verbatim
 * across Android Java, Rust {@code easytier-android-jni} / {@code vibe-quic-core}, and C++23 {@code Vibepollo}.
 *
 * <p>Batch header ({@value #HEADER_BYTES} bytes, {@code % 8 == 0}):
 * <ul>
 *     <li>{@code [0..8]}: {@code u64_le client_ts_us}</li>
 *     <li>{@code [8..12]}: {@code u32_le frame_seq}</li>
 *     <li>{@code [12]}: {@code u8 track_id}</li>
 *     <li>{@code [13]}: {@code u8 contact_count} ({@code 1..=32})</li>
 *     <li>{@code [14..16]}: {@code u16_le reserved (0)}</li>
 * </ul>
 *
 * <p>Contact record ({@value #CONTACT_BYTES} bytes, {@code % 8 == 0}, all fields 4-byte aligned):
 * <ul>
 *     <li>{@code [+0..4]}: {@code u32_le pointer_id}</li>
 *     <li>{@code [+4..8]}: {@code u32_le tool_type} ({@code 1=FINGER, 2=PEN_STYLUS, 3=PEN_ERASER})</li>
 *     <li>{@code [+8..12]}: {@code u32_le phase} ({@code 1=DOWN .. 8=CANCEL_ALL})</li>
 *     <li>{@code [+12..16]}: {@code f32_le norm_x}</li>
 *     <li>{@code [+16..20]}: {@code f32_le norm_y}</li>
 *     <li>{@code [+20..24]}: {@code f32_le pressure}</li>
 *     <li>{@code [+24..28]}: {@code i32_le tilt_x_deg}</li>
 *     <li>{@code [+28..32]}: {@code i32_le tilt_y_deg}</li>
 *     <li>{@code [+32..36]}: {@code u32_le twist_deg}</li>
 *     <li>{@code [+36..40]}: {@code u32_le barrel_buttons}</li>
 *     <li>{@code [+40..44]}: {@code f32_le contact_major_norm} ({@code [0.0f, 1.0f]})</li>
 *     <li>{@code [+44..48]}: {@code f32_le contact_minor_norm} ({@code [0.0f, 1.0f]})</li>
 * </ul>
 */
public final class VibeTouchPacketEncoder {

    public static final int HEADER_BYTES = VibeProtocolConstants.TOUCH_BATCH_HEADER_BYTES; // 16
    public static final int CONTACT_BYTES = VibeProtocolConstants.TOUCH_CONTACT_BYTES; // 48
    public static final int MAX_CONTACTS_PER_FRAME = VibeProtocolConstants.MAX_TOUCH_CONTACTS_PER_FRAME; // 32

    public static final int TOOL_FINGER = VibeProtocolConstants.TOUCH_TOOL_FINGER;
    public static final int TOOL_PEN_STYLUS = VibeProtocolConstants.TOUCH_TOOL_PEN_STYLUS;
    public static final int TOOL_PEN = TOOL_PEN_STYLUS;
    public static final int TOOL_PEN_ERASER = VibeProtocolConstants.TOUCH_TOOL_PEN_ERASER;
    public static final int TOOL_ERASER = TOOL_PEN_ERASER;

    public static final int PHASE_DOWN = VibeProtocolConstants.TOUCH_PHASE_DOWN;
    public static final int PHASE_MOVE = VibeProtocolConstants.TOUCH_PHASE_MOVE;
    public static final int PHASE_UP = VibeProtocolConstants.TOUCH_PHASE_UP;
    public static final int PHASE_HOVER = VibeProtocolConstants.TOUCH_PHASE_HOVER;
    public static final int PHASE_CANCEL = VibeProtocolConstants.TOUCH_PHASE_CANCEL;
    public static final int PHASE_BUTTON_ONLY = VibeProtocolConstants.TOUCH_PHASE_BUTTON_ONLY;
    public static final int PHASE_HOVER_LEAVE = VibeProtocolConstants.TOUCH_PHASE_HOVER_LEAVE;
    public static final int PHASE_CANCEL_ALL = VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL;

    /**
     * Per-thread exact-length batch buffer table: slot {@code k} ({@code 1 <= k <= 32}) holds a
     * reusable {@code byte[16 + 48 * k]} buffer ({@code % 8 == 0}) with zero per-event heap allocation.
     */
    private static final ThreadLocal<byte[][]> THREAD_BATCH_BUFFERS =
            ThreadLocal.withInitial(() -> new byte[MAX_CONTACTS_PER_FRAME + 1][]);

    private VibeTouchPacketEncoder() {
    }

    public static int batchByteLength(int contactCount) {
        if (contactCount <= 0 || contactCount > MAX_CONTACTS_PER_FRAME) {
            throw new IllegalArgumentException("Invalid contactCount: " + contactCount);
        }
        return HEADER_BYTES + contactCount * CONTACT_BYTES;
    }

    public static int contactOffset(int contactIndex) {
        return HEADER_BYTES + contactIndex * CONTACT_BYTES;
    }

    @NonNull
    public static byte[] acquireThreadLocalBatchBuffer(int contactCount) {
        int requiredLen = batchByteLength(contactCount);
        byte[][] table = THREAD_BATCH_BUFFERS.get();
        byte[] buf = table[contactCount];
        if (buf == null || buf.length != requiredLen) {
            buf = new byte[requiredLen];
            table[contactCount] = buf;
        }
        return buf;
    }

    public static int mapMotionToolType(int androidToolType) {
        switch (androidToolType) {
            case MotionEvent.TOOL_TYPE_STYLUS:
                return TOOL_PEN_STYLUS;
            case MotionEvent.TOOL_TYPE_ERASER:
                return TOOL_PEN_ERASER;
            default:
                return TOOL_FINGER;
        }
    }

    public static int mapLiTouchEventToVspPhase(byte liEventType) {
        switch (liEventType) {
            case MoonBridge.LI_TOUCH_EVENT_DOWN:
                return PHASE_DOWN;
            case MoonBridge.LI_TOUCH_EVENT_MOVE:
                return PHASE_MOVE;
            case MoonBridge.LI_TOUCH_EVENT_UP:
                return PHASE_UP;
            case MoonBridge.LI_TOUCH_EVENT_HOVER:
                return PHASE_HOVER;
            case MoonBridge.LI_TOUCH_EVENT_CANCEL:
                return PHASE_CANCEL;
            case MoonBridge.LI_TOUCH_EVENT_BUTTON_ONLY:
                return PHASE_BUTTON_ONLY;
            case MoonBridge.LI_TOUCH_EVENT_HOVER_LEAVE:
                return PHASE_HOVER_LEAVE;
            case MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL:
                return PHASE_CANCEL_ALL;
            default:
                return 0;
        }
    }

    public static int extractBarrelButtons(@NonNull MotionEvent event) {
        int state = event.getButtonState();
        int buttons = 0;
        if ((state & MotionEvent.BUTTON_STYLUS_PRIMARY) != 0) {
            buttons |= (MoonBridge.LI_PEN_BUTTON_PRIMARY & 0xFF);
        }
        if ((state & MotionEvent.BUTTON_STYLUS_SECONDARY) != 0) {
            buttons |= (MoonBridge.LI_PEN_BUTTON_SECONDARY & 0xFF);
        }
        return buttons;
    }

    public static float normalizeContactAxis(float rawAxisPx, int viewWidth, int viewHeight) {
        if (Float.isNaN(rawAxisPx) || rawAxisPx <= 0.0f) {
            return 0.0f;
        }
        float denom = (float) Math.hypot(Math.max(1, viewWidth), Math.max(1, viewHeight));
        return clamp01(rawAxisPx / Math.max(1.0f, denom));
    }

    public static void resolveNormalizedTouchAxes(
            @NonNull MotionEvent event,
            int pointerIndex,
            int historyIndex,
            int viewWidth,
            int viewHeight,
            @NonNull float[] outMajorMinorNorm
    ) {
        int action = event.getActionMasked();
        boolean hover = action == MotionEvent.ACTION_HOVER_ENTER
                || action == MotionEvent.ACTION_HOVER_MOVE
                || action == MotionEvent.ACTION_HOVER_EXIT;
        float rawMajor;
        float rawMinor;
        if (hover) {
            rawMajor = historyIndex >= 0
                    ? event.getHistoricalToolMajor(pointerIndex, historyIndex)
                    : event.getToolMajor(pointerIndex);
            rawMinor = historyIndex >= 0
                    ? event.getHistoricalToolMinor(pointerIndex, historyIndex)
                    : event.getToolMinor(pointerIndex);
        } else {
            rawMajor = historyIndex >= 0
                    ? event.getHistoricalTouchMajor(pointerIndex, historyIndex)
                    : event.getTouchMajor(pointerIndex);
            rawMinor = historyIndex >= 0
                    ? event.getHistoricalTouchMinor(pointerIndex, historyIndex)
                    : event.getTouchMinor(pointerIndex);
            if (rawMajor <= 0.0f) {
                rawMajor = historyIndex >= 0
                        ? event.getHistoricalToolMajor(pointerIndex, historyIndex)
                        : event.getToolMajor(pointerIndex);
            }
            if (rawMinor <= 0.0f) {
                rawMinor = historyIndex >= 0
                        ? event.getHistoricalToolMinor(pointerIndex, historyIndex)
                        : event.getToolMinor(pointerIndex);
            }
        }
        outMajorMinorNorm[0] = normalizeContactAxis(rawMajor, viewWidth, viewHeight);
        outMajorMinorNorm[1] = normalizeContactAxis(rawMinor, viewWidth, viewHeight);
    }

    public static void resolveCartesianTiltDegrees(
            @NonNull MotionEvent event,
            int pointerIndex,
            int historyIndex,
            @NonNull int[] outTiltXY
    ) {
        outTiltXY[0] = 0;
        outTiltXY[1] = 0;
        InputDevice dev = event.getDevice();
        if (dev == null || dev.getMotionRange(MotionEvent.AXIS_TILT, event.getSource()) == null) {
            return;
        }
        float tiltRad = historyIndex >= 0
                ? event.getHistoricalAxisValue(MotionEvent.AXIS_TILT, pointerIndex, historyIndex)
                : event.getAxisValue(MotionEvent.AXIS_TILT, pointerIndex);
        if (tiltRad <= 1e-4f) {
            return;
        }
        float clampedTilt = Math.min(tiltRad, (float) (Math.PI * 0.5 - 1e-3));
        float orientRad = 0.0f;
        if (dev.getMotionRange(MotionEvent.AXIS_ORIENTATION, event.getSource()) != null) {
            orientRad = historyIndex >= 0
                    ? event.getHistoricalOrientation(pointerIndex, historyIndex)
                    : event.getOrientation(pointerIndex);
        }
        double tanTilt = Math.tan(clampedTilt);
        int tiltX = (int) Math.round(Math.toDegrees(Math.atan(tanTilt * Math.sin(orientRad))));
        int tiltY = (int) Math.round(Math.toDegrees(Math.atan(-tanTilt * Math.cos(orientRad))));
        outTiltXY[0] = Math.max(-90, Math.min(90, tiltX));
        outTiltXY[1] = Math.max(-90, Math.min(90, tiltY));
    }

    public static void packBatchHeaderLe16(
            @NonNull byte[] dst,
            long clientTsUs,
            int frameSeq,
            int trackId,
            int contactCount
    ) {
        if (dst.length < HEADER_BYTES) {
            throw new IllegalArgumentException("Batch buffer smaller than 16-byte header");
        }
        if (contactCount <= 0 || contactCount > MAX_CONTACTS_PER_FRAME) {
            throw new IllegalArgumentException("contactCount out of [1..32] range: " + contactCount);
        }
        putLongLe(dst, 0, Math.max(0L, clientTsUs));
        putIntLe(dst, 8, frameSeq);
        dst[12] = (byte) (trackId & 0xFF);
        dst[13] = (byte) (contactCount & 0xFF);
        dst[14] = 0;
        dst[15] = 0;
    }

    public static void packContactLe48(
            @NonNull byte[] dst,
            int contactIndex,
            int pointerId,
            int toolType,
            int phase,
            float normX,
            float normY,
            float pressure,
            int tiltXDeg,
            int tiltYDeg,
            int twistDeg,
            int barrelButtons,
            float contactMajorNorm,
            float contactMinorNorm
    ) {
        int base = HEADER_BYTES + contactIndex * CONTACT_BYTES;
        if (contactIndex < 0 || base + CONTACT_BYTES > dst.length) {
            throw new IllegalArgumentException("Batch buffer too small for contact index " + contactIndex);
        }
        putIntLe(dst, base, pointerId);
        putIntLe(dst, base + 4, toolType);
        putIntLe(dst, base + 8, phase & 0xFF);
        putIntLe(dst, base + 12, Float.floatToRawIntBits(clamp01(normX)));
        putIntLe(dst, base + 16, Float.floatToRawIntBits(clamp01(normY)));
        putIntLe(dst, base + 20, Float.floatToRawIntBits(clamp01(pressure)));
        putIntLe(dst, base + 24, Math.max(-90, Math.min(90, tiltXDeg)));
        putIntLe(dst, base + 28, Math.max(-90, Math.min(90, tiltYDeg)));
        int normalizedTwist = (twistDeg >= 0 && twistDeg < 360) ? twistDeg : 0;
        putIntLe(dst, base + 32, normalizedTwist);
        putIntLe(dst, base + 36, barrelButtons);
        putIntLe(dst, base + 40, Float.floatToRawIntBits(clamp01(contactMajorNorm)));
        putIntLe(dst, base + 44, Float.floatToRawIntBits(clamp01(contactMinorNorm)));
    }

    public static long readLongLe(@NonNull byte[] buf, int byteOffset) {
        long lo = readIntLe(buf, byteOffset) & 0xFFFF_FFFFL;
        long hi = readIntLe(buf, byteOffset + 4) & 0xFFFF_FFFFL;
        return lo | (hi << 32);
    }

    public static int readIntLe(@NonNull byte[] buf, int byteOffset) {
        return (buf[byteOffset] & 0xFF)
                | ((buf[byteOffset + 1] & 0xFF) << 8)
                | ((buf[byteOffset + 2] & 0xFF) << 16)
                | ((buf[byteOffset + 3] & 0xFF) << 24);
    }

    public static float readFloatLe(@NonNull byte[] buf, int byteOffset) {
        return Float.intBitsToFloat(readIntLe(buf, byteOffset));
    }

    private static void putIntLe(@NonNull byte[] dst, int offset, int val) {
        dst[offset] = (byte) (val & 0xFF);
        dst[offset + 1] = (byte) ((val >>> 8) & 0xFF);
        dst[offset + 2] = (byte) ((val >>> 16) & 0xFF);
        dst[offset + 3] = (byte) ((val >>> 24) & 0xFF);
    }

    private static void putLongLe(@NonNull byte[] dst, int offset, long val) {
        putIntLe(dst, offset, (int) val);
        putIntLe(dst, offset + 4, (int) (val >>> 32));
    }

    private static float clamp01(float v) {
        if (Float.isNaN(v) || v <= 0.0f) {
            return 0.0f;
        }
        return Math.min(v, 1.0f);
    }
}
