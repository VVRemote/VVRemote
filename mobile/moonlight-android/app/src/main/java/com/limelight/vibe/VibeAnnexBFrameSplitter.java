package com.limelight.vibe;

import android.os.SystemClock;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.jni.MoonBridge;

import java.io.ByteArrayOutputStream;
import java.util.ArrayList;
import java.util.List;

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
        if (length > payload.length) return MoonBridge.DR_NEED_IDR;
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
        List<NalSpan> spans = scanAnnexBNals(payload, length);
        if (spans.isEmpty()) {
            int frameType = flaggedKeyframe ? MoonBridge.FRAME_TYPE_IDR : MoonBridge.FRAME_TYPE_PFRAME;
            return renderer.submitDecodeUnit(
                    payload, length, MoonBridge.BUFFER_TYPE_PICDATA,
                    frameId, frameType, (char) 0, nowMs, nowMs);
        }

        boolean detectedIdrSlice = false;
        boolean hasHevcCsd = codec == VibeMediaCapCatalog.CODEC_HEVC;
        List<byte[]> frameVps = new ArrayList<>(1);
        List<byte[]> frameSps = new ArrayList<>(1);
        List<byte[]> framePps = new ArrayList<>(1);
        ByteArrayOutputStream sliceBytes = new ByteArrayOutputStream(length);

        for (NalSpan span : spans) {
            int hdrIdx = span.offset + span.startCodeLen;
            if (hdrIdx >= span.end) {
                continue;
            }
            int b0 = payload[hdrIdx] & 0xFF;
            int h264Type = b0 & 0x1F;
            int hevcType = (b0 >> 1) & 0x3F;
            boolean looksHevcCsd = codec != VibeMediaCapCatalog.CODEC_H264 && (hevcType == 32 || hevcType == 33 || hevcType == 34)
                    && (hdrIdx + 1 < span.end)
                    && ((payload[hdrIdx + 1] & 0x07) == 0x01)
                    && (h264Type != 7 && h264Type != 8 && h264Type != 5 && h264Type != 1);

            if (looksHevcCsd) {
                hasHevcCsd = true;
                byte[] canonical = copyCanonicalFourByteStartCode(payload, hdrIdx, span.end);
                if (hevcType == 32) {
                    cachedVps = canonical;
                    frameVps.add(canonical);
                } else if (hevcType == 33) {
                    cachedSps = canonical;
                    frameSps.add(canonical);
                } else {
                    cachedPps = canonical;
                    framePps.add(canonical);
                }
            } else if (!hasHevcCsd && h264Type == 7) {
                byte[] canonical = copyCanonicalFourByteStartCode(payload, hdrIdx, span.end);
                cachedSps = canonical;
                frameSps.add(canonical);
            } else if (!hasHevcCsd && h264Type == 8) {
                byte[] canonical = copyCanonicalFourByteStartCode(payload, hdrIdx, span.end);
                cachedPps = canonical;
                framePps.add(canonical);
            } else if (!hasHevcCsd && h264Type == 9) {
                // Skip H.264 Access Unit Delimiter (AUD)
            } else {
                if ((!hasHevcCsd && h264Type == 5) || (hasHevcCsd && hevcType >= 16 && hevcType <= 21)) {
                    detectedIdrSlice = true;
                }
                writeCanonicalFourByteStartCode(sliceBytes, payload, hdrIdx, span.end);
            }
        }

        boolean isIdr = flaggedKeyframe || detectedIdrSlice;
        int frameType = isIdr ? MoonBridge.FRAME_TYPE_IDR : MoonBridge.FRAME_TYPE_PFRAME;

        if (isIdr) {
            if (frameVps.isEmpty() && cachedVps != null) {
                frameVps.add(cachedVps);
            }
            if (frameSps.isEmpty() && cachedSps != null) {
                frameSps.add(cachedSps);
            }
            if (framePps.isEmpty() && cachedPps != null) {
                framePps.add(cachedPps);
            }
            for (byte[] vps : frameVps) {
                renderer.submitDecodeUnit(
                        vps, vps.length, MoonBridge.BUFFER_TYPE_VPS,
                        frameId, MoonBridge.FRAME_TYPE_IDR, (char) 0, nowMs, nowMs);
            }
            for (byte[] sps : frameSps) {
                renderer.submitDecodeUnit(
                        sps, sps.length, MoonBridge.BUFFER_TYPE_SPS,
                        frameId, MoonBridge.FRAME_TYPE_IDR, (char) 0, nowMs, nowMs);
            }
            for (byte[] pps : framePps) {
                renderer.submitDecodeUnit(
                        pps, pps.length, MoonBridge.BUFFER_TYPE_PPS,
                        frameId, MoonBridge.FRAME_TYPE_IDR, (char) 0, nowMs, nowMs);
            }
        }

        byte[] picData = sliceBytes.toByteArray();
        if (picData.length == 0) {
            return MoonBridge.DR_OK;
        }
        return renderer.submitDecodeUnit(
                picData, picData.length, MoonBridge.BUFFER_TYPE_PICDATA,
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

    private static void writeCanonicalFourByteStartCode(
            @NonNull ByteArrayOutputStream dst,
            @NonNull byte[] src,
            int nalBodyStart,
            int nalEnd
    ) {
        int bodyLen = nalEnd - nalBodyStart;
        if (bodyLen <= 0) {
            return;
        }
        dst.write(0);
        dst.write(0);
        dst.write(0);
        dst.write(1);
        dst.write(src, nalBodyStart, bodyLen);
    }

    private static final class NalSpan {
        final int offset;
        final int startCodeLen;
        final int end;

        NalSpan(int offset, int startCodeLen, int end) {
            this.offset = offset;
            this.startCodeLen = startCodeLen;
            this.end = end;
        }
    }

    @NonNull
    private static List<NalSpan> scanAnnexBNals(@NonNull byte[] data, int len) {
        List<Integer> starts = new ArrayList<>(4);
        List<Integer> scLens = new ArrayList<>(4);
        int i = 0;
        while (i + 3 <= len) {
            if (data[i] == 0 && data[i + 1] == 0) {
                if (i + 4 <= len && data[i + 2] == 0 && data[i + 3] == 1) {
                    starts.add(i);
                    scLens.add(4);
                    i += 4;
                    continue;
                }
                if (data[i + 2] == 1) {
                    starts.add(i);
                    scLens.add(3);
                    i += 3;
                    continue;
                }
            }
            i++;
        }
        int n = starts.size();
        if (n == 0) {
            return new ArrayList<>(0);
        }
        List<NalSpan> out = new ArrayList<>(n);
        for (int k = 0; k < n; k++) {
            int s = starts.get(k);
            int sc = scLens.get(k);
            int e = (k + 1 < n) ? starts.get(k + 1) : len;
            out.add(new NalSpan(s, sc, e));
        }
        return out;
    }
}
