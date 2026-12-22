package com.limelight.binding.video;

import android.os.SystemClock;

class VideoStats {

    long decoderTimeNs;
    int decoderSamples;
    long totalTimeMs;
    int totalFrames;
    int totalFramesReceived;
    int totalFramesRendered;
    int desktopUpdates, desktopSubmitted;
    long swipeInputUs, swipeReceiveUs, swipeSubmitUs;
    int frameLossEvents;
    int framesLost;
    char minHostProcessingLatency;
    char maxHostProcessingLatency;
    int totalHostProcessingLatency;
    int framesWithHostProcessingLatency;
    long measurementStartTimestamp;

    // Frame numbers advance modulo 2^32. Duplicate and backwards IDs do not
    // represent missing frames. Guard against signed overflow on a new timeline.
    void recordGap(int previous, int current) {
        int distance = current - previous;
        if (distance <= 1 || distance > Integer.MAX_VALUE - totalFrames) return;
        int missing = distance - 1;
        framesLost += missing;
        totalFrames += missing;
        frameLossEvents++;
    }

    // Count matched enqueue/output timestamps, not all packets received.
    // Keep fractional milliseconds until the UI or integer ABI boundary.
    void recordDecode(long ns) {
        if (ns <= 0 || ns >= 1_000_000_000L) return;
        decoderTimeNs += ns;
        decoderSamples++;
    }

    float meanDecodeMs() {
        return decoderSamples == 0 ? 0f : (float) (decoderTimeNs / (decoderSamples * 1_000_000.0));
    }

    long meanDecodeUs() {
        return decoderSamples == 0 ? 0 : Math.max(1L, Math.round(decoderTimeNs / (decoderSamples * 1_000.0)));
    }

    int meanTotalMs(boolean includeDecoder) {
        if (totalFramesReceived == 0) return 0;
        double measured = totalTimeMs + (includeDecoder ? decoderTimeNs / 1_000_000.0 : 0);
        return (int) Math.round(measured / totalFramesReceived);
    }

    void add(VideoStats other) {
        swipeInputUs = Math.max(swipeInputUs, other.swipeInputUs);
        swipeReceiveUs = Math.max(swipeReceiveUs, other.swipeReceiveUs);
        swipeSubmitUs = Math.max(swipeSubmitUs, other.swipeSubmitUs);
        this.decoderTimeNs += other.decoderTimeNs;
        this.decoderSamples += other.decoderSamples;
        this.totalTimeMs += other.totalTimeMs;
        this.totalFrames += other.totalFrames;
        this.totalFramesReceived += other.totalFramesReceived;
        this.totalFramesRendered += other.totalFramesRendered;
        this.desktopUpdates += other.desktopUpdates;
        this.desktopSubmitted += other.desktopSubmitted;
        this.frameLossEvents += other.frameLossEvents;
        this.framesLost += other.framesLost;

        if (this.minHostProcessingLatency == 0) {
            this.minHostProcessingLatency = other.minHostProcessingLatency;
        } else if (other.minHostProcessingLatency != 0) {
            this.minHostProcessingLatency =
                    (char) Math.min(this.minHostProcessingLatency, other.minHostProcessingLatency);
        }
        this.maxHostProcessingLatency =
                (char) Math.max(this.maxHostProcessingLatency, other.maxHostProcessingLatency);
        this.totalHostProcessingLatency += other.totalHostProcessingLatency;
        this.framesWithHostProcessingLatency += other.framesWithHostProcessingLatency;

        if (this.measurementStartTimestamp == 0) {
            this.measurementStartTimestamp = other.measurementStartTimestamp;
        }

        assert other.measurementStartTimestamp >= this.measurementStartTimestamp;
    }

    void copy(VideoStats other) {
        swipeInputUs = other.swipeInputUs;
        swipeReceiveUs = other.swipeReceiveUs;
        swipeSubmitUs = other.swipeSubmitUs;
        this.decoderTimeNs = other.decoderTimeNs;
        this.decoderSamples = other.decoderSamples;
        this.totalTimeMs = other.totalTimeMs;
        this.totalFrames = other.totalFrames;
        this.totalFramesReceived = other.totalFramesReceived;
        this.totalFramesRendered = other.totalFramesRendered;
        this.desktopUpdates = other.desktopUpdates;
        this.desktopSubmitted = other.desktopSubmitted;
        this.frameLossEvents = other.frameLossEvents;
        this.framesLost = other.framesLost;
        this.minHostProcessingLatency = other.minHostProcessingLatency;
        this.maxHostProcessingLatency = other.maxHostProcessingLatency;
        this.totalHostProcessingLatency = other.totalHostProcessingLatency;
        this.framesWithHostProcessingLatency = other.framesWithHostProcessingLatency;
        this.measurementStartTimestamp = other.measurementStartTimestamp;
    }

    void clear() {
        swipeInputUs = swipeReceiveUs = swipeSubmitUs = 0;
        this.decoderTimeNs = 0;
        this.decoderSamples = 0;
        this.totalTimeMs = 0;
        this.totalFrames = 0;
        this.totalFramesReceived = 0;
        this.totalFramesRendered = 0;
        this.desktopUpdates = 0;
        this.desktopSubmitted = 0;
        this.frameLossEvents = 0;
        this.framesLost = 0;
        this.minHostProcessingLatency = 0;
        this.maxHostProcessingLatency = 0;
        this.totalHostProcessingLatency = 0;
        this.framesWithHostProcessingLatency = 0;
        this.measurementStartTimestamp = 0;
    }

    VideoStatsFps getFps() {
        return getFps(new VideoStatsFps());
    }

    VideoStatsFps getFps(VideoStatsFps out) {
        float elapsed = (SystemClock.uptimeMillis() - this.measurementStartTimestamp) / 1000.0f;
        if (elapsed > 0f) {
            out.totalFps = this.totalFrames / elapsed;
            out.receivedFps = this.totalFramesReceived / elapsed;
            out.renderedFps = this.totalFramesRendered / elapsed;
            out.updatesPerSecond = this.desktopUpdates / elapsed;
            out.submittedPerSecond = this.desktopSubmitted / elapsed;
        } else {
            out.totalFps = 0f;
            out.receivedFps = 0f;
            out.renderedFps = 0f;
            out.updatesPerSecond = 0f;
            out.submittedPerSecond = 0f;
        }
        return out;
    }
}

class VideoStatsFps {
    float updatesPerSecond, submittedPerSecond;

    float totalFps;
    float receivedFps;
    float renderedFps;
}
