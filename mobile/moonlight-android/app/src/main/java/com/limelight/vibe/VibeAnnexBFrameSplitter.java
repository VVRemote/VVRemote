package com.limelight.vibe;

import android.os.SystemClock;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.jni.MoonBridge;

import java.util.ArrayList;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Splits fused Annex-B H.264 / HEVC access units coming from {@code VSP_PRIMARY_STANDALONE} QUIC
 * video streams into {@link MoonBridge#BUFFER_TYPE_VPS}, {@link MoonBridge#BUFFER_TYPE_SPS},
 * {@link MoonBridge#BUFFER_TYPE_PPS}, and {@link MoonBridge#BUFFER_TYPE_PICDATA} decode units
 * expected by {@code MediaCodecInputSubmitter}.
 */
public final class VibeAnnexBFrameSplitter {

    private final int codec;
    private volatile boolean reuse;
    void updateReuse(boolean enabled) { reuse = enabled; }
    public VibeAnnexBFrameSplitter() { this(0, false); }
    public VibeAnnexBFrameSplitter(int codec) { this(codec, false); }
    VibeAnnexBFrameSplitter(int codec, boolean reuse) {
        this.codec = codec;
        this.reuse = reuse;
    }

    private boolean startsWithPredictiveSlice(byte[] data, int len) {
        if (len < 5 || data[0] != 0 || data[1] != 0) return false;
        int header = data[2] == 1 ? 3 : (data[2] == 0 && data[3] == 1 ? 4 : -1);
        if (header < 0 || data[header] < 0) return false;
        if (codec == VibeMediaCapCatalog.CODEC_H264) return (data[header] & 31) == 1;
        return codec == VibeMediaCapCatalog.CODEC_HEVC && header + 1 < len &&
                ((data[header] >>> 1) & 63) <= 9 && (data[header+1] & 7) != 0;
    }

    @Nullable private byte[] cachedVps;
    @Nullable private byte[] cachedSps;
    @Nullable private byte[] cachedPps;
    private final AtomicReference<Frame> spare = new AtomicReference<>();

    private static final class Frame {
        final ArrayList<byte[]> vps = new ArrayList<>(1);
        final ArrayList<byte[]> sps = new ArrayList<>(1);
        final ArrayList<byte[]> pps = new ArrayList<>(1);
        private byte[] picture;

        byte[] bufferFor(int length) {
            // Each extra prefix byte requires at least a 3-byte prefix and 1 body byte.
            // Size once, even when every slice uses a short prefix.
            int capacity = length + length / 4;
            if (picture != null && picture.length >= capacity) return picture;
            // Do not pin a rare oversized IDR for the rest of the session.
            if (length > VibeQuicNativeBridge.DEFAULT_ADAPTIVE_VIDEO_FRAME_BYTES) return new byte[capacity];
            picture = new byte[Integer.highestOneBit(capacity - 1) << 1];
            return picture;
        }
    }

    @NonNull
    public static VibeVideoReceiveLoop.FrameSink createDecoderSink(
            @NonNull final VideoDecoderRenderer renderer
    ) {
        final VibeAnnexBFrameSplitter splitter = new VibeAnnexBFrameSplitter();
        return splitter.asFrameSink(renderer);
    }

    @NonNull
    public VibeVideoReceiveLoop.FrameSink asFrameSink(@NonNull final VideoDecoderRenderer renderer) {
        return (trackId, frameId, flags, ltrSlot, payload, length) ->
                trackId == 0 ? submitAccessUnit(renderer, frameId, flags, payload, length)
                             : MoonBridge.DR_NEED_IDR;
    }

    public int submitAccessUnit(
            @NonNull VideoDecoderRenderer renderer,
            int frameId,
            int flags,
            @NonNull byte[] payload,
            int length
    ) {
        if (length > payload.length || length > VibeQuicNativeBridge.MAX_ADAPTIVE_VIDEO_FRAME_BYTES) {
            return MoonBridge.DR_NEED_IDR;
        }
        if (length <= 0) {
            return MoonBridge.DR_OK;
        }
        // Both Rust tracks split out sideband TLVs before nativePopVideoFrame.
        // The JNI length covers exactly the access unit, including its last NAL.
        long nowMs = SystemClock.uptimeMillis();
        boolean flaggedKeyframe = (flags & VibeProtocolConstants.VIDEO_FLAG_KEYFRAME) != 0;

        // AV1 uses sized OBUs. An accidental 00 00 01 inside the payload
        // is not a NAL delimiter and must survive byte-for-byte.
        // The decoder copies into its own input buffer synchronously.
        // A negotiated P picture beginning directly with VCL already has
        // the required layout. Keep the full parser for CSD, AUD and IDRs.
        if (codec == VibeMediaCapCatalog.CODEC_AV1 ||
                (reuse && !flaggedKeyframe && startsWithPredictiveSlice(payload,length))) {
            return renderer.submitDecodeUnit(payload,length,MoonBridge.BUFFER_TYPE_PICDATA,frameId,
                    flaggedKeyframe ? MoonBridge.FRAME_TYPE_IDR : MoonBridge.FRAME_TYPE_PFRAME,
                    (char)0,nowMs,nowMs);
        }
        int first = nextStartCode(payload, 0, length);
        if (first == length) {
            int frameType = flaggedKeyframe ? MoonBridge.FRAME_TYPE_IDR : MoonBridge.FRAME_TYPE_PFRAME;
            return renderer.submitDecodeUnit(
                    payload, length, MoonBridge.BUFFER_TYPE_PICDATA,
                    frameId, frameType, (char) 0, nowMs, nowMs);
        }

        // MediaCodec copies only the valid prefix before submitDecodeUnit returns. A
        // reconnect may reuse this sink while the old worker is still inside that call.
        Frame frame = spare.getAndSet(null);
        if (frame == null) frame = new Frame();
        try {
            return split(renderer, frameId, flaggedKeyframe, payload, length, first, nowMs, frame);
        } finally {
            frame.vps.clear();
            frame.sps.clear();
            frame.pps.clear();
            spare.compareAndSet(null, frame);
        }
    }

    private int split(VideoDecoderRenderer renderer, int frameId, boolean flaggedKeyframe,
                      byte[] payload, int length, int start, long nowMs, Frame frame) {
        boolean detectedIdrSlice = false;
        boolean hasHevcCsd = codec == VibeMediaCapCatalog.CODEC_HEVC;
        byte[] picture = frame.bufferFor(length);
        int written = 0;
        while (start < length) {
            int hdrIdx = start + (payload[start + 2] == 1 ? 3 : 4);
            start = nextStartCode(payload, hdrIdx, length);
            if (hdrIdx >= start) {
                continue;
            }
            int b0 = payload[hdrIdx] & 0xFF;
            int h264Type = b0 & 0x1F;
            int hevcType = (b0 >> 1) & 0x3F;
            boolean looksHevcCsd = codec != VibeMediaCapCatalog.CODEC_H264 && (hevcType == 32 || hevcType == 33 || hevcType == 34)
                    && (hdrIdx + 1 < start)
                    && ((payload[hdrIdx + 1] & 0x07) == 0x01)
                    && (h264Type != 7 && h264Type != 8 && h264Type != 5 && h264Type != 1);

            if (looksHevcCsd) {
                hasHevcCsd = true;
                byte[] canonical = copyCanonicalFourByteStartCode(payload, hdrIdx, start);
                if (hevcType == 32) {
                    cachedVps = canonical;
                    frame.vps.add(canonical);
                } else if (hevcType == 33) {
                    cachedSps = canonical;
                    frame.sps.add(canonical);
                } else {
                    cachedPps = canonical;
                    frame.pps.add(canonical);
                }
            } else if (!hasHevcCsd && h264Type == 7) {
                byte[] canonical = copyCanonicalFourByteStartCode(payload, hdrIdx, start);
                cachedSps = canonical;
                frame.sps.add(canonical);
            } else if (!hasHevcCsd && h264Type == 8) {
                byte[] canonical = copyCanonicalFourByteStartCode(payload, hdrIdx, start);
                cachedPps = canonical;
                frame.pps.add(canonical);
            } else if (!hasHevcCsd && h264Type == 9) {
                // Skip H.264 Access Unit Delimiter (AUD)
            } else {
                if ((!hasHevcCsd && h264Type == 5) || (hasHevcCsd && hevcType >= 16 && hevcType <= 21)) {
                    detectedIdrSlice = true;
                }
                picture[written++] = 0;
                picture[written++] = 0;
                picture[written++] = 0;
                picture[written++] = 1;
                System.arraycopy(payload, hdrIdx, picture, written, start - hdrIdx);
                written += start - hdrIdx;
            }
        }

        boolean isIdr = flaggedKeyframe || detectedIdrSlice;
        int frameType = isIdr ? MoonBridge.FRAME_TYPE_IDR : MoonBridge.FRAME_TYPE_PFRAME;

        if (isIdr) {
            if (frame.vps.isEmpty() && cachedVps != null) {
                frame.vps.add(cachedVps);
            }
            if (frame.sps.isEmpty() && cachedSps != null) {
                frame.sps.add(cachedSps);
            }
            if (frame.pps.isEmpty() && cachedPps != null) {
                frame.pps.add(cachedPps);
            }
            for (byte[] vps : frame.vps) {
                renderer.submitDecodeUnit(
                        vps, vps.length, MoonBridge.BUFFER_TYPE_VPS,
                        frameId, MoonBridge.FRAME_TYPE_IDR, (char) 0, nowMs, nowMs);
            }
            for (byte[] sps : frame.sps) {
                renderer.submitDecodeUnit(
                        sps, sps.length, MoonBridge.BUFFER_TYPE_SPS,
                        frameId, MoonBridge.FRAME_TYPE_IDR, (char) 0, nowMs, nowMs);
            }
            for (byte[] pps : frame.pps) {
                renderer.submitDecodeUnit(
                        pps, pps.length, MoonBridge.BUFFER_TYPE_PPS,
                        frameId, MoonBridge.FRAME_TYPE_IDR, (char) 0, nowMs, nowMs);
            }
        }

        if (written == 0) {
            return MoonBridge.DR_OK;
        }
        return renderer.submitDecodeUnit(
                picture, written, MoonBridge.BUFFER_TYPE_PICDATA,
                frameId, frameType, (char) 0, nowMs, nowMs);
    }

    @NonNull
    private static byte[] copyCanonicalFourByteStartCode(@NonNull byte[] src, int nalBodyStart, int nalEnd) {
        int bodyLen = Math.max(0, nalEnd - nalBodyStart);
        byte[] out = new byte[4 + bodyLen];
        out[3] = 0x01;
        System.arraycopy(src, nalBodyStart, out, 4, bodyLen);
        return out;
    }

    private static int nextStartCode(byte[] data, int from, int len) {
        for (int i = from; i + 3 <= len; i++) {
            if (data[i] == 0 && data[i + 1] == 0) {
                if (data[i + 2] == 1 || (i + 4 <= len && data[i + 2] == 0 && data[i + 3] == 1)) return i;
            }
        }
        return len;
    }
}
