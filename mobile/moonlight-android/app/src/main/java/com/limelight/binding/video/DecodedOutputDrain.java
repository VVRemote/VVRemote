package com.limelight.binding.video;

import android.media.MediaCodec;
import android.media.MediaFormat;

import com.limelight.LimeLog;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.vibe.VibeVsyncFramePacer;

/** Resolve a burst of *decoded* outputs. We never discard codec input or
 * wait for a speculative replacement once we hold a displayable picture. */
final class DecodedOutputDrain {
    static final int MAX_BURST = 8;

    private DecodedOutputDrain() {}

    static boolean immediate(int pacing, boolean lowQueue, boolean gl) {
        return gl || pacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY ||
                (lowQueue && pacing != PreferenceConfiguration.FRAME_PACING_BALANCED);
    }

    static String describe(boolean gl, PreferenceConfiguration prefs, MediaFormat accepted) {
        boolean fast = immediate(prefs.framePacing, prefs.preferLowerDelays, gl);
        String queue = gl ? (prefs.preferLowerDelays ? "gl-newest" : "gl-immediate")
                : fast ? "direct-newest"
                : prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED
                  ? "balanced-" + balancedLimit(prefs.preferLowerDelays, prefs.forceTightThresholds)
                  : "scheduled";
        return "queue=" + queue + " tight=" + prefs.forceTightThresholds
                + " ultraRequested=" + prefs.enableUltraLowLatency
                + " lowLatencyKey=" + accepted.containsKey("low-latency")
                + " priorityKey=" + accepted.containsKey(MediaFormat.KEY_PRIORITY);
    }

    static int balancedLimit(boolean lowQueue, boolean tight) {
        return lowQueue ? 1 : tight ? 2 : 3;
    }

    static boolean checkForNewer(boolean lowQueue, boolean tight, long ageNs, long vsyncNs) {
        return lowQueue || (tight && vsyncNs > 0 && ageNs >= vsyncNs / 2);
    }

    // Keep low-age outputs immediate. When the stream exceeds the active
    // display rate, check for an already decoded replacement one refresh
    // earlier. Neither wait for a successor nor drop a compressed reference.
    static boolean overdue(long ageNs, long periodNs, int fps) {
        if (periodNs <= 0 || ageNs < periodNs) return false;
        return ageNs / periodNs >= 2 || (fps > 0 && fps <= 240 &&
                periodNs <= 100_000_000L && periodNs * fps > 1_050_000_000L);
    }

    static int submit(MediaCodec decoder, MediaCodec.BufferInfo info, MediaCodecDecoderRenderer renderer,
                      VspGpuPresenter compositor, boolean lowQueue, boolean tight, long periodNs,
                      int waitUs) {
        int held = decoder.dequeueOutputBuffer(info, waitUs);
        int count = 0;
        boolean formatChange = held == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED;
        try {
            while (held >= 0) {
                ++renderer.numFramesOut;
                ++count;
                long ageNs = VspOutputTracker.decoded(renderer, held, info);
                boolean check = count < MAX_BURST && !renderer.stopping && !renderer.backgroundSuspended
                        && (info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) == 0
                        && (checkForNewer(lowQueue, tight, ageNs, periodNs)
                            || (renderer.vspClientHandle > 0 && overdue(ageNs, periodNs, renderer.targetFps)));
                int next = check ? decoder.dequeueOutputBuffer(info, 0) : MediaCodec.INFO_TRY_AGAIN_LATER;
                if (next >= 0) {
                    int old = held;
                    held = next;
                    long oldId = VspOutputTracker.detach(renderer, old);
                    decoder.releaseOutputBuffer(old, false);
                    VspOutputTracker.finish(renderer, oldId, false);
                    continue;
                }
                formatChange = next == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED;
                boolean render = !renderer.stopping && !renderer.backgroundSuspended;
                int latest = held;
                held = -1;
                // Never substitute a VSync timestamp on the SurfaceTexture.
                // VDP1 needs the codec PTS to identify the exact video base.
                long id = VspOutputTracker.detach(renderer, latest);
                decoder.releaseOutputBuffer(latest, render);
                if (!render || compositor == null) VspOutputTracker.finish(renderer, id, render);
                if (render && compositor == null) renderer.recordFrameRendered();
                VibeVsyncFramePacer pacer = renderer.vsyncFramePacer;
                if (count > 1 && pacer != null) pacer.recordDroppedBurstFrames(count - 1);
            }
        } finally {
            if (held >= 0) {
                try {
                    long discarded = VspOutputTracker.detach(renderer, held);
                    decoder.releaseOutputBuffer(held, false);
                    VspOutputTracker.finish(renderer, discarded, false);
                } catch (IllegalStateException ignored) {
                    // The owning render loop handles the original codec exception.
                }
            }
        }
        if (formatChange) {
            renderer.outputFormat = decoder.getOutputFormat();
            if (compositor != null) compositor.onFormat(renderer.outputFormat);
            LimeLog.info("Output format changed: " + renderer.outputFormat);
        }
        return count;
    }
}
