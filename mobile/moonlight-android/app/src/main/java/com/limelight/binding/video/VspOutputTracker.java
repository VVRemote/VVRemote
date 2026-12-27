package com.limelight.binding.video;

import android.media.MediaCodec;
import com.limelight.vibe.VibeQuicNativeBridge;
import java.util.Arrays;

/** PTS identifies a decoded picture. A codec buffer index may be reused
 * immediately after release; detach its ID before calling the driver. */
final class VspOutputTracker {
    static final int DECODED = 1, SUBMITTED = 2, DISCARDED = 3;
    private static final int N = 64;
    private final long[] times = new long[N], outputs = new long[N];
    private final int[] frames = new int[N], indices = new int[N];
    private int input, output;

    VspOutputTracker() { clear(); }

    synchronized void clear() {
        Arrays.fill(times, Long.MIN_VALUE);
        Arrays.fill(indices, -1);
        input = output = 0;
    }

    synchronized void input(long pts, int frame) {
        times[input] = pts;
        frames[input] = frame;
        input = (input + 1) & (N - 1);
    }

    synchronized void reject(long pts) {
        if (pts == Long.MIN_VALUE) return;
        for (int i = 0; i < N; i++) {
            if (times[i] == pts) times[i] = Long.MIN_VALUE;
        }
    }

    long matchPicture(MediaCodec.BufferInfo info, int index) {
        if ((info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0 ||
                ((info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0 && info.size == 0)) return -1L;
        return match(info.presentationTimeUs, index);
    }

    synchronized long match(long pts, int index) {
        if (index < 0 || pts == Long.MIN_VALUE) return -1L;
        for (int i = 0; i < N; i++) {
            int j = (input - i - 1) & (N - 1);
            if (times[j] != pts) continue;
            times[j] = Long.MIN_VALUE;
            indices[output] = index;
            long id = frames[j] & 0xffffffffL;
            outputs[output] = id;
            output = (output + 1) & (N - 1);
            return id;
        }
        return -1L;
    }

    synchronized long detach(int index) {
        if (index < 0) return -1L;
        for (int i = 0; i < N; i++) {
            int j = (output - i - 1) & (N - 1);
            if (indices[j] == index) {
                indices[j] = -1;
                return outputs[j];
            }
        }
        return -1L;
    }

    static long decoded(MediaCodecDecoderRenderer r, int index, MediaCodec.BufferInfo info) {
        final long handle = r.vspClientHandle;
        long ns = r.updateDecodeLatencyStats(info.presentationTimeUs);
        if (handle <= 0) return ns;
        long frame = r.vspOutputs.matchPicture(info, index);
        if (frame < 0 || handle != r.vspClientHandle) return ns;
        int us = ns <= 0 ? 0 : (int) Math.min(Integer.MAX_VALUE, (ns + 500) / 1000);
        long queuedUs = VibeQuicNativeBridge.nativeVideoStage(handle, (int) frame, DECODED, us);
        return queuedUs < 0 ? ns : Math.max(0, ns) + queuedUs * 1000L;
    }

    static long detach(MediaCodecDecoderRenderer r, int index) {
        return r.vspClientHandle > 0 ? r.vspOutputs.detach(index) : -1L;
    }

    static void finish(MediaCodecDecoderRenderer r, long frame, boolean submitted) {
        long handle = r.vspClientHandle;
        if (frame >= 0 && handle > 0) {
            VibeQuicNativeBridge.nativeVideoStage(handle, (int) frame, submitted ? SUBMITTED : DISCARDED, 0);
        }
    }
}
